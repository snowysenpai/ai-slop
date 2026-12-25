//! Quick settings: Wi-Fi, Bluetooth, brightness and volume.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gtk::glib;
use gtk::prelude::*;

use crate::flyout::Flyout;
use snowy_ui::glyph::{Battery, Glyph, BLUETOOTH, GEAR, MOON, SPEAKER_HIGH, SUN, WIFI};
use snowy_ui::{output, run};

use crate::status::Status;
use crate::Shell;

type Hear = Box<dyn Fn(serde_json::Value)>;

thread_local! {
    static NIGHT: RefCell<Option<Hear>> = const { RefCell::new(None) };
}

/// The compositor changed the night light.
pub fn show_night(values: serde_json::Value) {
    NIGHT.with_borrow(|hear| hear.iter().for_each(|hear| hear(values.clone())));
}

pub fn build(app: &gtk::Application, shell: &Rc<Shell>, status: &Rc<Status>) -> Flyout {
    let panel = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["panel"])
        .width_request(360)
        .halign(gtk::Align::End)
        .valign(gtk::Align::End)
        .build();

    let tiles = gtk::Box::builder().spacing(12).homogeneous(true).css_classes(["tiles"]).build();
    let (wifi, wifi_label) = tile(&tiles, WIFI, "Wi-Fi");
    let (bluetooth, _) = tile(&tiles, BLUETOOTH, "Bluetooth");
    let refresh = status.clone();
    wifi.connect_clicked(move |button| {
        let on = !button.has_css_class("on");
        let status = refresh.clone();
        glib::spawn_future_local(async move {
            output(&["nmcli", "radio", "wifi", if on { "on" } else { "off" }]).await;
            status.refresh_network();
        });
    });
    bluetooth.connect_clicked(|button| {
        let (on, button) = (!button.has_css_class("on"), button.clone());
        glib::spawn_future_local(async move {
            output(&["bluetoothctl", "power", if on { "on" } else { "off" }]).await;
            refresh_bluetooth(&button).await;
        });
    });
    let (night, _) = tile(&tiles, MOON, "Night light");
    // An older compositor does not tell of it.
    let cell = night.parent();
    cell.iter().for_each(|cell| cell.set_visible(false));
    let values: Rc<RefCell<serde_json::Value>> = Rc::default();
    let own = values.clone();
    night.connect_clicked(move |button| {
        let mut values = own.borrow_mut();
        values["on"] = (!button.has_css_class("on")).into();
        crate::link::send(&crate::link::Request::SetNight(values.clone()));
    });
    NIGHT.set(Some(Box::new(move |new| {
        cell.iter().for_each(|cell| cell.set_visible(true));
        set_on(&night, new["on"] == true);
        values.replace(new);
    })));
    panel.append(&tiles);

    let sliders = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["sliders"]).build();
    let light = Backlight::find().map(Rc::new);
    let brightness = light.as_ref().map(|light| {
        let light = light.clone();
        // Zero would switch the screen off.
        slider(&sliders, &Glyph::new(SUN, 18), 2.0, move |value| light.set(value)).1
    });
    let speaker = Glyph::new(SPEAKER_HIGH, 18);
    let (mute, volume) = slider(&sliders, &speaker, 0.0, |value| {
        run(&["wpctl", "set-volume", "@DEFAULT_AUDIO_SINK@", &format!("{value:.0}%")]);
    });
    mute.connect_clicked(|_| run(&["wpctl", "set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"]));
    panel.append(&sliders);

    let battery = Battery::new();
    let percent = gtk::Label::new(None);
    let left = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    left.append(&battery.area);
    left.append(&percent);
    let settings = gtk::Button::builder().child(&Glyph::new(GEAR, 16).area).css_classes(["power"]).tooltip_text("Settings").build();
    let weak = Rc::downgrade(shell);
    settings.connect_clicked(move |_| {
        if let Some(shell) = weak.upgrade() {
            shell.close_flyouts();
        }
        run(&["snowy-settings"]);
    });
    let footer = gtk::CenterBox::builder().css_classes(["quick-footer"]).build();
    footer.set_start_widget(Some(&left));
    footer.set_end_widget(Some(&settings));
    panel.append(&footer);

    status.listen(move |state| {
        set_on(&wifi, state.wifi_on);
        let connected = state.network == crate::status::Network::Wifi;
        wifi_label.set_label(if connected { &state.connection } else { "Wi-Fi" });
        speaker.set(state.speaker());
        mute.set_sensitive(state.volume.is_some());
        volume.set_sensitive(state.volume.is_some());
        // An answer to an older position must not pull the slider from under the pointer.
        if !volume.state_flags().contains(gtk::StateFlags::ACTIVE) {
            volume.set_value(state.volume.unwrap_or_default() * 100.0);
        }
        left.set_visible(state.battery.is_some());
        if let Some((level, charging)) = state.battery {
            battery.set(level, charging);
            percent.set_label(&format!("{level:.0}%"));
        }
    });

    let flyout = Flyout::new(app, "quick-settings", &panel, None);
    let status = status.clone();
    flyout.on_open(move || {
        status.refresh_sound();
        status.refresh_network();
        if let (Some(scale), Some(light)) = (&brightness, &light) {
            scale.set_value(light.get());
        }
        let button = bluetooth.clone();
        glib::spawn_future_local(async move { refresh_bluetooth(&button).await });
    });
    flyout
}

