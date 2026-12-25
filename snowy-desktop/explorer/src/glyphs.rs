//! Icons of the command bar, on the same 16 by 16 grid as the shared ones. Where Windows draws a part in blue, that
//! part is a path of its own.

use gtk::prelude::*;
use snowy_ui::glyph::Glyph;

pub const HOME: &str = "M2.5 7 L8 2 L13.5 7 V13 Q13.5 14 12.5 14 H10 V9.5 H6 V14 H3.5 Q2.5 14 2.5 13 Z";
pub const MONITOR: &str = "M2.5 2.5 H13.5 Q14.5 2.5 14.5 3.5 V10 Q14.5 11 13.5 11 H2.5 Q1.5 11 1.5 10 V3.5 Q1.5 2.5 2.5 2.5 Z M6.5 11 V13.5 M9.5 11 V13.5 M5 13.5 H11";
pub const DRIVE: &str = "M3.5 4 H12.5 L14.5 9 V12.5 H1.5 V9 Z M1.5 9 H14.5 M12 10.8 H12.2";
pub const TRASH: &str = "M2.5 4 H13.5 M6 4 V3 Q6 1.8 7 1.8 H9 Q10 1.8 10 3 V4 M3.7 4 L4.6 13 Q4.7 14.2 5.8 14.2 H10.2 Q11.3 14.2 11.4 13 L12.3 4 M6.7 6.8 V11.5 M9.3 6.8 V11.5";
pub const NETWORK: &str = "M8 1.8 A6.2 6.2 0 1 0 8 14.2 A6.2 6.2 0 1 0 8 1.8 M1.8 8 H14.2 M8 1.8 C4.5 5 4.5 11 8 14.2 M8 1.8 C11.5 5 11.5 11 8 14.2";
pub const CIRCLE: &str = "M8 1.5 A6.5 6.5 0 1 0 8 14.5 A6.5 6.5 0 1 0 8 1.5";
pub const PLUS_IN: &str = "M8 5 V11 M5 8 H11";
pub const CUT: &str = "M4 1.5 L10 10.3 M12 1.5 L6 10.3";
pub const CUT_IN: &str = "M4.4 9.8 A2.1 2.1 0 1 0 4.4 14 A2.1 2.1 0 1 0 4.4 9.8 M11.6 9.8 A2.1 2.1 0 1 0 11.6 14 A2.1 2.1 0 1 0 11.6 9.8";
pub const COPY: &str = "M5 12.5 H3.5 Q1.8 12.5 1.8 10.8 V6 Q1.8 4.3 3.5 4.3 H5";
pub const COPY_IN: &str = "M6.8 2 H12.5 Q14.2 2 14.2 3.7 V9.3 Q14.2 11 12.5 11 H8.5 Q6.8 11 6.8 9.3 V3.7 Q6.8 2 8.5 2";
pub const PASTE: &str = "M5.5 3 H4 Q2.5 3 2.5 4.5 V13 Q2.5 14.5 4 14.5 H6 M10.5 3 H12 Q13.3 3 13.3 4.2 M5.5 1.5 H10.5 V4.3 H5.5 Z";
pub const PASTE_IN: &str = "M9 6.5 H13 Q14.3 6.5 14.3 7.8 V13.2 Q14.3 14.5 13 14.5 H9 Q7.7 14.5 7.7 13.2 V7.8 Q7.7 6.5 9 6.5";
pub const RENAME: &str = "M9 3.3 H3.2 Q1.5 3.3 1.5 5 V11 Q1.5 12.7 3.2 12.7 H9 M12.8 3.5 Q14.5 3.7 14.5 5.3 V10.7 Q14.5 12.3 12.8 12.5 M3.7 10.5 L5.8 5.3 L7.9 10.5 M4.5 8.8 H7.1";
pub const RENAME_IN: &str = "M10.8 1.8 V14.2 M9.4 1.8 H12.2 M9.4 14.2 H12.2";
pub const SORT: &str = "M5 13.5 V2.5 M1.8 5.7 L5 2.5 L8.2 5.7";
pub const SORT_IN: &str = "M11 2.5 V13.5 M7.8 10.3 L11 13.5 L14.2 10.3";
pub const LINES: &str = "M1 3.5 H15 M1 6.5 H15 M1 9.5 H15 M1 12.5 H15";
pub const GRID: &str = "M2 2.5 H6.5 V7 H2 Z M9.5 2.5 H14 V7 H9.5 Z M2 9.5 H6.5 V14 H2 Z M9.5 9.5 H14 V14 H9.5 Z";
pub const PANE: &str = "M9.5 3 H3.2 Q1.5 3 1.5 4.7 V11.3 Q1.5 13 3.2 13 H9.5";
pub const PANE_IN: &str = "M9.5 3 H12.8 Q14.5 3 14.5 4.7 V11.3 Q14.5 13 12.8 13 H9.5 Z M11.3 6 H12.7 M11.3 8 H12.7 M11.3 10 H12.7";
pub const MORE: &str = "M3 8 H3.2 M7.9 8 H8.1 M12.8 8 H13";
pub const PIN: &str = "M9.5 2 L14 6.5 L12.5 7 L10 9.5 L9.7 12 L4 6.3 L6.5 6 L9 3.5 Z M6.5 9.5 L2.5 13.5";
pub const CLOCK: &str = "M8 1.8 A6.2 6.2 0 1 0 8 14.2 A6.2 6.2 0 1 0 8 1.8 M8 4.5 V8.5 H11";
pub const OPEN: &str = "M8 3 H4 Q2.5 3 2.5 4.5 V12 Q2.5 13.5 4 13.5 H11.5 Q13 13.5 13 12 V8.5 M10 2.5 H13.5 V6 M13.5 2.5 L7.5 8.5";
pub const TAB: &str = "M2.5 3 H13.5 Q14.5 3 14.5 4 V12 Q14.5 13 13.5 13 H2.5 Q1.5 13 1.5 12 V4 Q1.5 3 2.5 3 Z M1.5 6.5 H14.5 M8 3 V6.5";
pub const INFO: &str = "M8 1.8 A6.2 6.2 0 1 0 8 14.2 A6.2 6.2 0 1 0 8 1.8 M8 7.3 V11.3 M8 4.8 V4.9";
pub const EYE: &str = "M1.2 8 C4 3 12 3 14.8 8 C12 13 4 13 1.2 8 Z M8 5.8 A2.2 2.2 0 1 0 8 10.2 A2.2 2.2 0 1 0 8 5.8";
pub const RESTORE: &str = "M2.5 6 H10 A3.8 3.8 0 0 1 10 13.6 H6 M5.5 3 L2.5 6 L5.5 9";
pub const FILE: &str = "M4 1.8 H9.5 L13 5.3 V13 Q13 14.2 11.8 14.2 H4.2 Q3 14.2 3 13 V3 Q3 1.8 4.2 1.8 M9.3 2 V5.5 H12.8";
pub const LINK: &str = "M6.8 9.2 L9.2 6.8 M7.5 4.8 L9 3.3 A2.6 2.6 0 0 1 12.7 7 L11.2 8.5 M8.5 11.2 L7 12.7 A2.6 2.6 0 0 1 3.3 9 L4.8 7.5";
pub const CHECK: &str = "M3 8.5 L6.5 12 L13 4.5";
pub const SELECT: &str = "M2 2 H14 V14 H2 Z M4.8 8.2 L7 10.4 L11.2 5.8";
pub const EJECT: &str = "M3 9.5 L8 3.5 L13 9.5 Z M3 12.5 H13";

/// An icon with a blue part.
pub fn duo(white: &'static str, blue: &'static str, size: i32) -> gtk::Widget {
    let both = gtk::Overlay::builder().child(&Glyph::new(white, size).area).can_target(false).valign(gtk::Align::Center).build();
    if !blue.is_empty() {
        let part = Glyph::new(blue, size).area;
        part.add_css_class("accent");
        both.add_overlay(&part);
    }
    both.upcast()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_path_can_be_read() {
        for path in [
            HOME, MONITOR, DRIVE, TRASH, NETWORK, CIRCLE, PLUS_IN, CUT, CUT_IN, COPY, COPY_IN, PASTE, PASTE_IN, RENAME, RENAME_IN, SORT,
            SORT_IN, LINES, GRID, PANE, PANE_IN, MORE, PIN, CLOCK, OPEN, TAB, INFO, EYE, RESTORE, FILE, LINK, CHECK, SELECT, EJECT,
        ] {
            assert!(gtk::gsk::Path::parse(path).is_ok(), "{path}");
        }
    }
}
