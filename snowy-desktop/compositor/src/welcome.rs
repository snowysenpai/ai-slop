//! From the password to the desktop without a dark screen. The login screen leaves its last picture where it is, and the
//! session covers itself with the same picture until the shell says that the desktop is there.

use std::process::{Child, Command};
use std::time::{Duration, Instant};

use smithay::desktop::{layer_map_for_output, LayerSurface};
use smithay::output::Output;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use tracing::{info, warn};

use crate::state::{Backend, Snowy};

/// What the program that draws the picture calls its surfaces.
pub const NAME: &str = "welcome";
/// Set by the login screen for the session it starts.
pub const KEPT: &str = "SNOWY_KEPT_PICTURE";
/// The desktop shows after this, whatever it lacks.
const LIMIT: Duration = Duration::from_secs(10);
/// So long the old picture may stay while there is no new one.
const PATIENCE: Duration = Duration::from_secs(4);
/// Shorter than this it would only flicker.
const LEAST: Duration = Duration::from_millis(500);
const FADE: Duration = Duration::from_millis(300);
/// How long the picture of the login screen is kept for the session to come.
const KEEP_SECONDS: &str = "20";

pub struct Welcome {
    program: Child,
    since: Instant,
    /// Since when it is on a screen.
    shown: Option<Instant>,
    /// The shell has drawn the desktop.
    ready: bool,
    /// Since when it fades.
    over: Option<Instant>,
}

/// Whether it is time to show the desktop, `age` after the start.
fn done(age: Duration, shown: Option<Duration>, ready: bool, running: bool) -> bool {
    !running || age >= LIMIT || (ready && shown.is_some_and(|shown| shown >= LEAST))
}

fn surface_on(output: &Output) -> Option<LayerSurface> {
    let map = layer_map_for_output(output);
    let surface = map.layers().find(|l| l.namespace() == NAME && crate::handlers::has_picture(l.wl_surface())).cloned();
    surface
}

impl Snowy {
    pub fn welcome(&mut self) {
        let program = crate::beside("snowy-lock", "SNOWY_LOCK");
        // Everything else shares this environment, and must not take part.
        let program = match Command::new(program).arg("--welcome").spawn() {
            Ok(program) => program,
            Err(err) => return warn!("could not start the welcome screen: {err}"),
        };
        self.welcome = Some(Welcome { program, since: Instant::now(), shown: None, ready: false, over: None });
        let timer = self.handle.insert_source(Timer::from_duration(Duration::from_millis(30)), |_, _, state| {
            if state.welcome_goes_on() { TimeoutAction::ToDuration(Duration::from_millis(30)) } else { TimeoutAction::Drop }
        });
        if let Err(err) = timer {
            warn!("could not wait for the desktop: {err}");
            self.end_welcome();
        }
    }

    pub fn desktop_ready(&mut self) {
        if let Some(welcome) = self.welcome.as_mut().filter(|w| !w.ready) {
            info!("the desktop is ready after {} ms", welcome.since.elapsed().as_millis());
            welcome.ready = true;
        }
    }

    fn welcome_goes_on(&mut self) -> bool {
        let seen = self.space.outputs().any(|output| surface_on(output).is_some());
        let Some(welcome) = &mut self.welcome else { return false };
        if seen && welcome.shown.is_none() {
            info!("the welcome screen shows after {} ms", welcome.since.elapsed().as_millis());
            welcome.shown = Some(Instant::now());
        }
        if welcome.over.is_some_and(|over| over.elapsed() >= FADE) {
            self.end_welcome();
            return false;
        }
        let running = matches!(welcome.program.try_wait(), Ok(None));
        if welcome.over.is_none() && done(welcome.since.elapsed(), welcome.shown.map(|s| s.elapsed()), welcome.ready, running) {
            if !welcome.ready {
                warn!("the desktop shows before it is ready");
            }
            welcome.over = Some(Instant::now());
        }
        self.redraw();
        true
    }

    fn end_welcome(&mut self) {
        if let Some(mut welcome) = self.welcome.take() {
            welcome.program.kill().ok();
            welcome.program.wait().ok();
        }
        self.refresh_focus();
        self.redraw();
    }

    /// What covers a screen until the desktop is there, and how much of it is left.
    pub fn cover_of(&self, output: &Output) -> Option<(LayerSurface, f32)> {
        let welcome = self.welcome.as_ref()?;
        let left = welcome.over.map_or(1.0, |over| 1.0 - (over.elapsed().as_secs_f32() / FADE.as_secs_f32()).min(1.0));
        Some((surface_on(output)?, left))
    }

    /// Whether to leave a screen as it is because its first picture is not ready.
    pub fn awaited(&self, output: &Output) -> bool {
        let Some(welcome) = self.welcome.as_ref().filter(|w| w.over.is_none() && w.since.elapsed() < PATIENCE) else { return false };
        self.lock.is_none() && welcome.shown.is_none_or(|shown| shown.elapsed() < Duration::from_secs(1)) && surface_on(output).is_none()
    }

    /// Somebody signed in: draws the login screen a last time, plainly, and ends it.
    pub fn leave(&mut self) {
        if !crate::state::greeter() || std::mem::replace(&mut self.leaving, true) {
            return;
        }
        self.redraw();
        let signal = self.signal.clone();
        let timer = self.handle.insert_source(Timer::from_duration(Duration::from_millis(150)), move |_, _, _| {
            signal.stop();
            TimeoutAction::Drop
        });
        if timer.is_err() {
            self.signal.stop();
        }
    }

    /// Keeps the last picture on the screens for a while after this program, for the session to replace. The cards show
    /// a picture for as long as somebody has the connection open that it came through.
    pub fn keep_picture(&self) -> bool {
        let Backend::Hardware(hardware) = &self.backend else { return false };
        let connections = hardware.connections();
        !connections.is_empty() && connections.into_iter().all(|connection| {
            // In a session of its own, or it would end together with the login screen's.
            let mut keeper = Command::new("setsid");
            keeper.args(["sleep", KEEP_SECONDS]).stdin(connection).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
            keeper.spawn().inspect_err(|err| warn!("could not keep the picture: {err}")).is_ok()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_desktop_always_comes() {
        let at = Duration::from_millis;
        assert!(!done(at(3000), Some(at(2000)), false, true));
        assert!(!done(at(700), Some(at(100)), true, true) && done(at(1200), Some(at(600)), true, true));
        // Not before the picture was seen, unless there never is one.
        assert!(!done(at(700), None, true, true) && done(LIMIT, None, false, true) && done(at(50), None, false, false));
    }
}