fn tile(tiles: &gtk::Box, glyph: &'static str, name: &str) -> (gtk::Button, gtk::Label) {
    let button = gtk::Button::builder().child(&Glyph::new(glyph, 18).area).css_classes(["quick-tile"]).build();
    let label = gtk::Label::builder().label(name).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(14).build();
    let cell = gtk::Box::new(gtk::Orientation::Vertical, 8);
    cell.append(&button);
    cell.append(&label);
    tiles.append(&cell);
    (button, label)
}

fn set_on(button: &gtk::Button, on: bool) {
    if on {
        button.add_css_class("on");
    } else {
        button.remove_css_class("on");
    }
}

async fn refresh_bluetooth(button: &gtk::Button) {
    let state = output(&["bluetoothctl", "show"]).await.unwrap_or_default();
    set_on(button, state.contains("Powered: yes"));
}

/// A slider from `min` to 100 that reports where the user puts it, at most every 40 ms while it is dragged.
fn slider(parent: &gtk::Box, glyph: &Glyph, min: f64, action: impl Fn(f64) + 'static) -> (gtk::Button, gtk::Scale) {
    let button = gtk::Button::builder().child(&glyph.area).css_classes(["power"]).build();
    let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, min, 100.0, 1.0);
    scale.set_hexpand(true);
    let (action, waiting) = (Rc::new(action), Rc::new(Cell::new(false)));
    // Only the user's own changes, not `set_value`.
    scale.connect_change_value(move |scale, _, _| {
        if !waiting.replace(true) {
            let (scale, action, waiting) = (scale.clone(), action.clone(), waiting.clone());
            glib::timeout_add_local_once(Duration::from_millis(40), move || {
                waiting.set(false);
                action(scale.value());
            });
        }
        glib::Propagation::Proceed
    });
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.append(&button);
    row.append(&scale);
    parent.append(&row);
    (button, scale)
}

pub fn change_brightness(step: i32) {
    if let Some(light) = Backlight::find() {
        light.set((light.get() + f64::from(step)).clamp(2.0, 100.0));
    }
}

struct Backlight {
    path: PathBuf,
    max: f64,
}

impl Backlight {
    fn find() -> Option<Self> {
        let path = std::fs::read_dir("/sys/class/backlight").ok()?.flatten().next()?.path();
        let max = std::fs::read_to_string(path.join("max_brightness")).ok()?.trim().parse().ok()?;
        Some(Self { path, max })
    }

    fn get(&self) -> f64 {
        let value = std::fs::read_to_string(self.path.join("brightness")).ok().and_then(|v| v.trim().parse::<f64>().ok());
        value.map_or(100.0, |v| v / self.max * 100.0)
    }

    /// The file belongs to root; logind changes it for the user of the running session.
    fn set(&self, percent: f64) {
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        let value = ((percent / 100.0 * self.max).round().max(1.0) as u32).to_string();
        run(&[
            "busctl", "--quiet", "call", "org.freedesktop.login1", "/org/freedesktop/login1/session/auto",
            "org.freedesktop.login1.Session", "SetBrightness", "ssu", "backlight", &name, &value,
        ]);
    }
}
