//! Clock, time zone, region and keyboard.

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{glib, Align};

use super::personalization::{flag, report_damage};
use super::children;
use crate::glyphs::{CLOCK, GLOBE, KEYBOARD};
use crate::run::command;
use crate::store;
use crate::ui::View;
use crate::widgets::{column, combo, details, icon_button, label, note, Expander, Row, Toggle};
use snowy_ui::glyph::{Glyph, CLOSE, PLUS, UP};
use snowy_ui::layouts;

pub fn build(view: &Rc<View>) {
    let hero = gtk::Box::builder().spacing(24).css_classes(["hero"]).build();
    let clock = clock(view);
    clock.set_hexpand(true);
    hero.append(&clock);
    let region = region();
    for (glyph, title, value) in [(CLOCK, "Time zone", zone_name(&glib::TimeZone::local().identifier())), (GLOBE, "Region", region)] {
        let texts = column(2);
        texts.append(&label(title, "strong"));
        texts.append(&label(&value, "small"));
        let fact = gtk::Box::builder().spacing(12).valign(Align::Center).build();
        fact.append(&Glyph::new(glyph, 20).area);
        fact.append(&texts);
        hero.append(&fact);
    }
    view.add(&hero);
    children(view);
}

/// The time in large letters over the date, once a second.
fn clock(view: &Rc<View>) -> gtk::Box {
    let (time, date) = (label("", "clock"), label("", ""));
    let area = column(0);
    area.append(&time);
    area.append(&date);
    let long = store::flag("clock_24h", true);
    view.spawn(async move {
        while let Ok(now) = glib::DateTime::now_local() {
            time.set_label(&now.format(if long { "%H:%M" } else { "%-I:%M %p" }).unwrap_or_default());
            date.set_label(&now.format("%-d %B %Y, %A").unwrap_or_default());
            glib::timeout_future(Duration::from_secs(1)).await;
        }
    });
    area
}

/// "(UTC+03:00) Istanbul"
fn zone_name(id: &str) -> String {
    let now = glib::DateTime::now(&glib::TimeZone::new(Some(id))).ok();
    let offset = now.and_then(|now| now.format("%:z").ok()).map(|offset| format!("(UTC{offset}) ")).unwrap_or_default();
    format!("{offset}{}", id.rsplit('/').next().unwrap_or(id).replace('_', " "))
}

/// The variable that decides about a part of the regional format, in the order the C library looks.
fn locale(part: &str) -> String {
    let set = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
    set("LC_ALL").or_else(|| set(part)).or_else(|| set("LANG")).unwrap_or_else(|| "C".into())
}

/// "TR" from "tr_TR.UTF-8"
fn region() -> String {
    let locale = locale("LC_TIME");
    let name = locale.split(['.', '@']).next().unwrap_or(&locale);
    name.split_once('_').map_or(name, |(_, country)| country).to_owned()
}

/// Reads lines such as "Timezone=Europe/Istanbul".
fn parse_pairs(text: &str, between: &str) -> HashMap<String, String> {
    text.lines().filter_map(|line| line.split_once(between)).map(|(key, value)| (key.trim().to_owned(), value.trim().to_owned())).collect()
}

pub fn datetime(view: &Rc<View>) {
    report_damage(view);
    let hero = gtk::Box::builder().css_classes(["hero"]).build();
    hero.append(&clock(view));
    view.add(&hero);
    let system = column(4);
    view.add(&system);
    view.heading("Clock on the taskbar");
    Row::new(None, "24-hour clock", "").with(&flag(view, "clock_24h", true).area).card().add_to(view);
    Row::new(None, "Show seconds", "Uses a little more power").with(&flag(view, "clock_seconds", false).area).card().add_to(view);

    let weak = Rc::downgrade(view);
    view.spawn(async move {
        let state = command(&["timedatectl", "show"]).await;
        let zones = command(&["timedatectl", "list-timezones"]).await.unwrap_or_default();
        let Some(view) = weak.upgrade() else { return };
        let state = match state {
            Ok(text) => parse_pairs(&text, "="),
            Err(err) => return view.show_error(&err),
        };
        show_system(&view, &system, &state, zones.lines().map(str::to_owned).collect());
    });
}

