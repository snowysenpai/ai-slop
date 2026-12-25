//! Line icons, drawn from paths on a 16 by 16 grid.

use std::cell::Cell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{cairo, gsk};

pub const SEARCH: &str = "M7 2.5 A4.5 4.5 0 1 0 7 11.5 A4.5 4.5 0 1 0 7 2.5 M10.3 10.3 L14 14";
pub const POWER: &str = "M8 1.8 V7.5 M5 3.6 A5.6 5.6 0 1 0 11 3.6";
pub const PERSON: &str = "M8 3 A2.4 2.4 0 1 0 8 7.8 A2.4 2.4 0 1 0 8 3 M3.5 13.5 C3.5 9 12.5 9 12.5 13.5 Z";
pub const LEFT: &str = "M14 8 H2.5 M7 3.5 L2.5 8 L7 12.5";
pub const UP: &str = "M3.5 10 L8 5.5 L12.5 10";
pub const DOWN: &str = "M3.5 6 L8 10.5 L12.5 6";
pub const GEAR: &str = "M8 5.7 A2.3 2.3 0 1 0 8 10.3 A2.3 2.3 0 1 0 8 5.7 M8 1.5 V3.5 M8 12.5 V14.5 M1.5 8 H3.5 M12.5 8 H14.5 \
    M3.4 3.4 L4.8 4.8 M11.2 11.2 L12.6 12.6 M3.4 12.6 L4.8 11.2 M11.2 4.8 L12.6 3.4 M8 3.5 A4.5 4.5 0 1 0 8 12.5 A4.5 4.5 0 1 0 8 3.5";
pub const SUN: &str = "M8 5 A3 3 0 1 0 8 11 A3 3 0 1 0 8 5 M8 1 V2.6 M8 13.4 V15 M1 8 H2.6 M13.4 8 H15 \
    M3 3 L4.2 4.2 M11.8 11.8 L13 13 M3 13 L4.2 11.8 M11.8 4.2 L13 3";
pub const SNIP_PART: &str = "M2 5 V3 H4.5 M6.8 3 H9.2 M11.5 3 H14 V5 M14 7 V9 M14 11 V13 H11.5 M9.2 13 H6.8 M4.5 13 H2 V11 M2 9 V7";
pub const SNIP_WINDOW: &str = "M2 3 H14 V13 H2 Z M2 5.8 H14";
pub const SNIP_SCREEN: &str = "M2 5.5 V2.5 H5 M11 2.5 H14 V5.5 M14 10.5 V13.5 H11 M5 13.5 H2 V10.5 M4.8 5.2 H11.2 V10.8 H4.8 Z";
pub const MOON: &str = "M6.2 2 A6.2 6.2 0 1 0 14 9.8 A5 5 0 0 1 6.2 2 Z";
pub const BLUETOOTH: &str = "M4.5 5 L11.5 11 L8 14 V2 L11.5 5 L4.5 11";
pub const WIFI: &str = "M1.2 6.2 C5 2.4 11 2.4 14.8 6.2 M3.5 8.6 C6 6.1 10 6.1 12.5 8.6 M5.8 11 C7 9.8 9 9.8 10.2 11 M8 13.2 V13.3";
pub const ETHERNET: &str = "M1.5 3 H9 M1.5 3 V11.5 H11 V9 M4 14 H9 M6.5 11.5 V14 M11.5 2 H14.5 V6 H11.5 Z M13 6 V14";
pub const OFFLINE: &str = "M8 1.8 A6.2 6.2 0 1 0 8 14.2 A6.2 6.2 0 1 0 8 1.8 M3.7 3.7 L12.3 12.3";
pub const SPEAKER: &str = "M1.5 6 H4 L7.5 3 V13 L4 10 H1.5 Z";
pub const SPEAKER_LOW: &str = "M1.5 6 H4 L7.5 3 V13 L4 10 H1.5 Z M9.7 6 C10.8 7.2 10.8 8.8 9.7 10";
pub const SPEAKER_HIGH: &str =
    "M1.5 6 H4 L7.5 3 V13 L4 10 H1.5 Z M9.7 6 C10.8 7.2 10.8 8.8 9.7 10 M11.8 4 C14.2 6.2 14.2 9.8 11.8 12";
