//! Icons only Settings needs: line icons for the cards, coloured ones for the navigation.

use gtk::prelude::*;
use gtk::{cairo, gdk, gsk, Align};

pub const DISPLAY: &str = "M3 3.5 H13 V10.5 H3 Z M1.5 12.8 H14.5";
pub const SCALE: &str = "M2 2.5 H14 V13.5 H2 Z M5 10.5 L11 5.5 M8 5.5 H11 V8 M8 10.5 H5 V8";
pub const ROTATE: &str = "M5 5 H11 V14 H5 Z M2 7 A6 6 0 0 1 8 1.8 H10.5 M8.8 0.3 L10.5 1.8 L8.8 3.3";
pub const STORAGE: &str = "M2.5 5.5 H13.5 Q14.5 5.5 14.5 6.5 V9.5 Q14.5 10.5 13.5 10.5 H2.5 Q1.5 10.5 1.5 9.5 V6.5 Q1.5 5.5 2.5 5.5 Z M10.5 8 H12";
pub const INFO: &str = "M8 1.8 A6.2 6.2 0 1 0 8 14.2 A6.2 6.2 0 1 0 8 1.8 M8 7.3 V11 M8 5 V5.1";
pub const WARNING: &str = "M8 2 L14.5 13.5 H1.5 Z M8 6.5 V9.8 M8 11.6 V11.7";
pub use snowy_ui::glyph::SHIELD;
pub const PICTURE: &str = "M3 2.5 H13 V13.5 H3 Z M3 12 L7 8 L12.5 13.5 M10.5 5 A0.8 0.8 0 1 0 10.5 6.6 A0.8 0.8 0 1 0 10.5 5";
pub const PALETTE: &str = "M8 2 A6 6 0 1 0 8 14 C9.5 14 9.3 12.8 9 12 C8.6 10.8 9.4 10 10.5 10 H12 C13.4 10 14 9 14 8 A6 6 0 0 0 8 2 \
    M5 8 V8.1 M6.5 5.2 V5.3 M9.7 5.2 V5.3 M4.9 10.6 V10.7";
pub const START: &str = "M2.5 4.5 H13.5 V12.5 H2.5 Z M5 7 H11 M5 9.8 H9 M5.5 2.3 H10.5";
pub const WINDOWS: &str = "M2 3 H10.5 V10 H2 Z M5.5 10 V13 H14 V6 H10.5";
pub const TASKBAR: &str = "M2 3.5 H14 V12.5 H2 Z M2 10 H14 M7 11.3 H9";
pub const LIST: &str = "M2.5 4 H3.5 M2.5 8 H3.5 M2.5 12 H3.5 M6 4 H13.5 M6 8 H13.5 M6 12 H13.5";
pub const DEFAULTS: &str = "M2.5 3 H13.5 V7.5 M2.5 3 V13 H7 M2.5 5.8 H13.5 M9 11.5 L11 13.5 L14.5 9.5";
pub const STARTUP: &str = "M2.5 3 H13.5 V8 M2.5 3 V12 H7.5 M11.5 14 V9.5 M9.5 11.5 L11.5 9.5 L13.5 11.5";
pub const KEY: &str = "M10.5 2 A3.5 3.5 0 0 0 7.2 6.8 L2 12 V14 H4.5 V12.5 H6 V11 H7.5 L9 8.7 A3.5 3.5 0 1 0 10.5 2 M11.2 4.7 V4.8";
pub const CLOCK: &str = "M8 1.8 A6.2 6.2 0 1 0 8 14.2 A6.2 6.2 0 1 0 8 1.8 M8 4.5 V8.2 H11";
pub const GLOBE: &str = "M8 1.8 A6.2 6.2 0 1 0 8 14.2 A6.2 6.2 0 1 0 8 1.8 M1.8 8 H14.2 M8 1.8 C4.5 5 4.5 11 8 14.2 M8 1.8 C11.5 5 11.5 11 8 14.2";
pub use snowy_ui::glyph::KEYBOARD;
pub const MORE: &str = "M3.5 8 H3.6 M8 8 H8.1 M12.5 8 H12.6";
pub const PIN: &str = "M9.5 2 L14 6.5 L11 7.5 L8.5 11.5 L4.5 7.5 L8.5 5 Z M6.5 9.5 L2.5 13.5";
pub const MICROPHONE: &str = "M8 1.5 A2 2 0 0 0 6 3.5 V7.5 A2 2 0 0 0 10 7.5 V3.5 A2 2 0 0 0 8 1.5 M3.5 7.5 C3.5 13 12.5 13 12.5 7.5 M8 11.8 V14.5";
pub const HEADPHONES: &str = "M2.5 12 V8 A5.5 5.5 0 0 1 13.5 8 V12 M2.5 9 H4.5 V13 H2.5 Z M11.5 9 H13.5 V13 H11.5 Z";
pub const MOUSE: &str = "M8 1.8 A4 4 0 0 0 4 5.8 V10.2 A4 4 0 0 0 12 10.2 V5.8 A4 4 0 0 0 8 1.8 M8 4.5 V6.5";
pub const PHONE: &str = "M4.5 1.5 H11.5 V14.5 H4.5 Z M7 12.5 H9";
pub const BATTERY: &str = "M2 5 H12.5 V11 H2 Z M14.3 7 V9 M4 7 V9 M6 7 V9 M8 7 V9";
pub const GAUGE: &str = "M3 12.5 A6.2 6.2 0 1 1 13 12.5 M8 9 L11 5.5";
pub const MAIL: &str = "M1.5 3.5 H14.5 V12.5 H1.5 Z M1.5 4.5 L8 9 L14.5 4.5";
pub const VIDEO: &str = "M1.5 4 H10.5 V12 H1.5 Z M10.5 7 L14.5 4.8 V11.2 L10.5 9";
pub const MUSIC: &str = "M6 12 V3.5 L13 2 V10.5 M4.2 10.2 A1.8 1.8 0 1 0 4.2 13.8 A1.8 1.8 0 1 0 4.2 10.2 \
    M11.2 8.7 A1.8 1.8 0 1 0 11.2 12.3 A1.8 1.8 0 1 0 11.2 8.7";
