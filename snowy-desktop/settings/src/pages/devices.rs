//! Mouse, touchpad, keyboard, notifications and accessibility: single values that the desktop follows at once.

use std::rc::Rc;

use super::personalization::{flag, report_damage};
use crate::glyphs::{BELL_RING, CLOCK, CURSOR, KEYBOARD, MOTION, MOUSE, SWAP};
use snowy_ui::glyph::TOUCHPAD;
use crate::store;
use crate::ui::View;
use crate::widgets::{combo, slider, Expander, Row};

/// A card with a switch.
fn switch(view: &Rc<View>, glyph: &'static str, title: &str, about: &str, key: &'static str, default: bool) {
    Row::new(Some(glyph), title, about).with(&flag(view, key, default).area).card().add_to(view);
}

fn number(key: &str) -> Option<f64> {
    store::read().ok()?.get(key)?.as_f64()
}

/// A slider that keeps a whole number between two limits, shown to the user as 0 to 100.
fn scaled(view: &Rc<View>, key: &'static str, (min, max): (f64, f64), usual: f64) -> gtk::Box {
    let shown = (number(key).unwrap_or(usual) - min) / (max - min) * 100.0;
    let ui = Rc::downgrade(&view.ui);
    let (area, _) = slider(0.0, shown.clamp(0.0, 100.0), move |value| {
        if let Some(ui) = ui.upgrade() {
            ui.save(key, Some(((min + value / 100.0 * (max - min)).round() as i64).into()));
        }
    });
    area
}

/// A list of numbers with names.
fn choice(view: &Rc<View>, key: &'static str, values: &'static [(&'static str, i64)], usual: i64) -> gtk::DropDown {
    let current = number(key).map_or(usual, |n| n as i64);
    let names: Vec<&str> = values.iter().map(|(name, _)| *name).collect();
    let ui = Rc::downgrade(&view.ui);
    combo(&names, values.iter().position(|(_, value)| *value == current), move |index| {
        if let Some(ui) = ui.upgrade() {
            ui.save(key, Some(values[index].1.into()));
        }
    })
}

pub fn mouse(view: &Rc<View>) {
    report_damage(view);
    let left = store::flag("mouse_left_handed", false);
    let ui = Rc::downgrade(&view.ui);
    let primary = combo(&["Left", "Right"], Some(usize::from(left)), move |index| {
        if let Some(ui) = ui.upgrade() {
            ui.save("mouse_left_handed", Some((index == 1).into()));
        }
    });
    Row::new(Some(MOUSE), "Primary mouse button", "").with(&primary).card().add_to(view);
    let speed = scaled(view, "mouse_speed", (0.0, 100.0), 50.0);
    Row::new(Some(CURSOR), "Mouse pointer speed", "").with(&speed).card().add_to(view);
    switch(view, MOTION, "Enhance pointer precision", "Fast movements carry the pointer further", "mouse_acceleration", true);
    view.heading("Scrolling");
    switch(view, SWAP, "Natural scrolling", "Content moves in the direction of your finger", "mouse_natural_scroll", false);
}

pub fn touchpad(view: &Rc<View>) {
    report_damage(view);
    switch(view, TOUCHPAD, "Touchpad", "", "touchpad", true);
    switch(view, MOUSE, "Leave touchpad on when a mouse is connected", "Off avoids accidental clicks", "touchpad_with_mouse", true);
    let speed = scaled(view, "touchpad_speed", (0.0, 100.0), 50.0);
    Row::new(Some(CURSOR), "Cursor speed", "").with(&speed).card().add_to(view);
    view.heading("Gestures & interaction");
    let taps = Expander::new(Row::new(Some(TOUCHPAD), "Taps", "Tap instead of pressing the touchpad down"), true);
    let tap = flag(view, "touchpad_tap", true);
    taps.add(&Row::new(None, "Tap with a finger to click", "Two fingers make a right click").with(&tap.area).area);
    let typing = flag(view, "touchpad_while_typing", false);
    taps.add(&Row::new(None, "Keep the touchpad on while typing", "Off avoids accidental clicks").with(&typing.area).area);
    taps.add_to(view);
    switch(view, SWAP, "Natural scrolling", "Content moves in the direction of your fingers", "touchpad_natural_scroll", false);
}

pub fn keyboard(view: &Rc<View>) {
    report_damage(view);
    view.heading("Holding a key down");
    let delay = choice(view, "repeat_delay", &[("Short", 250), ("Medium", 400), ("Long", 600), ("Very long", 1000)], 400);
    Row::new(Some(CLOCK), "Delay before it repeats", "").with(&delay).card().add_to(view);
    let rate = scaled(view, "repeat_rate", (5.0, 60.0), 30.0);
    Row::new(Some(KEYBOARD), "Repeat speed", "").with(&rate).card().add_to(view);
    let entry = gtk::Entry::builder().placeholder_text("Hold a key here to try it").width_chars(30).build();
    Row::new(None, "Try it", "").with(&entry).card().add_to(view);
    view.heading("Related settings");
    view.add(&super::card(view, "typing"));
}

const SECONDS: &[(&str, i64)] = &[("5 seconds", 5), ("7 seconds", 7), ("15 seconds", 15), ("30 seconds", 30), ("1 minute", 60), ("5 minutes", 300)];

pub fn notifications(view: &Rc<View>) {
    report_damage(view);
    switch(
        view, BELL_RING, "Do not disturb", "Notifications go straight to the notification center; only urgent ones are shown",
        "do_not_disturb", false,
    );
    let time = choice(view, "notification_seconds", SECONDS, 5);
    Row::new(Some(CLOCK), "Dismiss notifications after this amount of time", "").with(&time).card().add_to(view);
}

pub fn accessibility(view: &Rc<View>) {
    report_damage(view);
    view.heading("Vision");
    let size = choice(view, "cursor_size", &[("Small", 24), ("Medium", 32), ("Large", 48), ("Very large", 64)], 24);
    Row::new(Some(CURSOR), "Mouse pointer size", "Used from the next sign-in on").with(&size).card().add_to(view);
    switch(view, MOTION, "Animation effects", "Movement in the taskbar, Start and the programs of this desktop", "animations", true);
    let time = choice(view, "notification_seconds", SECONDS, 5);
    Row::new(Some(CLOCK), "Dismiss notifications after this amount of time", "").with(&time).card().add_to(view);
    view.heading("Interaction");
    for id in ["mouse", "touchpad", "keyboard"] {
        view.add(&super::card(view, id));
    }
}