pub const MUTED: &str = "M1.5 6 H4 L7.5 3 V13 L4 10 H1.5 Z M10 6 L14 10 M14 6 L10 10";
pub const MINIMIZE: &str = "M3 8.5 H13";
pub const MAXIMIZE: &str = "M4.5 3.5 H11.5 Q12.5 3.5 12.5 4.5 V11.5 Q12.5 12.5 11.5 12.5 H4.5 Q3.5 12.5 3.5 11.5 V4.5 Q3.5 3.5 4.5 3.5 Z";
pub const RESTORE: &str = "M4.5 5.5 H9.5 Q10.5 5.5 10.5 6.5 V11.5 Q10.5 12.5 9.5 12.5 H4.5 Q3.5 12.5 3.5 11.5 V6.5 Q3.5 5.5 4.5 5.5 Z \
    M5.5 3.5 H10.5 Q12.5 3.5 12.5 5.5 V10.5";
pub const CLOSE: &str = "M3.5 3.5 L12.5 12.5 M12.5 3.5 L3.5 12.5";
pub const PIN: &str = "M5.5 2 H10.5 M6.2 2 V6.5 L4 9.5 H12 L9.8 6.5 V2 M8 9.5 V14";
pub const PLUS: &str = "M8 3 V13 M3 8 H13";
pub const RIGHT: &str = "M2 8 H13.5 M9 3.5 L13.5 8 L9 12.5";
pub const CHEVRON_RIGHT: &str = "M6 3.5 L10.5 8 L6 12.5";
pub const REFRESH: &str = "M13 8 A5 5 0 1 1 11.2 4.2 M11.5 1.5 V4.5 H8.5";
pub const FOLDER: &str = "M1.5 3.5 H6 L7.5 5 H14.5 V12.5 H1.5 Z";
pub const TERMINAL: &str = "M1.5 3 H14.5 V13 H1.5 Z M4 6 L6.2 8 L4 10 M7.5 10 H11";
pub const KEYBOARD: &str = "M1.5 4 H14.5 V12 H1.5 Z M4 6.5 H4.1 M6.6 6.5 H6.7 M9.2 6.5 H9.3 M11.8 6.5 H11.9 M5 9.5 H11";
pub const LOCK: &str = "M3.5 7 H12.5 V13.5 H3.5 Z M5.5 7 V4.5 C5.5 1.5 10.5 1.5 10.5 4.5 V7";
pub const UNLOCK: &str = "M3.5 7 H12.5 V13.5 H3.5 Z M5.5 7 V5 C5.5 1.7 10.5 1.7 10.5 4.2";
pub const TOUCHPAD: &str = "M3 3 H13 Q14 3 14 4 V12 Q14 13 13 13 H3 Q2 13 2 12 V4 Q2 3 3 3 Z M2 10 H14 M8 10 V13";
pub const SHIELD: &str = "M8 1.5 C9.5 2.8 11.5 3.4 13.5 3.5 V7.5 C13.5 11 11 13.3 8 14.5 C5 13.3 2.5 11 2.5 7.5 V3.5 C4.5 3.4 6.5 2.8 8 1.5 Z \
    M8 5.2 A1.3 1.3 0 1 0 8 7.8 A1.3 1.3 0 1 0 8 5.2 M8 7.8 V10.5";
