//! The calendar that opens from the clock.

use std::cell::Cell;
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;

use crate::flyout::Flyout;
use crate::notify::Notifications;
use snowy_ui::glyph::{Glyph, DOWN, UP};

const WEEKS: i32 = 6;

pub fn build(app: &gtk::Application, notes: &Rc<Notifications>) -> Flyout {
    let today = gtk::Label::builder().xalign(0.0).css_classes(["today"]).build();
    let month = gtk::Label::builder().xalign(0.0).hexpand(true).css_classes(["heading"]).build();
    let days = gtk::Grid::builder().column_homogeneous(true).row_homogeneous(true).css_classes(["days"]).build();
    let header = gtk::Box::builder().css_classes(["month"]).build();
    header.append(&month);

    // Months from the current one.
    let offset = Rc::new(Cell::new(0));
    let show = {
        let (today, month, days, offset) = (today.clone(), month.clone(), days.clone(), offset.clone());
        Rc::new(move || fill(&today, &month, &days, offset.get()))
    };
    for (glyph, step) in [(UP, -1), (DOWN, 1)] {
        let button = gtk::Button::builder().child(&Glyph::new(glyph, 14).area).css_classes(["power"]).build();
        let (offset, show) = (offset.clone(), show.clone());
        button.connect_clicked(move |_| {
            offset.set(offset.get() + step);
            show();
        });
        header.append(&button);
    }

    let panel = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["panel"])
        .width_request(336)
        .build();
    panel.append(&today);
    panel.append(&header);
    panel.append(&days);
    let both = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .halign(gtk::Align::End)
        .valign(gtk::Align::End)
        .build();
    both.append(&notes.panel);
    both.append(&panel);
    let flyout = Flyout::with_parts(app, "calendar", &both, &[notes.panel.upcast_ref(), panel.upcast_ref()], None);
    let notes = notes.clone();
    flyout.on_open(move || {
        notes.close_popups();
        offset.set(0);
        show();
    });
    flyout
}

fn fill(today: &gtk::Label, month: &gtk::Label, days: &gtk::Grid, offset: i32) {
    while let Some(child) = days.first_child() {
        days.remove(&child);
    }
    let Ok(now) = glib::DateTime::now_local() else { return };
    let format = |date: &glib::DateTime, pattern: &str| date.format(pattern).map(|t| t.to_string()).unwrap_or_default();
    today.set_label(&format(&now, "%-d %B %A"));
    // Noon, so that a changed clock cannot move a day.
    let first = glib::DateTime::from_local(now.year(), now.month(), 1, 12, 0, 0.0).and_then(|d| d.add_months(offset));
    let Ok(first) = first else { return };
    month.set_label(&format(&first, "%OB %Y"));
    // Weeks begin on Monday.
    let Ok(begin) = first.add_days(1 - first.day_of_week()) else { return };
    for index in 0..7 * (WEEKS + 1) {
        let (column, row) = (index % 7, index / 7);
        let Ok(date) = begin.add_days(if row == 0 { index } else { index - 7 }) else { continue };
        let label = if row == 0 {
            gtk::Label::builder().label(format(&date, "%a")).css_classes(["weekday"]).build()
        } else {
            gtk::Label::new(Some(&date.day_of_month().to_string()))
        };
        label.set_halign(gtk::Align::Center);
        if row > 0 {
            label.add_css_class("day");
            if date.month() != first.month() {
                label.add_css_class("other");
            }
            if (date.year(), date.day_of_year()) == (now.year(), now.day_of_year()) {
                label.add_css_class("now");
            }
        }
        days.attach(&label, column, row, 1, 1);
    }
}
