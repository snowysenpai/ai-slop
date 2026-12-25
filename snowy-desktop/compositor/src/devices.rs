//! Settings of mouse, touchpad and keyboard, from ~/.config/snowy/shell.json.

use smithay::reexports::input::{Device, DeviceCapability};

use crate::state::{config, Snowy};

#[derive(Debug, PartialEq)]
struct Settings {
    /// From -1, slowest, to 1.
    mouse_speed: f64,
    mouse_acceleration: bool,
    mouse_left_handed: bool,
    mouse_natural: bool,
    touchpad_on: bool,
    /// Also while a mouse is plugged in.
    touchpad_with_mouse: bool,
    touchpad_speed: f64,
    touchpad_tap: bool,
    touchpad_natural: bool,
    touchpad_while_typing: bool,
    repeat_delay: i32,
    repeat_rate: i32,
}

impl Settings {
    fn read(all: &serde_json::Value) -> Self {
        let flag = |key: &str, usual: bool| all[key].as_bool().unwrap_or(usual);
        // Settings shows speeds as 0 to 100.
        let speed = |key: &str| (all[key].as_f64().unwrap_or(50.0).clamp(0.0, 100.0) - 50.0) / 50.0;
        let number = |key: &str, usual: i64, min: i64, max: i64| all[key].as_i64().unwrap_or(usual).clamp(min, max) as i32;
        Self {
            mouse_speed: speed("mouse_speed"),
            mouse_acceleration: flag("mouse_acceleration", true),
            mouse_left_handed: flag("mouse_left_handed", false),
            mouse_natural: flag("mouse_natural_scroll", false),
            touchpad_on: flag("touchpad", true),
            touchpad_with_mouse: flag("touchpad_with_mouse", true),
            touchpad_speed: speed("touchpad_speed"),
            touchpad_tap: flag("touchpad_tap", true),
            touchpad_natural: flag("touchpad_natural_scroll", false),
            touchpad_while_typing: flag("touchpad_while_typing", false),
            repeat_delay: number("repeat_delay", 400, 150, 2000),
            repeat_rate: number("repeat_rate", 30, 1, 100),
        }
    }
}

pub struct Devices {
    settings: Settings,
    known: Vec<Device>,
}

impl Devices {
    pub fn load() -> Self {
        Self { settings: Settings::read(&config("shell.json")), known: Vec::new() }
    }

    /// Delay in milliseconds and keys per second.
    pub fn repeat(&self) -> (i32, i32) {
        (self.settings.repeat_delay, self.settings.repeat_rate)
    }

    pub fn add(&mut self, mut device: Device) {
        if device.has_capability(DeviceCapability::Pointer) {
            self.settings.apply(&mut device);
            self.known.push(device);
        }
    }

    pub fn remove(&mut self, device: &Device) {
        self.known.retain(|d| d != device);
    }
}

impl Settings {
    /// A device refuses what it does not have, which is fine.
    fn apply(&self, device: &mut Device) {
        use smithay::reexports::input::{AccelProfile, SendEventsMode};
        if device.config_tap_finger_count() > 0 {
            let mode = match (self.touchpad_on, self.touchpad_with_mouse) {
                (false, _) => SendEventsMode::DISABLED,
                (true, true) => SendEventsMode::ENABLED,
                (true, false) => SendEventsMode::DISABLED_ON_EXTERNAL_MOUSE,
            };
            device.config_send_events_set_mode(mode).ok();
            device.config_tap_set_enabled(self.touchpad_tap).ok();
            device.config_scroll_set_natural_scroll_enabled(self.touchpad_natural).ok();
            device.config_dwt_set_enabled(!self.touchpad_while_typing).ok();
            device.config_accel_set_speed(self.touchpad_speed).ok();
        } else {
            let profile = if self.mouse_acceleration { AccelProfile::Adaptive } else { AccelProfile::Flat };
            device.config_accel_set_profile(profile).ok();
            device.config_accel_set_speed(self.mouse_speed).ok();
            device.config_left_handed_set(self.mouse_left_handed).ok();
            device.config_scroll_set_natural_scroll_enabled(self.mouse_natural).ok();
        }
    }
}

impl Snowy {
    pub fn reload_input(&mut self) {
        self.reload_layouts();
        let new = Settings::read(&config("shell.json"));
        if new == self.devices.settings {
            return;
        }
        self.devices.known.iter_mut().for_each(|device| new.apply(device));
        if let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.change_repeat_info(new.repeat_rate, new.repeat_delay);
        }
        self.devices.settings = new;
    }
}

#[cfg(test)]
mod tests {
    use super::Settings;

    #[test]
    fn odd_values_stay_in_range() {
        let usual = Settings::read(&serde_json::Value::Null);
        assert!(usual.touchpad_on && usual.touchpad_tap && usual.mouse_speed == 0.0);
        assert_eq!((usual.repeat_delay, usual.repeat_rate), (400, 30));
        let odd = Settings::read(&serde_json::json!({"mouse_speed": 900, "repeat_rate": -4, "touchpad": "x"}));
        assert_eq!((odd.mouse_speed, odd.repeat_rate, odd.touchpad_on), (1.0, 1, true));
    }
}
