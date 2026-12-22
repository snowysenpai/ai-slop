mod fmt;
mod gpu;
mod graph;
mod grouping;
mod history;
mod icons;
mod lists;
mod memory;
mod performance;
mod procs;
mod sensors;
mod services;
mod settings;
mod startup;
mod system;
mod table;
mod ui;

use adw::prelude::*;
use gtk::{gdk, glib};

const APP_ID: &str = "org.snowytr.TaskManagerUbuntu";

/// Aligns glyphs to whole pixels. GTK's default leaves them in between, which blurs thin strokes of small text
/// on screens that are not HiDPI.
fn sharpen_text() {
    let Some(settings) = gtk::Settings::default() else { return };
    // GTK 4.16 and later ignore the properties below unless told otherwise.
    if let Some(manual) = settings
        .find_property("gtk-font-rendering")
        .and_then(|p| glib::EnumClass::with_type(p.value_type()))
        .and_then(|c| c.to_value_by_nick("manual"))
    {
        settings.set_property_from_value("gtk-font-rendering", &manual);
    }
    settings.set_property("gtk-hint-font-metrics", true);
    settings.set_property("gtk-xft-antialias", 1);
    settings.set_property("gtk-xft-hinting", 1);
    settings.set_property("gtk-xft-hintstyle", "hintslight");
}

fn main() -> glib::ExitCode {
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_startup(|_| {
        adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);
        sharpen_text();
        let css = gtk::CssProvider::new();
        css.load_from_string(include_str!("style.css"));
        if let Some(display) = gdk::Display::default() {
            // Above the user's gtk.css, which KDE fills with its own colours.
            gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_USER + 1);
        }
    });
    app.connect_activate(|app| match app.active_window() {
        Some(window) => window.present(),
        None => ui::build(app),
    });
    app.run()
}