fn show_system(view: &Rc<View>, area: &gtk::Box, state: &HashMap<String, String>, mut zones: Vec<String>) {
    let yes = |key: &str| state.get(key).is_some_and(|value| value == "yes");
    let current = state.get("Timezone").cloned().unwrap_or_default();
    if !zones.contains(&current) {
        zones.insert(0, current.clone());
    }
    let chosen = zones.iter().position(|zone| *zone == current);
    let names: Vec<String> = zones.iter().map(|zone| zone_name(zone)).collect();
    let names: Vec<String> = zones.iter().zip(names).map(|(id, name)| if id.contains('/') { format!("{name}, {}", id.split('/').next().unwrap_or_default()) } else { name }).collect();
    let ui = Rc::downgrade(&view.ui);
    let zone = combo(&names, chosen, move |index| {
        let (Some(ui), Some(zone)) = (ui.upgrade(), zones.get(index).cloned()) else { return };
        ui.clone().act(async move {
            let done = command(&["timedatectl", "set-timezone", &zone]).await;
            ui.reload("datetime");
            done.map(drop)
        });
    });
    zone.set_enable_search(true);
    zone.set_search_match_mode(gtk::StringFilterMatchMode::Substring);
    zone.set_expression(Some(gtk::PropertyExpression::new(gtk::StringObject::static_type(), gtk::Expression::NONE, "string")));
    area.append(&Row::new(Some(GLOBE), "Time zone", &current).with(&zone).card().area);

    let about = match (yes("CanNTP"), yes("NTPSynchronized")) {
        (false, _) => "No time service is installed",
        (_, true) => "The clock is synchronized with the internet",
        _ => "The clock has not been synchronized yet",
    };
    let ui = Rc::downgrade(&view.ui);
    let toggle = Toggle::new(yes("NTP"), move |toggle, on| {
        let (Some(ui), toggle) = (ui.upgrade(), toggle.clone()) else { return };
        ui.act(async move {
            let done = command(&["timedatectl", "set-ntp", if on { "true" } else { "false" }]).await;
            if done.is_err() {
                toggle.set(!on);
            }
            done.map(drop)
        });
    });
    toggle.area.set_sensitive(yes("CanNTP"));
    area.append(&Row::new(Some(CLOCK), "Set time automatically", about).with(&toggle.area).card().area);
}

pub fn language(view: &Rc<View>) {
    let lang = std::env::var("LANG").unwrap_or_else(|_| "C".into());
    view.heading("Language");
    Row::new(Some(GLOBE), "Display language", "Used by apps that are translated").with(&note(&lang, "value")).card().add_to(view);
    view.heading("Region");
    let example = |format: &str| glib::DateTime::now_local().and_then(|now| now.format(format)).map(String::from).unwrap_or_default();
    let expander = Expander::new(Row::new(Some(CLOCK), "Regional format", &locale("LC_TIME")), true);
    expander.add(&details(&[
        ("Short date", example("%x")),
        ("Long date", example("%-d %B %Y, %A")),
        ("Time", example("%X")),
        ("Numbers and sizes", glib::format_size(1_234_567_890).into()),
        ("Formats for numbers", locale("LC_NUMERIC")),
        ("Formats for money", locale("LC_MONETARY")),
        ("Units", locale("LC_MEASUREMENT")),
    ]));
    expander.add_to(view);
}

/// More do not fit into a keymap.
const MOST_LAYOUTS: usize = 4;

