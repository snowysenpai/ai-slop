//! The window manager and display server of the Snowy desktop.
//!
//! Started inside another desktop it opens as a window, for testing. Started from the login screen it takes over the
//! laptop's screen, keyboard and mouse.

mod capture;
mod caret;
mod clips;
mod copy;
mod cursor;
mod devices;
mod frame;
mod glass;
mod grabs;
mod handlers;
mod input;
mod ipc;
mod layouts;
mod lock;
mod night;
mod render;
mod screens;
mod smooth;
mod state;
mod udev;
mod welcome;
mod windows;
mod x11;
mod winit;

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::calloop::EventLoop;
use smithay::reexports::wayland_server::Display;
use tracing::{error, info, warn};

use state::Snowy;

/// Also cleared again by data/snowy-session.
const SHARED: [&str; 12] = [
    "WAYLAND_DISPLAY", "DISPLAY", "SNOWY_SOCKET", "XDG_CURRENT_DESKTOP", "XDG_SESSION_TYPE", "KDE_SESSION_VERSION", "XDG_MENU_PREFIX",
    "XDG_CONFIG_DIRS", "XCURSOR_THEME", "XCURSOR_SIZE", "ELECTRON_OZONE_PLATFORM_HINT",
    "DCONF_PROFILE",
];

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn,snowy_compositor=info".into());
    tracing_subscriber::fmt().with_env_filter(filter).with_ansi(false).with_writer(std::io::stderr).init();

    if let (None, Some(size)) = (std::env::var_os("XCURSOR_SIZE"), state::config("shell.json")["cursor_size"].as_u64()) {
        std::env::set_var("XCURSOR_SIZE", size.clamp(16, 128).to_string());
    }
    let nested = std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some();
    let mut event_loop: EventLoop<Snowy> = EventLoop::try_new()?;
    let mut state = Snowy::new(&event_loop, Display::new()?)?;
    // Not for programs started from here.
    let kept = std::env::var_os(welcome::KEPT).is_some();
    std::env::remove_var(welcome::KEPT);
    if nested {
        winit::init(&event_loop, &mut state)?;
    } else {
        udev::init(&event_loop, &mut state, kept)?;
    }

    // Everything started from here on belongs to this desktop.
    std::env::set_var("WAYLAND_DISPLAY", &state.socket_name);
    std::env::set_var("SNOWY_SOCKET", &state.ipc.path);
    std::env::set_var("XDG_SESSION_TYPE", "wayland");
    std::env::remove_var("DISPLAY");
    let greeter = state::greeter();
    if !greeter {
        x11::start(&event_loop)?;
    }
    if !nested && !greeter {
        // Programs started through D-Bus or systemd do not inherit this environment.
        let shared: Vec<&str> = SHARED.iter().copied().filter(|name| std::env::var_os(name).is_some()).collect();
        if let Err(err) = Command::new("dbus-update-activation-environment").arg("--systemd").args(shared).status() {
            warn!("could not share the environment with D-Bus: {err}");
        }
        spawn("systemctl --user start snowy-session.target");
        // Opens the wallet with the login password, if the login screen passed it on.
        spawn("/usr/libexec/pam_kwallet_init");
    }
    info!("running on {:?}", state.socket_name);

    if !greeter {
        state.start_night();
    }
    watchdog(&event_loop)?;
    if greeter {
        // The lock screen asks who signs in. Nothing else runs, and the keys that start programs do nothing.
        state.lock_screen();
    } else {
        // SNOWY_WELCOME=1 is for tests in a window.
        if !nested || std::env::var_os("SNOWY_WELCOME").is_some() {
            state.welcome();
        }
        keep_running("snowy-shell", "SNOWY_SHELL", || {});
    }
    if !nested && !greeter {
        // Without it, the program of KDE asks for passwords.
        keep_running("snowy-consent", "SNOWY_CONSENT", || spawn("systemctl --user start plasma-polkit-agent.service"));
    }
    if let Some(command) = std::env::args().nth(1) {
        spawn(&command);
    }

    event_loop.run(None, &mut state, |state| state.after_events())?;
    std::fs::remove_file(&state.ipc.path).ok();
    state.clips.end();
    info!("session ended");
    if state.leaving && state.keep_picture() {
        // Without putting anything away, which would clear the screens.
        std::process::exit(0);
    }
    Ok(())
}

/// Another program of the desktop: next to this one, unless the environment names it.
pub fn beside(name: &str, variable: &str) -> PathBuf {
    std::env::var_os(variable).map(PathBuf::from).unwrap_or_else(|| {
        let beside = std::env::current_exe().unwrap_or_default().with_file_name(name);
        if beside.exists() { beside } else { name.into() }
    })
}

/// Runs a shell command that outlives nothing but itself.
pub fn spawn(command: &str) {
    match Command::new("sh").args(["-c", &format!("exec {command}")]).spawn() {
        // Waiting for it keeps ended programs from piling up as zombies.
        Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
        Err(err) => warn!("could not start {command}: {err}"),
    }
}

/// Starts a part of the desktop and brings it back if it crashes, without touching the open windows. `instead` runs if
/// that does not help.
fn keep_running(name: &'static str, variable: &str, instead: fn()) {
    let program = beside(name, variable);
    std::thread::spawn(move || {
        let mut quick_exits = 0;
        while quick_exits < 5 {
            let started = Instant::now();
            match Command::new(&program).status() {
                // It says that somebody else has the job.
                Ok(status) if status.code() == Some(3) => {
                    warn!("{name} cannot do its work");
                    return instead();
                }
                Ok(status) => warn!("{name} ended: {status}"),
                Err(err) => {
                    error!("could not start {name}: {err}");
                    return instead();
                }
            }
            quick_exits = if started.elapsed() < Duration::from_secs(5) { quick_exits + 1 } else { 0 };
            std::thread::sleep(Duration::from_millis(500));
        }
        error!("{name} keeps crashing, giving up on it");
        instead();
    });
}

/// Ends the session when the event loop is stuck, because then not even the shortcuts that leave it would work.
fn watchdog(event_loop: &EventLoop<Snowy>) -> Result<(), Box<dyn std::error::Error>> {
    static ALIVE_AT: AtomicU64 = AtomicU64::new(0);
    const LIMIT: u64 = 15;
    // Does not advance while the computer sleeps.
    let start = Instant::now();
    event_loop.handle().insert_source(Timer::immediate(), move |_, _, _| {
        ALIVE_AT.store(start.elapsed().as_secs(), Ordering::Relaxed);
        TimeoutAction::ToDuration(Duration::from_secs(1))
    })?;
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(1));
        if start.elapsed().as_secs().saturating_sub(ALIVE_AT.load(Ordering::Relaxed)) > LIMIT {
            error!("no response for {LIMIT} seconds, ending the session");
            std::process::abort();
        }
    });
    Ok(())
}
