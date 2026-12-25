//! Night light: warmer colors in the evening. The compositor changes them and watches the clock.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use serde_json::{json, Value};

use crate::link::Link;
use crate::ui::View;
use crate::widgets::{column, combo, label, slider, Expander, Row, Toggle};
use crate::{glyphs, link};
use snowy_ui::glyph::MOON;

const SCHEDULES: [&str; 3] = ["off", "sun", "hours"];

#[derive(Clone, Debug, PartialEq)]
pub struct Night {
    /// As the compositor keeps it.
    pub values: Value,
    /// Sunset and sunrise in minutes since midnight.
    pub sun: Option<(u32, u32)>,
}

impl Night {
    pub fn read(line: &str) -> Option<Self> {
        let event: Value = serde_json::from_str(line).ok()?;
        let event = event.get("night")?;
        let minute = |index: usize| Some(event["sun"].get(index)?.as_u64()? as u32);
        Some(Self { values: event["night"].clone(), sun: minute(0).zip(minute(1)) })
    }

    pub fn on(&self) -> bool {
        self.values["on"].as_bool().unwrap_or(false)
    }

    fn minute(&self, name: &str) -> u32 {
        self.values[name].as_u64().unwrap_or(0) as u32
    }

    /// In a few words, for the row that leads here.
    pub fn about(&self) -> String {
        let hours = |from, to| format!("{} – {}", time(from), time(to));
        match (self.values["schedule"].as_str(), self.sun) {
            (Some("hours"), _) => format!("On from {}", hours(self.minute("from"), self.minute("to"))),
            (Some("sun"), Some((set, rise))) => format!("On from sunset to sunrise, {}", hours(set, rise)),
            _ => "Use warmer colors to help block blue light".into(),
        }
    }
}

fn time(minute: u32) -> String {
    let long = crate::store::flag("clock_24h", true);
    match (minute / 60 % 24, minute % 60) {
        (h, m) if long => format!("{h:02}:{m:02}"),
        (h, m) => format!("{}:{m:02} {}", (h + 11) % 12 + 1, if h < 12 { "AM" } else { "PM" }),
    }
}

/// Changes a value here and in the compositor.
fn change(link: &Link, night: &RefCell<Option<Night>>, name: &str, value: Value) {
    let mut night = night.borrow_mut();
    let Some(night) = night.as_mut() else { return };
    night.values[name] = value;
    link.send(&json!({"set_night": night.values}));
}

pub fn build(view: &Rc<View>) {
    let area = column(4);
    view.add(&area);
    let night: Rc<RefCell<Option<Night>>> = Rc::default();
    let switch: Rc<RefCell<Option<Toggle>>> = Rc::default();
    let shown = area.clone();
    let opened = link::open(view, Night::read, move |link, news: Night| {
        let before = night.replace(Some(news.clone()));
        // What was changed here is already on the page. Making it anew would pull the slider from under the pointer.
        let without = |n: &Night| {
            let mut values = n.values.clone();
            ["on", "strength"].iter().for_each(|name| values[*name] = Value::Null);
            values
        };
        if before.is_some_and(|before| without(&before) == without(&news)) && shown.first_child().is_some() {
            if let Some(switch) = switch.borrow().as_ref() {
                switch.set(news.on());
            }
            return;
        }
        switch.replace(Some(fill(&shown, link, &night, &news)));
    });
    if opened.is_none() {
        area.append(&label("Night light works in a Snowy session. Sign in to Snowy to change it.", "small"));
    }
}

