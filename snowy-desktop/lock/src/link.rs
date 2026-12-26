//! The compositor tells which language the keyboard writes, which matters for a password.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;

use gtk::glib;
use serde_json::Value;

/// Calls back with the names of the layouts and the place of the active one, now and after every change. The answer
/// takes requests.
pub fn watch(action: impl Fn(Vec<String>, usize) + 'static) -> Option<UnixStream> {
    let stream = UnixStream::connect(std::env::var_os("SNOWY_SOCKET")?).ok()?;
    let reader = stream.try_clone().ok()?;
    let (sender, receiver) = std::sync::mpsc::channel();
    let action = glib::thread_guard::ThreadGuard::new(std::rc::Rc::new((receiver, action)));
    let action = std::sync::Arc::new(action);
    std::thread::spawn(move || {
        for line in BufReader::new(reader).lines().map_while(Result::ok) {
            let event: Value = serde_json::from_str(&line).unwrap_or_default();
            let Some(names) = event["layouts"]["names"].as_array() else { continue };
            let names: Vec<String> = names.iter().filter_map(|n| n.as_str().map(str::to_owned)).collect();
            let active = event["layouts"]["active"].as_u64().unwrap_or_default() as usize;
            if sender.send((names, active)).is_err() {
                return;
            }
            let action = action.clone();
            glib::MainContext::default().invoke(move || {
                let parts = action.get_ref();
                while let Ok((names, active)) = parts.0.try_recv() {
                    (parts.1)(names, active);
                }
            });
        }
    });
    Some(stream)
}

/// Has the compositor end the login screen with this picture. Returns whether it will.
pub fn leave() -> bool {
    let stream = std::env::var_os("SNOWY_SOCKET").and_then(|path| UnixStream::connect(path).ok());
    stream.is_some_and(|mut stream| {
        let sent = stream.write_all(b"\"leave\"\n").is_ok();
        // The compositor does not listen to somebody who has already gone.
        std::mem::forget(stream);
        sent
    })
}

pub fn use_layout(mut stream: &UnixStream, index: usize) {
    if let Err(err) = writeln!(stream, "{{\"use_layout\":{index}}}") {
        eprintln!("could not switch the keyboard: {err}");
    }
}
