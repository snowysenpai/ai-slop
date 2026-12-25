//! File Explorer of the Snowy desktop.

mod band;
mod clip;
mod commands;
mod copying;
mod dialogs;
mod disk;
mod files;
mod glyphs;
mod menu;
mod ops;
mod pages;
mod picker;
mod places;
mod portal;
mod props;
mod settings;
mod thumbs;
mod view;
mod window;

use gtk::prelude::*;
use gtk::{gio, glib};

use places::Location;
use window::Window;

fn main() -> glib::ExitCode {
    glib::set_application_name("File Explorer");
    if std::env::args().nth(1).as_deref() == Some("--portal") {
        return portal::run();
    }
    let app = gtk::Application::builder().application_id("org.snowytr.SnowyExplorer").flags(gio::ApplicationFlags::HANDLES_OPEN).build();
    app.connect_startup(|_| snowy_ui::init(include_str!("style.css")));
    app.connect_activate(|app| drop(Window::open(app, Vec::new())));
    app.connect_open(|app, files, _| {
        let (app, files) = (app.clone(), files.to_vec());
        let hold = app.hold();
        glib::spawn_future_local(async move {
            let looked = gio::spawn_blocking(move || files.into_iter().map(|f| (files::look(&f).ok(), f)).collect::<Vec<_>>()).await;
            open(&app, looked.unwrap_or_default());
            drop(hold);
        });
    });
    app.run()
}

/// Shows folders in tabs, and files in the folder they are in.
fn open(app: &gtk::Application, files: Vec<(Option<files::Meta>, gio::File)>) {
    let mut chosen = Vec::new();
    let places = files.into_iter().map(|(meta, file)| match (meta, file.parent()) {
        (Some(meta), Some(folder)) if !meta.is_dir => {
            chosen.push(file);
            Location::Folder(folder)
        }
        // What does not exist gets its error message in the list.
        (meta, _) => Location::Folder(meta.map_or(file, |m| m.destination())),
    });
    let mut places: Vec<_> = places.collect();
    places.dedup();
    let window = Window::open(app, places);
    window.each_view(|view| {
        let here: Vec<_> = chosen.iter().filter(|f| view.folder().zip(f.parent()).is_some_and(|(a, b)| a.equal(&b))).cloned().collect();
        if !here.is_empty() {
            view.select_files(&here, false);
        }
    });
}