pub const DOCUMENT: &str = "M3.5 1.5 H9.5 L12.5 4.5 V14.5 H3.5 Z M9.5 1.5 V4.5 H12.5 M5.8 7.5 H10.2 M5.8 10 H10.2";
pub const CHECK: &str = "M3 8.5 L6.5 12 L13 4.5";

pub const BELL_RING: &str = "M8 2 A4 4 0 0 0 4 6 V9.5 L2.8 12 H13.2 L12 9.5 V6 A4 4 0 0 0 8 2 M6.3 12.2 A1.8 1.8 0 0 0 9.7 12.2";
pub const CURSOR: &str = "M4 1.8 V13 L6.9 10.3 L8.8 14.4 L10.7 13.5 L8.8 9.6 H12.7 Z";
pub const MOTION: &str = "M10 3.8 A4.2 4.2 0 1 0 10 12.2 A4.2 4.2 0 1 0 10 3.8 M1.5 5.5 H4.5 M0.8 8 H3.8 M1.5 10.5 H4.5";
pub const SWAP: &str = "M5 13 V3 M2.5 5.5 L5 3 L7.5 5.5 M11 3 V13 M8.5 10.5 L11 13 L13.5 10.5";
pub const BRUSH: &str = "M14 2 L7.2 8 L8.6 9.4 Z M6.4 8.6 C4 8.6 4.5 11.8 2 13.2 C5 14.4 8 13 8 10.2 Z";
pub const LOCK_SCREEN: &str = "M8 12.5 H2.8 Q1.8 12.5 1.8 11.5 V4 Q1.8 3 2.8 3 H13.2 Q14.2 3 14.2 4 V7 M10 10.5 H14.5 V14 H10 Z M11 10.5 V9.5 A1.25 1.25 0 0 1 13.5 9.5 V10.5";
pub const SYNC: &str = "M13.8 7 A6 6 0 0 0 3 4.8 M3 1.8 V4.8 H6 M2.2 9 A6 6 0 0 0 13 11.2 M13 14.2 V11.2 H10";

