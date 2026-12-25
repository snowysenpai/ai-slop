//! The connection of a page to the compositor: one JSON object per line.

use std::cell::RefCell;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::rc::{Rc, Weak};

use gtk::glib;
use serde_json::Value;

use crate::ui::{Ui, View};

pub struct Link {
    ui: Weak<Ui>,
    socket: RefCell<UnixStream>,
}

/// Hands on what `read` understands until the page closes. `None` on another desktop.
pub fn open<T: Send + 'static>(view: &Rc<View>, read: fn(&str) -> Option<T>, hear: impl Fn(&Rc<Link>, T) + 'static) -> Option<Rc<Link>> {
    let socket = UnixStream::connect(std::env::var_os("SNOWY_SOCKET")?).ok()?;
    let reader = socket.try_clone().ok()?;
    let link = Rc::new(Link { ui: Rc::downgrade(&view.ui), socket: RefCell::new(socket) });
    let (sender, lines) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(reader).lines().map_while(Result::ok) {
            if let Some(news) = read(&line) {
                if sender.send(news).is_err() {
                    return;
                }
            }
        }
    });
    let own = link.clone();
    let source = glib::timeout_add_local(std::time::Duration::from_millis(60), move || {
        while let Ok(news) = lines.try_recv() {
            hear(&own, news);
        }
        glib::ControlFlow::Continue
    });
    let own = link.clone();
    view.on_close(move || {
        source.remove();
        own.socket.borrow().shutdown(std::net::Shutdown::Both).ok();
    });
    Some(link)
}

impl Link {
    pub fn send(&self, request: &Value) {
        let sent = writeln!(self.socket.borrow_mut(), "{request}");
        if let (Err(err), Some(ui)) = (sent, self.ui.upgrade()) {
            ui.show_error(&format!("Could not change the displays: {err}"));
        }
    }
}