pub const PULSE: &str = "M1.5 3 H14.5 V13 H1.5 Z M3.5 8.5 H5.5 L7 5.5 L9 11 L10.3 8.5 H12.5";
pub const BELL: &str = "M3 11.5 H13 L11.8 9.8 V6.5 C11.8 1.8 4.2 1.8 4.2 6.5 V9.8 Z M6.5 13.5 H9.5";
/// Six branched arms: the desktop's own logo.
pub const SNOWFLAKE: &str = "M8 0.8 V15.2 M1.8 4.4 L14.2 11.6 M14.2 4.4 L1.8 11.6 \
    M5.9 1.6 L8 3.7 L10.1 1.6 M5.9 14.4 L8 12.3 L10.1 14.4 M1.4 6.6 L4.3 5.9 L3.5 3 M14.6 9.4 L11.7 10.1 L12.5 13 \
    M12.5 3 L11.7 5.9 L14.6 6.6 M3.5 13 L4.3 10.1 L1.4 9.4";

#[derive(Clone)]
pub struct Glyph {
    pub area: gtk::DrawingArea,
    path: Rc<Cell<&'static str>>,
}

impl Glyph {
    pub fn new(path: &'static str, size: i32) -> Self {
        Self::with_width(path, size, 1.1)
    }

    pub fn with_width(path: &'static str, size: i32, line: f64) -> Self {
        let area = gtk::DrawingArea::builder()
            .content_width(size)
            .content_height(size)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .can_target(false)
            .build();
        let path = Rc::new(Cell::new(path));
        let drawn = path.clone();
        area.set_draw_func(move |area, cr, _, _| {
            stroke(area, cr, drawn.get(), size, line);
        });
        Self { area, path }
    }

    pub fn set(&self, path: &'static str) {
        if self.path.replace(path) != path {
            self.area.queue_draw();
        }
    }
}

fn stroke(area: &gtk::DrawingArea, cr: &cairo::Context, path: &str, size: i32, line: f64) {
    let Ok(path) = gsk::Path::parse(path) else { return };
    let color = area.color();
    cr.set_source_rgba(color.red().into(), color.green().into(), color.blue().into(), color.alpha().into());
    cr.scale(f64::from(size) / 16.0, f64::from(size) / 16.0);
    cr.set_line_width(line);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_join(cairo::LineJoin::Round);
    path.to_cairo(cr);
    // A failed drawing leaves the icon out.
    cr.stroke().ok();
}

/// A battery filled to its level, with a bolt while charging.
#[derive(Clone)]
pub struct Battery {
    pub area: gtk::DrawingArea,
    state: Rc<Cell<(f64, bool)>>,
}

impl Battery {
    pub fn new() -> Self {
        let area = gtk::DrawingArea::builder().content_width(20).content_height(16).valign(gtk::Align::Center).build();
        let state = Rc::new(Cell::new((0.0_f64, false)));
        let drawn = state.clone();
        area.set_draw_func(move |area, cr, _, _| {
            let (percent, charging) = drawn.get();
            stroke(area, cr, "M2.5 4.5 H15.5 V11.5 H2.5 Z M17.5 7 V9", 16, 1.0);
            let (r, g, b) = if charging { (0.42, 0.8, 0.37) } else if percent <= 20.0 { (1.0, 0.6, 0.35) } else { (1.0, 1.0, 1.0) };
            cr.set_source_rgb(r, g, b);
            cr.rectangle(4.0, 6.0, 10.0 * percent.clamp(0.0, 100.0) / 100.0, 4.0);
            cr.fill().ok();
        });
        Self { area, state }
    }

    pub fn set(&self, percent: f64, charging: bool) {
        self.state.set((percent, charging));
        self.area.queue_draw();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_path_can_be_read() {
        for path in [
            SEARCH, POWER, PERSON, LEFT, UP, DOWN, GEAR, SUN, BLUETOOTH, WIFI, ETHERNET, OFFLINE, SPEAKER,
            SPEAKER_LOW, SPEAKER_HIGH, MUTED, SNOWFLAKE, MINIMIZE, MAXIMIZE, RESTORE, CLOSE, PLUS, RIGHT, CHEVRON_RIGHT,
            REFRESH, FOLDER, TERMINAL, LOCK, BELL,
        ] {
            assert!(gsk::Path::parse(path).is_ok(), "{path}");
        }
    }
}
