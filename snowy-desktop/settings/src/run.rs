//! Other programs that do the work, with their complaints kept for the user.

use std::cell::Cell;
use std::ffi::OsStr;
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gio, glib};

use crate::ui::View;

/// Runs a program without a shell and returns what it printed. The error is its own message, in English.
pub async fn command(command: &[&str]) -> Result<String, String> {
    let args: Vec<&OsStr> = command.iter().map(OsStr::new).collect();
    let launcher = gio::SubprocessLauncher::new(gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_PIPE);
    launcher.setenv("LC_ALL", "C.UTF-8", true);
    let failed = |err: glib::Error| format!("{}: {}", command[0], err.message());
    let process = launcher.spawn(&args).map_err(failed)?;
    let (out, errors) = process.communicate_utf8_future(None).await.map_err(failed)?;
    if process.is_successful() {
        return Ok(out.unwrap_or_default().to_string());
    }
    let errors = errors.unwrap_or_default();
    let message = errors.trim();
    Err(if message.is_empty() { format!("{} failed.", command[0]) } else { message.trim_start_matches("Error: ").to_owned() })
}

/// Calls back for every line a program prints until the page is left.
pub fn follow(view: &View, command: &[&str], action: impl Fn(&str) + 'static) {
    let args: Vec<&OsStr> = command.iter().map(OsStr::new).collect();
    let launcher = gio::SubprocessLauncher::new(gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE);
    launcher.setenv("LC_ALL", "C.UTF-8", true);
    let process = match launcher.spawn(&args) {
        Ok(process) => process,
        // The page itself reports that the program is missing.
        Err(err) => return eprintln!("could not follow {command:?}: {err}"),
    };
    let Some(stdout) = process.stdout_pipe() else { return };
    let lines = gio::DataInputStream::new(&stdout);
    view.spawn(async move {
        while let Ok(Some(line)) = lines.read_line_utf8_future(glib::Priority::DEFAULT).await {
            action(&line);
        }
    });
    view.on_close(move || process.force_exit());
}

/// Makes an action wait a moment and take several calls as one, for changes that come in bursts.
pub fn soon(action: impl Fn() + 'static) -> impl Fn() {
    let (action, waiting) = (Rc::new(action), Rc::new(Cell::new(false)));
    move || {
        if !waiting.replace(true) {
            let (action, waiting) = (action.clone(), waiting.clone());
            glib::timeout_add_local_once(Duration::from_millis(100), move || {
                waiting.set(false);
                action();
            });
        }
    }
}