pub fn typing(view: &Rc<View>) {
    report_damage(view);
    let weak = Rc::downgrade(view);
    view.spawn(async move {
        let answer = command(&["localectl", "status"]).await;
        let Some(view) = weak.upgrade() else { return };
        let all = match answer {
            Ok(text) => parse_pairs(&text, ": "),
            Err(err) => return view.show_error(&err),
        };
        let value = |key: &str| all.get(key).filter(|value| *value != "(unset)" && *value != "n/a").cloned().unwrap_or_default();
        show_layouts(&view, chosen_layouts().unwrap_or_else(|| value("X11 Layout").split(',').map(str::to_owned).collect()));
        view.heading("Related settings");
        let expander = Expander::new(Row::new(Some(KEYBOARD), "Layout of the system", "Used until a language is added here, and in the text console"), false);
        expander.add(&details(&[
            ("Layout", value("X11 Layout")),
            ("Variant", value("X11 Variant")),
            ("Model", value("X11 Model")),
            ("Options", value("X11 Options")),
            ("Text console", value("VC Keymap")),
        ]));
        expander.add_to(&view);
    });
}

fn chosen_layouts() -> Option<Vec<String>> {
    let names: Vec<String> = store::read().ok()?.get("keyboard_layouts")?.as_array()?.iter().filter_map(|n| n.as_str().map(str::to_owned)).collect();
    (!names.is_empty()).then_some(names)
}

fn show_layouts(view: &Rc<View>, chosen: Vec<String>) {
    let known = layouts::all();
    let ui = Rc::downgrade(&view.ui);
    let save = Rc::new(move |names: Vec<String>| {
        if let Some(ui) = ui.upgrade() {
            if ui.save("keyboard_layouts", Some(names.into())) {
                ui.reload("typing");
            }
        }
    });
    view.heading("Keyboard languages");
    for (index, id) in chosen.iter().enumerate() {
        let layout = layouts::find(&known, id);
        let about = if index == 0 { "Used after signing in" } else { "" };
        let mut row = Row::new(Some(KEYBOARD), &layout.name, about).with(&note(&layout.code, "value"));
        if index > 0 {
            let (save, mut names) = (save.clone(), chosen.clone());
            names.swap(index - 1, index);
            row = row.with(&icon_button(UP, "Move up", move |_| save(names.clone())));
        }
        if chosen.len() > 1 {
            let (save, mut names) = (save.clone(), chosen.clone());
            names.remove(index);
            row = row.with(&icon_button(CLOSE, "Remove", move |_| save(names.clone())));
        }
        row.card().add_to(view);
    }
    if chosen.len() >= MOST_LAYOUTS {
        view.add(&label("No more than four are possible. Remove one to add another.", "small"));
    } else {
        let free: Vec<layouts::Layout> = known.into_iter().filter(|layout| !chosen.contains(&layout.id)).collect();
        let mut names = vec!["Choose a language".to_owned()];
        names.extend(free.iter().map(|layout| layout.name.clone()));
        let list = combo(&names, Some(0), move |index| {
            if let Some(layout) = index.checked_sub(1).and_then(|index| free.get(index)) {
                let mut names = chosen.clone();
                names.push(layout.id.clone());
                save(names);
            }
        });
        list.set_enable_search(true);
        list.set_search_match_mode(gtk::StringFilterMatchMode::Substring);
        list.set_expression(Some(gtk::PropertyExpression::new(gtk::StringObject::static_type(), gtk::Expression::NONE, "string")));
        Row::new(Some(PLUS), "Add a keyboard", "Type in the list to search it").with(&list).card().add_to(view);
    }
    view.add(&label("Windows + Space switches between them, and so does a click on the language next to the clock.", "small"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_of_the_system() {
        let all = parse_pairs("Timezone=Europe/Istanbul\nNTP=yes\nTimeUSec=Tue 2026-12-22 14:16:39 +03\n", "=");
        assert_eq!((&*all["Timezone"], &*all["NTP"]), ("Europe/Istanbul", "yes"));
        let all = parse_pairs("System Locale: LANG=tr_TR.UTF-8\n    VC Keymap: tr\n   X11 Layout: tr\n", ": ");
        assert_eq!((&*all["X11 Layout"], &*all["VC Keymap"]), ("tr", "tr"));
    }

    #[test]
    fn zones_by_city() {
        assert_eq!(zone_name("Europe/Istanbul"), "(UTC+03:00) Istanbul");
        assert!(zone_name("America/Argentina/Buenos_Aires").ends_with("Buenos Aires"));
    }
}
