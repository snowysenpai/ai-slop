//! The screen lock. The compositor hides everything first and only then starts the program that asks for the password,
//! so nothing shows if that program is slow or crashes; it is started again until it unlocks.

use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use smithay::delegate_session_lock;
use smithay::output::Output;
use smithay::reexports::wayland_server::protocol::wl_output::WlOutput;
use smithay::wayland::session_lock::{LockSurface, SessionLockHandler, SessionLockManagerState, SessionLocker};
use tracing::{error, info, warn};

use crate::state::Snowy;

static LOCKED: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
pub struct Lock {
    surfaces: Vec<(Output, LockSurface)>,
}

impl Lock {
    pub fn surface_on(&self, output: &Output) -> Option<&LockSurface> {
        self.surfaces.iter().rev().find(|(o, s)| o == output && s.alive()).map(|(_, s)| s)
    }

    pub fn any_surface(&self) -> Option<&LockSurface> {
        self.surfaces.iter().rev().find(|(_, s)| s.alive()).map(|(_, s)| s)
    }

    /// Fits the lock screen again after the screens changed.
    pub fn resize(&self, size_of: impl Fn(&Output) -> smithay::utils::Size<i32, smithay::utils::Logical>) {
        for (output, surface) in self.surfaces.iter().filter(|(_, s)| s.alive()) {
            configure(surface, size_of(output));
        }
    }
}

fn configure(surface: &LockSurface, size: smithay::utils::Size<i32, smithay::utils::Logical>) {
    surface.with_pending_state(|state| state.size = Some((size.w as u32, size.h as u32).into()));
    surface.send_configure();
}

impl Snowy {
    pub fn lock_screen(&mut self) {
        if self.lock.is_some() {
            return;
        }
        info!("locking the screen");
        self.hide_everything();
        LOCKED.store(true, Ordering::SeqCst);
        let signal = self.signal.clone();
        std::thread::spawn(move || {
            let program = crate::beside("snowy-lock", "SNOWY_LOCK");
            let mut failures = 0;
            while LOCKED.load(Ordering::SeqCst) {
                let started = Instant::now();
                match Command::new(&program).status() {
                    // Somebody signed in. Their desktop starts once this one has made room.
                    Ok(status) if status.success() && crate::state::greeter() => {
                        signal.stop();
                        return signal.wakeup();
                    }
                    Ok(status) if status.success() => {}
                    Ok(status) => warn!("the lock screen ended: {status}"),
                    Err(err) => warn!("could not start the lock screen: {err}"),
                }
                failures = if started.elapsed() < Duration::from_secs(5) { failures + 1 } else { 0 };
                if failures == 5 && crate::state::greeter() {
                    // Behind the login screen there is nothing to hide, and another one can take over.
                    error!("the login screen keeps crashing, giving up on it");
                    std::process::exit(1);
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        });
    }

    fn hide_everything(&mut self) {
        self.lock = Some(Lock::default());
        self.end_switching(false);
        self.hover = None;
        self.pressed = None;
        // An open menu or a window being dragged must not keep the keyboard or the mouse.
        let serial = smithay::utils::SERIAL_COUNTER.next_serial();
        let time = self.started.elapsed().as_millis() as u32;
        if let Some(pointer) = self.seat.get_pointer() {
            pointer.unset_grab(self, serial, time);
        }
        if let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.unset_grab(self);
        }
        self.refresh_focus();
        self.redraw();
    }
}

impl SessionLockHandler for Snowy {
    fn lock_state(&mut self) -> &mut SessionLockManagerState {
        &mut self.lock_state
    }

    fn lock(&mut self, confirmation: SessionLocker) {
        // Either the program started above, or it again after a crash.
        self.hide_everything();
        confirmation.lock();
    }

    fn unlock(&mut self) {
        info!("unlocked");
        LOCKED.store(false, Ordering::SeqCst);
        self.lock = None;
        self.refresh_focus();
        self.refresh_pointer();
        self.redraw();
    }

    fn new_surface(&mut self, surface: LockSurface, output: WlOutput) {
        let Some(output) = Output::from_resource(&output) else { return };
        configure(&surface, self.screen_of(Some(&output)).size);
        if let Some(lock) = &mut self.lock {
            lock.surfaces.retain(|(_, s)| s.alive());
            lock.surfaces.push((output, surface));
        }
        self.refresh_focus();
        self.redraw();
    }
}

delegate_session_lock!(Snowy);
