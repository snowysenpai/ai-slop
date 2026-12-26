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

use std::cell::Cell;

use gtk::prelude::*;
use gtk::{gio, glib};

use places::Location;
use window::Window;

/// Tells the Explorer that runs already that files came with --show.
const SHOW: &str = "show";

fn main() -> glib::ExitCode {
    glib::set_application_name("File Explorer");
    if std::env::args().nth(1).as_deref() == Some("--portal") {
        return portal::run();
    }
    let show = std::env::args().nth(1).as_deref() == Some("--show");
    let app = gtk::Application::builder().application_id("org.snowytr.SnowyExplorer").flags(gio::ApplicationFlags::HANDLES_OPEN).build();
    app.connect_startup(|_| snowy_ui::init(include_str!("style.css")));
    // With --show the window comes from the files, not from the start itself.
    let shown = Cell::new(show);
    app.connect_activate(move |app| {
        if !shown.replace(false) {
            drop(Window::open(app, Vec::new()));
        }
    });
    app.connect_open(|app, files, hint| {
        let (app, files, show) = (app.clone(), files.to_vec(), hint == SHOW);
        let hold = app.hold();
        glib::spawn_future_local(async move {
            let looked = gio::spawn_blocking(move || files.into_iter().map(|f| (files::look(&f).ok(), f)).collect::<Vec<_>>()).await;
            open(&app, looked.unwrap_or_default(), show);
            drop(hold);
        });
    });
    if show {
        return show_files(&app);
    }
    app.run()
}

/// Selects the files in their folders, in the Explorer that runs already if there is one.
fn show_files(app: &gtk::Application) -> glib::ExitCode {
    let files: Vec<_> = std::env::args_os().skip(2).map(gio::File::for_commandline_arg).collect();
    if let Err(err) = app.register(gio::Cancellable::NONE) {
        eprintln!("could not show the files: {err}");
        return glib::ExitCode::FAILURE;
    }
    if !files.is_empty() {
        app.open(&files, SHOW);
    }
    if app.is_remote() {
        // It was only sent, and this program ends now.
        if let Some(Err(err)) = app.dbus_connection().map(|bus| bus.flush_sync(gio::Cancellable::NONE)) {
            eprintln!("could not reach the Explorer: {err}");
            return glib::ExitCode::FAILURE;
        }
        return glib::ExitCode::SUCCESS;
    }
    app.run_with_args::<&str>(&[])
}

/// Shows folders in tabs, and files in the folder they are in. With `show` folders are shown like files.
fn open(app: &gtk::Application, files: Vec<(Option<files::Meta>, gio::File)>, show: bool) {
    let mut chosen = Vec::new();
    let places = files.into_iter().map(|(meta, file)| match (meta, file.parent()) {
        (Some(meta), Some(folder)) if show || !meta.is_dir => {
            chosen.push(file);
            Location::Folder(folder)
        }
        // A download may have been moved or deleted since.
        (None, Some(folder)) if show => Location::Folder(folder),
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
