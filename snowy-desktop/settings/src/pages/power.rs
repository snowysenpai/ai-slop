//! Battery from UPower, power mode from power-profiles-daemon or tuned.

use std::rc::Rc;

use gtk::prelude::*;
use gtk::{glib, Align};

use crate::dbus::{self, get, Properties};
use crate::glyphs::{BATTERY, GAUGE};
use crate::ui::View;
use crate::widgets::{column, combo, details, label, Expander, Row};
use snowy_ui::glyph::Battery;

const UPOWER: &str = "org.freedesktop.UPower";
const DEVICE: &str = "org.freedesktop.UPower.Device";
const PROFILES: (&str, &str, &str) = ("net.hadess.PowerProfiles", "/net/hadess/PowerProfiles", "net.hadess.PowerProfiles");

pub fn build(view: &Rc<View>) {
    let hero = gtk::Box::builder().spacing(16).css_classes(["hero"]).visible(false).build();
    let icon = Battery::new();
    let (level, state) = (label("", "big"), label("", ""));
    let texts = gtk::Box::builder().orientation(gtk::Orientation::Vertical).valign(Align::Center).build();
    texts.append(&level);
    texts.append(&state);
    hero.append(&icon.area);
    hero.append(&texts);
    view.add(&hero);
    let modes = column(4);
    view.add(&modes);
    let batteries = column(4);
    view.add(&batteries);

    let show = {
        let (view, hero) = (Rc::downgrade(view), hero.downgrade());
        move || {
            let (Some(view), Some(hero)) = (view.upgrade(), hero.upgrade()) else { return };
            let (weak, icon, level, state) = (Rc::downgrade(&view), icon.clone(), level.clone(), state.clone());
            view.spawn(async move {
                let answer = dbus::properties(UPOWER, "/org/freedesktop/UPower/devices/DisplayDevice", DEVICE).await;
                let Some(view) = weak.upgrade() else { return };
                match answer {
                    Ok(all) if get(&all, "IsPresent") == Some(true) => {
                        let percent = get(&all, "Percentage").unwrap_or(0.0);
                        icon.set(percent, matches!(get(&all, "State"), Some(1u32 | 4)));
                        level.set_label(&format!("{percent:.0}%"));
                        state.set_label(&describe(&all));
                        hero.set_visible(true);
                    }
                    Ok(_) => {}
                    Err(err) => view.show_error(&err),
                }
            });
        }
    };
    show();
    dbus::watch(view, UPOWER, Some("/org/freedesktop/UPower/devices/DisplayDevice"), show);

    let weak = Rc::downgrade(view);
    view.spawn(async move {
        // Read once: on this laptop asking for the mode again and again disturbs the firmware.
        let (service, path, interface) = PROFILES;
        // Without the service there is nothing to choose, so nothing is shown.
        if let (Ok(all), Some(view)) = (dbus::properties(service, path, interface).await, weak.upgrade()) {
            show_modes(&view, &modes, &all);
        }
        for (index, battery) in find_batteries().await.iter().enumerate() {
            let values = facts(battery);
            let title = if index == 0 { "Battery details".into() } else { format!("Battery {} details", index + 1) };
            let expander = Expander::new(Row::new(Some(BATTERY), &title, "Capacity and condition"), true);
            expander.add(&details(&values));
            batteries.append(&expander.area);
        }
    });
}

fn show_modes(view: &Rc<View>, area: &gtk::Box, all: &Properties) {
    let modes = parse_modes(all);
    if modes.is_empty() {
        return;
    }
    let active: String = get(all, "ActiveProfile").unwrap_or_default();
    let names: Vec<&str> = modes.iter().map(|mode| mode_name(mode)).collect();
    let chosen = modes.iter().position(|mode| *mode == active);
    let ui = Rc::downgrade(&view.ui);
    let ids = modes.clone();
    let control = combo(&names, chosen, move |index| {
        let (Some(ui), Some(mode)) = (ui.upgrade(), ids.get(index).cloned()) else { return };
        let again = ui.clone();
        ui.act(async move {
            let (service, path, interface) = PROFILES;
            let done = dbus::set_property(service, path, interface, "ActiveProfile", mode).await;
            if done.is_err() {
                again.reload("power");
            }
            done
        });
    });
    area.append(&Row::new(Some(GAUGE), "Power mode", "Optimize your device based on power use and performance").with(&control).card().area);
}

