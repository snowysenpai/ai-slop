//! Line icons drawn for this app on a 16×16 grid, in the text colour of the widget that holds them.
//!
//! The path language is a small part of SVG's (`M L H V Z C`, absolute only) plus two shortcuts:
//! `O cx cy r` is a circle and `A cx cy r from to` an arc in degrees.

use gtk::prelude::*;

pub const MENU: &str = "M 1.5 4 H 14.5 M 1.5 8 H 14.5 M 1.5 12 H 14.5";
pub const PROCESSES: &str = "M 1.5 1.5 H 6.8 V 6.8 H 1.5 Z M 9.2 1.5 H 14.5 V 6.8 H 9.2 Z M 1.5 9.2 H 6.8 V 14.5 H 1.5 Z M 9.2 11.85 H 14.5";
pub const PERFORMANCE: &str = "M 1.5 2.5 H 14.5 V 13.5 H 1.5 Z M 3.5 8.5 H 5.3 L 7 5 L 9.2 11 L 10.6 8.5 H 12.5";
pub const HISTORY: &str = "O 8 8 6.5 M 8 4 V 8 L 11 9.8";
pub const STARTUP: &str = "A 8 10.5 6.5 170 370 M 8 10.5 L 11.2 6.2 O 8 10.5 1";
pub const USERS: &str = "O 6 5 2.7 M 1.3 14 C 1.3 8.5 10.7 8.5 10.7 14 Z M 10.5 2.6 C 13.6 2.6 13.6 7.4 10.5 7.4 M 12.3 9.6 C 14 10.4 14.8 12 14.8 14 H 13";
pub const DETAILS: &str = "M 1.5 3.5 H 2.7 M 5 3.5 H 14.5 M 1.5 8 H 2.7 M 5 8 H 14.5 M 1.5 12.5 H 2.7 M 5 12.5 H 14.5";
pub const SERVICES: &str = "M 8 1.3 L 13.8 4.65 V 11.35 L 8 14.7 L 2.2 11.35 V 4.65 Z O 8 8 2.4";
pub const SENSORS: &str = "M 6.2 8.6 V 3.2 A 8 3.2 1.8 180 360 M 9.8 3.2 V 8.6 A 8 11.4 3.2 -56 236 M 8 6 V 11.4 O 8 11.4 0.8";
pub const SETTINGS: &str = "O 8 8 2.2 O 8 8 4.8 M 8 1.2 V 3.2 M 8 12.8 V 14.8 M 1.2 8 H 3.2 M 12.8 8 H 14.8 M 3.2 3.2 L 4.6 4.6 M 11.4 11.4 L 12.8 12.8 M 12.8 3.2 L 11.4 4.6 M 4.6 11.4 L 3.2 12.8";
pub const RUN: &str = "M 14 7 V 1.5 H 1.5 V 14 H 7 M 1.5 5 H 14 O 11.5 11.5 3.5 M 11.5 9.7 V 13.3 M 9.7 11.5 H 13.3";
pub const END: &str = "O 8 8 6.5 M 3.5 12.5 L 12.5 3.5";
pub const LEAF: &str = "M 2 14 L 9 7 M 4 12 C 1 6 6 2 14 2 C 14 10 10 15 4 12 Z";
pub const MORE: &str = "O 3 8 0.6 O 8 8 0.6 O 13 8 0.6";
pub const CHECK: &str = "M 2.5 8.5 L 6 12 L 13.5 4.5";
pub const PLAY: &str = "M 4 2.5 L 13 8 L 4 13.5 Z";
pub const STOP: &str = "M 2.5 2.5 H 13.5 V 13.5 H 2.5 Z";
pub const RESTART: &str = "A 8 8 5.8 -150 150 M 2.6 1.8 V 5.4 H 6.2";
pub const SIGN_OUT: &str = "O 6 5 2.7 M 1.3 14 C 1.3 8.5 8 8.8 9 10.5 M 10.5 10.5 L 14.5 14.5 M 14.5 10.5 L 10.5 14.5";

fn trace(cr: &gtk::cairo::Context, path: &str) {
    let mut tokens = path.split_whitespace().peekable();
    while let Some(op) = tokens.next() {
        let mut n = || tokens.next().and_then(|t| t.parse::<f64>().ok()).expect("icon paths are constants");
        match op {
            "M" => cr.move_to(n(), n()),
            "L" => cr.line_to(n(), n()),
            "H" => {
                let (_, y) = cr.current_point().unwrap_or_default();
                cr.line_to(n(), y);
            }
            "V" => {
                let (x, _) = cr.current_point().unwrap_or_default();
                cr.line_to(x, n());
            }
            "C" => cr.curve_to(n(), n(), n(), n(), n(), n()),
            "O" => {
                let (x, y, r) = (n(), n(), n());
                cr.new_sub_path();
                cr.arc(x, y, r, 0.0, std::f64::consts::TAU);
            }
            "A" => {
                let (x, y, r, from, to) = (n(), n(), n(), n(), n());
                cr.new_sub_path();
                cr.arc(x, y, r, from.to_radians(), to.to_radians());
            }
            "Z" => cr.close_path(),
            other => unreachable!("unknown icon command {other}"),
        }
    }
}

pub fn icon(path: &'static str) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::builder()
        .content_width(16)
        .content_height(16)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .build();
    area.set_draw_func(move |area, cr, w, h| {
        let c = area.color();
        cr.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, c.alpha() as f64);
        cr.scale(w as f64 / 16.0, h as f64 / 16.0);
        cr.set_line_width(1.1);
        cr.set_line_cap(gtk::cairo::LineCap::Round);
        cr.set_line_join(gtk::cairo::LineJoin::Round);
        trace(cr, path);
        let _ = cr.stroke();
    });
    area
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_parses() {
        let surface = gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, 16, 16).unwrap();
        let cr = gtk::cairo::Context::new(&surface).unwrap();
        for path in [
            MENU, PROCESSES, PERFORMANCE, HISTORY, STARTUP, USERS, DETAILS, SERVICES, SENSORS, SETTINGS, RUN, END,
            LEAF, MORE, CHECK, PLAY, STOP, RESTART, SIGN_OUT,
        ] {
            trace(&cr, path);
        }
        assert!(cr.status().is_ok());
    }
}
