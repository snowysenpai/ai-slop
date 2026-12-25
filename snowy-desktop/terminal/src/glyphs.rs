//! Icons only the terminal needs, in the same 16 × 16 space as the shared ones.

use gtk::cairo::Context;
use gtk::prelude::*;

pub const LIGHTNING: &str = "M9.5 1.5 L3.5 9 H7.5 L6.5 14.5 L12.5 7 H8.5 Z";
pub const QUESTION: &str = "M5 5 C5 1.5 11 1.5 11 5 C11 7.5 8 7.3 8 10 M8 12.8 V13";
pub const STARTUP: &str = "M2 3 H14 V7 M2 3 V12.5 H7 M2 5.5 H14 M11 14 V9 M9 11 L11 9 L13 11";
pub const INTERACTION: &str = "M3 2 V11 L5.5 8.8 L7.2 12.8 L9 12 L7.4 8.2 H10.5 Z M12 5 H14 M11 2.5 L12.5 1.5";
pub const BRUSH: &str = "M13.5 2 L6.5 9 M13.5 2 L8.5 10 M6 9 C3.5 9 4.5 13 2 13.5 C5 14.5 8.5 13.5 8 10.8 Z";
pub const PALETTE: &str = "M8 2 A6 6 0 1 0 8 14 C9.5 14 9.3 12.8 9 12 C8.6 10.8 9.4 10 10.5 10 H12 C13.4 10 14 9 14 8 A6 6 0 0 0 8 2 \
    M5 7 V7.1 M7 4.8 V4.9 M10 5 V5.1";
pub const SCREEN: &str = "M3 3.5 H13 V10.5 H3 Z M1.5 12.8 H14.5";
pub const TOOLS: &str = "M4 2 V5 L5.5 6.5 V14 M7 2 V5 L5.5 6.5 M11 2 A2 2 0 0 0 11 6.5 A2 2 0 0 0 11 2 M11 6.5 V14";
pub const KEYBOARD: &str = "M1.5 4 H14.5 V12 H1.5 Z M4 6.5 H4.1 M6.6 6.5 H6.7 M9.2 6.5 H9.3 M11.8 6.5 H11.9 M5 9.5 H11";
pub const LAYERS: &str = "M8 2 L14 5 L8 8 L2 5 Z M2 8 L8 11 L14 8 M2 11 L8 14 L14 11";
pub const COPY: &str = "M5.5 5.5 H13.5 V14 H5.5 Z M10.5 5.5 V2 H2.5 V10.5 H5.5";

/// The coloured icon of a profile: blue for PowerShell, black for other shells.
pub fn profile(command: &str, size: i32) -> gtk::DrawingArea {
    let powershell = command.contains("pwsh");
    let area = gtk::DrawingArea::builder()
        .content_width(size)
        .content_height(size)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .build();
    area.set_draw_func(move |_, cr, w, h| {
        cr.scale(f64::from(w) / 16.0, f64::from(h) / 16.0);
        // Drawing only fails if the window is gone.
        draw(cr, powershell).ok();
    });
    area
}

fn draw(cr: &Context, powershell: bool) -> Result<(), gtk::cairo::Error> {
    if powershell {
        cr.move_to(3.6, 2.5);
        cr.line_to(15.4, 2.5);
        cr.line_to(12.4, 13.5);
        cr.line_to(0.6, 13.5);
        cr.close_path();
        cr.set_source_rgb(0.17, 0.42, 0.86);
        cr.fill()?;
    } else {
        cr.rectangle(1.0, 2.5, 14.0, 11.0);
        cr.set_source_rgb(0.0, 0.0, 0.0);
        cr.fill_preserve()?;
        cr.set_source_rgb(0.8, 0.8, 0.8);
        cr.set_line_width(1.0);
        cr.stroke()?;
    }
    cr.set_source_rgb(1.0, 1.0, 1.0);
    cr.set_line_width(1.4);
    cr.move_to(5.0, 5.2);
    cr.line_to(8.0, 8.0);
    cr.line_to(4.2, 10.8);
    cr.move_to(8.2, 10.8);
    cr.line_to(11.0, 10.8);
    cr.stroke()
}