fn parse_modes(all: &Properties) -> Vec<String> {
    let list: Vec<Properties> = get(all, "Profiles").unwrap_or_default();
    list.iter().filter_map(|mode| get(mode, "Profile")).collect()
}

fn mode_name(mode: &str) -> &str {
    match mode {
        "power-saver" => "Best power efficiency",
        "balanced" => "Balanced",
        "performance" => "Best performance",
        other => other,
    }
}

/// "Charging, 1 h 5 min until full"
fn describe(all: &Properties) -> String {
    let time = |name| get::<i64>(all, name).filter(|seconds| *seconds > 0).map(duration);
    match get::<u32>(all, "State").unwrap_or(0) {
        1 => time("TimeToFull").map_or("Charging".into(), |t| format!("Charging, {t} until full")),
        2 => time("TimeToEmpty").map_or("On battery".into(), |t| format!("On battery, {t} remaining")),
        3 => "Empty".into(),
        4 => "Fully charged".into(),
        // Plugged in, but held below full to spare the battery.
        5 | 6 => "Plugged in, not charging".into(),
        _ => "Unknown state".into(),
    }
}

fn duration(seconds: i64) -> String {
    let minutes = seconds / 60;
    if minutes < 60 { format!("{minutes} min") } else { format!("{} h {} min", minutes / 60, minutes % 60) }
}

/// Batteries of the computer itself, not those of a mouse.
async fn find_batteries() -> Vec<Properties> {
    let list = dbus::call(UPOWER, "/org/freedesktop/UPower", UPOWER, "EnumerateDevices", None).await;
    let paths: Vec<glib::variant::ObjectPath> = list.ok().and_then(|list| list.child_value(0).get()).unwrap_or_default();
    let mut found = Vec::new();
    for path in paths {
        if let Ok(all) = dbus::properties(UPOWER, path.as_str(), DEVICE).await {
            if get(&all, "Type") == Some(2u32) && get(&all, "PowerSupply") == Some(true) {
                found.push(all);
            }
        }
    }
    found
}

fn facts(battery: &Properties) -> Vec<(&'static str, String)> {
    let energy = |name| get::<f64>(battery, name).filter(|value| *value > 0.0).map(|value| format!("{value:.1} Wh")).unwrap_or_default();
    let name = [get::<String>(battery, "Vendor"), get(battery, "Model")].into_iter().flatten().collect::<Vec<_>>().join(" ");
    vec![
        ("Name", name.trim().to_owned()),
        ("Current charge", energy("Energy")),
        ("Full charge capacity", energy("EnergyFull")),
        ("Design capacity", energy("EnergyFullDesign")),
        ("Condition", get::<f64>(battery, "Capacity").filter(|c| *c > 0.0).map(|c| format!("{c:.0}% of the design capacity")).unwrap_or_default()),
        ("Charge cycles", get::<i32>(battery, "ChargeCycles").filter(|c| *c > 0).map(|c| c.to_string()).unwrap_or_default()),
        ("Power", get::<f64>(battery, "EnergyRate").filter(|c| *c > 0.0).map(|c| format!("{c:.1} W")).unwrap_or_default()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(values: &[(&str, glib::Variant)]) -> Properties {
        values.iter().map(|(name, value)| (name.to_string(), value.clone())).collect()
    }

    #[test]
    fn battery_in_words() {
        assert_eq!(describe(&all(&[("State", 2u32.to_variant()), ("TimeToEmpty", 7500i64.to_variant())])), "On battery, 2 h 5 min remaining");
        assert_eq!(describe(&all(&[("State", 1u32.to_variant()), ("TimeToFull", 0i64.to_variant())])), "Charging");
        assert_eq!(describe(&all(&[("State", 1u32.to_variant()), ("TimeToFull", 600i64.to_variant())])), "Charging, 10 min until full");
        assert_eq!(describe(&all(&[("State", 4u32.to_variant())])), "Fully charged");
    }

    #[test]
    fn modes_of_the_service() {
        let list: Vec<Properties> = ["power-saver", "balanced"].iter().map(|id| all(&[("Profile", id.to_variant())])).collect();
        assert_eq!(parse_modes(&all(&[("Profiles", list.to_variant())])), ["power-saver", "balanced"]);
        assert!(parse_modes(&Properties::new()).is_empty());
    }
}
