//! The languages of the keyboard, from `keyboard_layouts` in ~/.config/snowy/shell.json: names such as "tr" or
//! "us+intl". Super + Space goes to the next one.

use serde::Serialize;
use smithay::input::keyboard::{KeyboardTarget, Layout, XkbConfig};
use smithay::utils::SERIAL_COUNTER;
use tracing::warn;

use crate::state::{config, config_dir, system_layout, Backend, Snowy};

/// More do not fit into a keymap.
const MOST: usize = 4;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Layouts {
    pub names: Vec<String>,
    pub active: usize,
}

fn read(all: &serde_json::Value) -> Vec<String> {
    let good = |name: &&str| !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || "_-+".contains(c));
    let mut names: Vec<String> = Vec::new();
    for name in all["keyboard_layouts"].as_array().into_iter().flatten().filter_map(|n| n.as_str()).filter(good) {
        if names.len() < MOST && !names.iter().any(|n| n == name) {
            names.push(name.to_owned());
        }
    }
    names
}

/// The layouts and their variants as xkb wants them: "tr,us" and ",intl".
fn for_xkb(names: &[String]) -> (String, String) {
    let parts: Vec<(&str, &str)> = names.iter().map(|name| name.split_once('+').unwrap_or((name, ""))).collect();
    let join = |part: fn(&(&str, &str)) -> String| parts.iter().map(part).collect::<Vec<_>>().join(",");
    (join(|p| p.0.to_owned()), join(|p| p.1.to_owned()))
}

pub fn load() -> Vec<String> {
    let names = read(&config("shell.json"));
    if !names.is_empty() {
        return names;
    }
    // The system may have several too.
    system_layout().split(',').take(MOST).map(str::to_owned).collect()
}

/// Whether Num Lock was on when it was last used, also in an earlier session.
pub fn num_lock() -> bool {
    config("locks.json")["num_lock"].as_bool().unwrap_or(false)
}

/// For the next session. The login screen has a copy that `snowy-theme --share` makes.
pub fn remember_num_lock(on: bool) {
    if on == num_lock() || std::env::var_os("SNOWY_GREETER").is_some() {
        return;
    }
    let Some(dir) = config_dir() else { return };
    let new = dir.join("locks.json.new");
    let saved = std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(&new, serde_json::json!({ "num_lock": on }).to_string()))
        .and_then(|()| std::fs::rename(&new, dir.join("locks.json")));
    if let Err(err) = saved {
        warn!("could not remember Num Lock: {err}");
    }
}

/// Calls back with these layouts in the form that xkb takes.
pub fn with_config<T>(names: &[String], action: impl FnOnce(XkbConfig) -> T) -> T {
    let (layout, variant) = for_xkb(names);
    action(XkbConfig { layout: &layout, variant: &variant, ..XkbConfig::default() })
}

impl Snowy {
    /// Reads the list again after a change in Settings.
    pub fn reload_layouts(&mut self) {
        let names = load();
        let Some(keyboard) = self.seat.get_keyboard().filter(|_| names != self.layouts.names) else { return };
        let locks = keyboard.modifier_state();
        let used = self.layouts.names.get(self.layouts.active).cloned();
        if let Err(err) = with_config(&names, |config| keyboard.set_xkb_config(self, config)) {
            return warn!("the keyboard layouts {names:?} do not work: {err}");
        }
        let place = names.iter().position(|name| Some(name) == used.as_ref()).unwrap_or(0);
        self.layouts.names = names;
        self.use_layout(place);
        self.keep_locks(locks.num_lock, locks.caps_lock);
    }

    pub fn use_layout(&mut self, index: usize) {
        if index < self.layouts.names.len() {
            if let Some(keyboard) = self.seat.get_keyboard() {
                keyboard.with_xkb_state(self, |mut context| context.set_layout(Layout(index as u32)));
            }
            self.layouts.active = index;
        }
        self.tell_layouts();
    }

    pub fn next_layout(&mut self, backwards: bool) {
        let count = self.layouts.names.len().max(1);
        self.use_layout((self.layouts.active + if backwards { count - 1 } else { 1 }) % count);
    }

    /// Switches Num Lock and Caps Lock back if something else changed them.
    pub fn keep_locks(&mut self, num: bool, caps: bool) {
        let Some(keyboard) = self.seat.get_keyboard() else { return };
        let mut mods = keyboard.modifier_state();
        if (mods.num_lock, mods.caps_lock) != (num, caps) {
            (mods.num_lock, mods.caps_lock) = (num, caps);
            keyboard.set_modifier_state(mods);
            if let Some(focus) = keyboard.current_focus() {
                let seat = self.seat.clone();
                focus.modifiers(&seat, self, keyboard.modifier_state(), SERIAL_COUNTER.next_serial());
            }
        }
        remember_num_lock(num);
        let lights = keyboard.led_state();
        if let Backend::Hardware(hardware) = &mut self.backend {
            hardware.show_locks(lights);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_sound_names_reach_xkb() {
        let names = read(&serde_json::json!({"keyboard_layouts": ["tr", "us+intl", "tr", "a,b", 3, "", "de", "fr", "it"]}));
        assert_eq!(names, ["tr", "us+intl", "de", "fr"]);
        assert_eq!(for_xkb(&names), ("tr,us,de,fr".into(), ",intl,,".into()));
        assert!(read(&serde_json::Value::Null).is_empty());
    }
}
