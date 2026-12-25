//! Look and small helpers shared by the programs of the Snowy desktop.

pub mod glyph;
pub mod layouts;
pub mod look;
pub mod theme;
pub mod update;

use std::cell::RefCell;
use std::ffi::OsStr;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use glyph::Glyph;

/// The accent colour as the style sheets write it.
pub const ACCENT: &str = "#4cc2ff";

thread_local! {
    static STYLES: RefCell<Vec<(gtk::CssProvider, String)>> = const { RefCell::new(Vec::new()) };
}

/// Sets up text drawing and the shared style, then the program's own style on top. Call once, when GTK is running.
pub fn init(css: &str) {
    sharpen_text();
    let Some(display) = gdk::Display::default() else { return };
    let base = include_str!("base.css").to_owned() + &theme::css();
    for (index, text) in [base.as_str(), css].into_iter().enumerate() {
        let provider = gtk::CssProvider::new();
        // Above the user's gtk.css, which KDE fills with its own colours.
        let priority = gtk::STYLE_PROVIDER_PRIORITY_USER + 1 + index as u32;
        gtk::style_context_add_provider_for_display(&display, &provider, priority);
        STYLES.with_borrow_mut(|styles| styles.push((provider, text.to_owned())));
    }
    set_accent(setting("accent").and_then(|a| Some(a.as_str()?.to_owned())).as_deref());
    set_animations(setting("animations").and_then(|a| a.as_bool()).unwrap_or(true));
}

pub fn set_animations(on: bool) {
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_enable_animations(on);
    }
}

/// Shows everything in another accent colour, "#rrggbb"; `None` or anything else brings the usual one back.
pub fn set_accent(accent: Option<&str>) {
    let accent = accent.filter(|a| is_color(a)).unwrap_or(ACCENT);
    STYLES.with_borrow(|styles| {
        for (provider, text) in styles {
            provider.load_from_string(&text.replace(ACCENT, accent));
        }
    });
}

fn is_color(text: &str) -> bool {
    text.strip_prefix('#').is_some_and(|hex| hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// One value from the settings of the desktop, ~/.config/snowy/shell.json.
pub fn setting(key: &str) -> Option<serde_json::Value> {
    let text = std::fs::read(glib::user_config_dir().join("snowy/shell.json")).ok()?;
    let mut config: serde_json::Value = serde_json::from_slice(&text).ok()?;
    config.get_mut(key).map(serde_json::Value::take)
}

/// Text as searches compare it: small letters without the marks of Turkish ones, so that "termınal" finds Terminal.
pub fn plain(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .filter(|c| *c != '\u{307}')
        .map(|c| match c {
            'ı' | 'î' => 'i',
            'ş' => 's',
            'ğ' => 'g',
            'ç' => 'c',
            'ö' => 'o',
            'ü' | 'û' => 'u',
            'â' => 'a',
            c => c,
        })
        .collect()
}

/// GTK 4.16 and later blur small text unless told to align it to pixels.
fn sharpen_text() {
    let Some(settings) = gtk::Settings::default() else { return };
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

/// Minimize, maximize and close, for the right end of a title bar.
pub fn window_buttons(window: &impl IsA<gtk::Window>) -> gtk::Box {
    let window = window.upcast_ref::<gtk::Window>();
    let all = gtk::Box::builder().valign(gtk::Align::Start).halign(gtk::Align::End).build();
    let button = |path, class: &str, tip: &str| {
        let button = gtk::Button::builder().child(&Glyph::with_width(path, 16, 1.0).area).focusable(false).build();
        button.set_css_classes(&["window-button", class]);
        button.set_tooltip_text(Some(tip));
        all.append(&button);
        button
    };
    let minimize = button(glyph::MINIMIZE, "minimize", "Minimize");
    minimize.connect_clicked(glib::clone!(#[weak] window, move |_| window.minimize()));

    let shape = Glyph::with_width(glyph::MAXIMIZE, 16, 1.0);
    let maximize = button(glyph::MAXIMIZE, "maximize", "Maximize");
    maximize.set_child(Some(&shape.area));
    maximize.connect_clicked(glib::clone!(#[weak] window, move |_| window.set_maximized(!window.is_maximized())));
    let button_weak = maximize.downgrade();
    window.connect_maximized_notify(move |window| {
        shape.set(if window.is_maximized() { glyph::RESTORE } else { glyph::MAXIMIZE });
        if let Some(button) = button_weak.upgrade() {
            button.set_tooltip_text(Some(if window.is_maximized() { "Restore" } else { "Maximize" }));
        }
    });

    let close = button(glyph::CLOSE, "close", "Close");
    close.connect_clicked(glib::clone!(#[weak] window, move |_| window.close()));
    all
}

/// Runs a program without a shell and returns what it printed, in English; `None` if it failed.
pub async fn output(command: &[&str]) -> Option<String> {
    let args: Vec<&OsStr> = command.iter().map(OsStr::new).collect();
    let launcher = gio::SubprocessLauncher::new(gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE);
    launcher.setenv("LC_ALL", "C.UTF-8", true);
    let process = launcher.spawn(&args).ok()?;
    let (out, _) = process.communicate_utf8_future(None).await.ok()?;
    process.is_successful().then_some(out?.to_string())
}

/// Runs a program and forgets about it.
pub fn run(command: &[&str]) {
    let args: Vec<&OsStr> = command.iter().map(OsStr::new).collect();
    if let Err(err) = gio::Subprocess::newv(&args, gio::SubprocessFlags::NONE) {
        eprintln!("could not run {command:?}: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::plain;

    #[test]
    fn turkish_letters_compare_as_plain_ones() {
        assert_eq!(plain("termınal"), plain("TERMİNAL"));
        assert_eq!(plain("Görüntü Işığı"), "goruntu isigi");
        assert_eq!(plain("Ağ ve Çalışma"), "ag ve calisma");
    }
}
