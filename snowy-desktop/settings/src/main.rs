//! Settings of the Snowy desktop. `snowy-settings PAGE` opens a page directly.

mod dbus;
mod glyphs;
mod link;
mod pages;
mod run;
mod store;
mod ui;
mod widgets;

use std::cell::OnceCell;

use gtk::prelude::*;
use gtk::{gio, glib};

use ui::Ui;

fn main() -> glib::ExitCode {
    // A second start hands its page to the window that is already open.
    let app = gtk::Application::builder()
        .application_id("org.snowytr.SnowySettings")
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    let ui = OnceCell::new();
    app.connect_command_line(move |app, line| {
        let ui = ui.get_or_init(|| {
            snowy_ui::init(include_str!("style.css"));
            Ui::new(app)
        });
        match line.arguments().get(1).map(|name| name.to_string_lossy().into_owned()).filter(|name| !name.is_empty()) {
            None if ui.is_empty() => ui.open("home"),
            None => {}
            Some(name) => match pages::find(&name) {
                Some(page) => ui.open(page.id),
                None => {
                    ui.open("home");
                    ui.show_error(&format!("There is no page named “{name}”."));
                }
            },
        }
        ui.window.present();
        0
    });
    app.run()
}