/// Filled shapes over each other, each in its own colour. All drawn for this program.
fn layers(id: &str) -> &'static [(&'static str, &'static str)] {
    match id {
        "home" => &[
            ("M3 7 L8 2.8 L13 7 V14 H9.8 V9.8 H6.2 V14 H3 Z", "#c9c9c9"),
            ("M8 1.2 L15 7.2 L13.9 8.4 L8 3.4 L2.1 8.4 L1 7.2 Z", "#e8803a"),
        ],
        "system" => &[("M1 2.5 H15 V12 H1 Z", "#1c86d1"), ("M1 2.5 H15 L1 10 Z", "#4cc2ff"), ("M5 13 H11 V14 H5 Z", "#9a9a9a")],
        "bluetooth" => &[
            ("M8 0.5 C14.5 0.5 14.5 15.5 8 15.5 C1.5 15.5 1.5 0.5 8 0.5 Z", "#0a84e8"),
            ("M7.5 3 L11 5.8 L8.8 8 L11 10.2 L7.5 13 V9.3 L5.7 11 L5 10.3 L7.3 8 L5 5.7 L5.7 5 L7.5 6.7 Z \
              M8.4 5 V6.8 L9.5 5.8 Z M8.4 9.2 V11 L9.5 10.2 Z", "#ffffff"),
        ],
        "network" => &[
            ("M8 14 L0.5 5.8 C4.5 1.8 11.5 1.8 15.5 5.8 Z", "#1170b8"),
            ("M8 14 L3 8.5 C5.7 5.9 10.3 5.9 13 8.5 Z", "#2fa8ee"),
            ("M8 14 L5.6 11.3 C6.9 10 9.1 10 10.4 11.3 Z", "#9fe0ff"),
        ],
        "personalization" => &[
            ("M14.8 1.2 C15.3 1.7 15.2 2.4 14.8 3 L8.8 10.4 L6.4 8 L13 1.4 C13.6 0.8 14.3 0.7 14.8 1.2 Z", "#c0c4c8"),
            ("M5.8 8.5 L8.3 11 C8 14 4 15.5 1 14 C3 13 2 9.5 5.8 8.5 Z", "#e8803a"),
        ],
        "apps" => &[
            ("M1.5 5 H7 V10 H1.5 Z", "#8a9099"),
            ("M1.5 10.8 H7 V15 H1.5 Z", "#6d737c"),
            ("M7.8 9 H13 V15 H7.8 Z", "#a9afb7"),
            ("M11 0.8 L15.2 5 L11 9.2 L6.8 5 Z", "#2f9be6"),
        ],
        "accounts" => &[
            ("M8 1 A3.3 3.3 0 1 0 8 7.6 A3.3 3.3 0 1 0 8 1 Z", "#2ec4a0"),
            ("M3.5 9 H12.5 C14 9 14.3 10 14.3 11 C14.3 14 11 15.2 8 15.2 C5 15.2 1.7 14 1.7 11 C1.7 10 2 9 3.5 9 Z", "#1f9d86"),
        ],
        "time" => &[
            ("M9 0.8 A6.2 6.2 0 1 0 9 13.2 A6.2 6.2 0 1 0 9 0.8 Z", "#1c86d1"),
            ("M9 0.8 C13 3 13.5 5 12 7 C10 8 9.5 5.5 7.5 5 C6 4.5 6 2 9 0.8 Z", "#5cc7f2"),
            ("M5.5 6 A4.7 4.7 0 1 0 5.5 15.4 A4.7 4.7 0 1 0 5.5 6 Z", "#d9dde1"),
            ("M5 8 H6 V10.6 H8 V11.6 H5 Z", "#30353a"),
        ],
        "accessibility" => &[
            ("M8 0.8 A1.7 1.7 0 1 0 8 4.2 A1.7 1.7 0 1 0 8 0.8 Z", "#4cc2ff"),
            ("M2.4 4.6 L6.4 5.6 H9.6 L13.6 4.6 L14 6 L10.4 7.1 V9.2 L12 14.6 L10.6 15.1 L8 10.6 L5.4 15.1 L4 14.6 L5.6 9.2 V7.1 L2 6 Z", "#1c86d1"),
        ],
        "update" => &[
            ("M8 0.8 A7.2 7.2 0 1 0 8 15.2 A7.2 7.2 0 1 0 8 0.8 Z", "#1c86d1"),
            ("M4 7.4 A4.1 4.1 0 0 1 11 5.1 L12 4.1 V7.4 H8.7 L10 6.1 A2.7 2.7 0 0 0 5.4 7.4 Z \
              M12 8.6 A4.1 4.1 0 0 1 5 10.9 L4 11.9 V8.6 H7.3 L6 9.9 A2.7 2.7 0 0 0 10.6 8.6 Z", "#ffffff"),
        ],
        _ => &[],
    }
}

pub fn color(id: &'static str, size: i32) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::builder().content_width(size).content_height(size).build();
    area.set_valign(Align::Center);
    area.set_halign(Align::Center);
    area.set_draw_func(move |_, cr, _, _| {
        cr.scale(f64::from(size) / 16.0, f64::from(size) / 16.0);
        cr.set_fill_rule(cairo::FillRule::EvenOdd);
        for (path, color) in layers(id) {
            let (Ok(path), Ok(color)) = (gsk::Path::parse(path), gdk::RGBA::parse(*color)) else { continue };
            cr.set_source_rgb(color.red().into(), color.green().into(), color.blue().into());
            path.to_cairo(cr);
            // A failed drawing leaves the shape out.
            cr.fill().ok();
        }
    });
    area
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_path_can_be_read() {
        for path in [
            DISPLAY, STORAGE, INFO, WARNING, SHIELD, PICTURE, PALETTE, START, TASKBAR, LIST, DEFAULTS, STARTUP, KEY, CLOCK, GLOBE,
            KEYBOARD, MORE, PIN, MICROPHONE, HEADPHONES, MOUSE, PHONE, BATTERY, GAUGE, MAIL, VIDEO, MUSIC, DOCUMENT, CHECK, BELL_RING, snowy_ui::glyph::TOUCHPAD, CURSOR, MOTION, SWAP, BRUSH, LOCK_SCREEN, SYNC,
        ] {
            assert!(gsk::Path::parse(path).is_ok(), "{path}");
        }
    }

    #[test]
    fn every_place_has_an_icon() {
        for page in crate::pages::PAGES.iter().filter(|page| page.parent.is_none()) {
            assert!(!layers(page.id).is_empty(), "{}", page.id);
            for (path, color) in layers(page.id) {
                assert!(gsk::Path::parse(path).is_ok() && gdk::RGBA::parse(*color).is_ok(), "{path} {color}");
            }
        }
    }
}