fn fill(area: &gtk::Box, link: &Rc<Link>, night: &Rc<RefCell<Option<Night>>>, now: &Night) -> Toggle {
    crate::widgets::clear(area);
    let setter = |name: &'static str| {
        let (link, night) = (link.clone(), night.clone());
        move |value: Value| change(&link, &night, name, value)
    };
    let set = setter("on");
    let on = Toggle::new(now.on(), move |_, on| set(on.into()));
    Row::new(Some(MOON), "Show warmer colors on your display", "Changes the colors of every display now").with(&on.area).card().append_to(area);
    let set = setter("strength");
    let (strength, _) = slider(0.0, now.values["strength"].as_f64().unwrap_or(48.0), move |value| set((value.round() as u64).into()));
    Row::new(None, "Strength", "Further right is warmer").with(&strength).card().append_to(area);

    area.append(&label("Schedule", "heading"));
    let schedule = now.values["schedule"].as_str().unwrap_or("off").to_owned();
    // Made anew at once, for the rows that belong to the choice.
    let (own, own_night, place) = (link.clone(), night.clone(), area.downgrade());
    let choice = combo(&["Off", "Sunset to sunrise", "Set hours"], SCHEDULES.iter().position(|s| *s == schedule), move |index| {
        change(&own, &own_night, "schedule", SCHEDULES[index].into());
        let (own, own_night, place) = (own.clone(), own_night.clone(), place.clone());
        gtk::glib::idle_add_local_once(move || {
            let now = own_night.borrow().clone();
            if let (Some(area), Some(now)) = (place.upgrade(), now) {
                fill(&area, &own, &own_night, &now);
            }
        });
    });
    let about = "Turns night light on and off by itself";
    let expander = Expander::new(Row::new(Some(glyphs::CLOCK), "Schedule night light", about).with(&choice), true);
    match schedule.as_str() {
        "sun" => {
            let text = match now.sun {
                Some((set, rise)) => format!("Sunset {} – Sunrise {}", time(set), time(rise)),
                None => "The sun does not set or rise there today, so it is on from 20:00 to 07:00".into(),
            };
            expander.add(&Row::new(None, &text, "For the city of the time zone, worked out on this PC without a location service").area);
        }
        "hours" => {
            for (title, name) in [("Turn on", "from"), ("Turn off", "to")] {
                expander.add(&Row::new(None, title, "").with(&clock(now.minute(name), setter(name))).area);
            }
        }
        _ => {}
    }
    area.append(&expander.area);
    on
}

/// Two fields for hours and minutes.
fn clock(minute: u32, set: impl Fn(Value) + 'static) -> gtk::Box {
    let field = |value: u32, last: u32, step: u32| {
        let field = gtk::SpinButton::with_range(0.0, last.into(), step.into());
        field.set_value(value.into());
        field.set_wrap(true);
        field.set_numeric(true);
        field.set_width_chars(2);
        field.connect_output(|field| {
            field.set_text(&format!("{:02}", field.value() as u32));
            gtk::glib::Propagation::Stop
        });
        field
    };
    let (hours, minutes) = (field(minute / 60 % 24, 23, 1), field(minute % 60, 59, 5));
    let set = Rc::new(set);
    let last = Rc::new(Cell::new(minute));
    for own in [&hours, &minutes] {
        let (hours, minutes, set, last) = (hours.downgrade(), minutes.downgrade(), set.clone(), last.clone());
        own.connect_value_changed(move |_| {
            let (Some(hours), Some(minutes)) = (hours.upgrade(), minutes.upgrade()) else { return };
            let minute = hours.value() as u32 * 60 + minutes.value() as u32;
            if last.replace(minute) != minute {
                set(minute.into());
            }
        });
    }
    let area = gtk::Box::builder().spacing(6).build();
    area.append(&hours);
    area.append(&label(":", ""));
    area.append(&minutes);
    area
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_message_of_the_compositor_is_understood() {
        let line = r#"{"night":{"night":{"on":true,"strength":48,"schedule":"sun","from":1260,"to":420},"sun":[1061,506]}}"#;
        let night = Night::read(line).unwrap();
        assert!(night.on() && night.sun == Some((1061, 506)));
        assert!(night.about().contains("sunset"));
        assert_eq!(Night::read(r#"{"night":{"night":{"on":false},"sun":null}}"#).unwrap().sun, None);
        assert!(Night::read(r#"{"windows":[]}"#).is_none());
    }
}
