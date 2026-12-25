//! Output and input devices with their volume, through `pactl`, which also talks to PipeWire.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;

use crate::glyphs::{HEADPHONES, MICROPHONE};
use crate::run::{self, command};
use crate::ui::View;
use crate::widgets::{self, column, icon_button, label, slider, Expander, Row};
use snowy_ui::glyph::{MUTED, SPEAKER_HIGH};

#[derive(Clone, Copy, PartialEq)]
enum Side {
    Output,
    Input,
}

#[derive(Clone, Debug, PartialEq)]
struct Device {
    name: String,
    title: String,
    volume: u32,
    muted: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct State {
    devices: Vec<Device>,
    default: String,
}

impl State {
    fn current(&self) -> Option<&Device> {
        self.devices.iter().find(|device| device.name == self.default)
    }
}

pub fn build(view: &Rc<View>) {
    let refresh: Vec<_> = [Side::Output, Side::Input].into_iter().map(|side| section(view, side)).collect();
    let refresh = run::soon(move || refresh.iter().for_each(|refresh| refresh()));
    refresh();
    run::follow(view, &["pactl", "subscribe"], move |line| {
        if line.contains("sink") || line.contains("source") || line.contains("server") {
            refresh();
        }
    });
}

/// One heading with its cards. Returns what reads the devices again.
fn section(view: &Rc<View>, side: Side) -> impl Fn() {
    view.heading(side.title());
    let area = column(4);
    view.add(&area);
    let shown: Rc<RefCell<Option<State>>> = Rc::default();
    let scale: Rc<RefCell<Option<gtk::Scale>>> = Rc::default();
    let (weak, area) = (Rc::downgrade(view), area.downgrade());
    move || {
        let (Some(view), Some(area)) = (weak.upgrade(), area.upgrade()) else { return };
        let (weak, shown, scale) = (weak.clone(), shown.clone(), scale.clone());
        view.spawn(async move {
            let answer = side.read().await;
            let Some(view) = weak.upgrade() else { return };
            let state = match answer {
                Ok(state) => state,
                Err(err) => return view.show_error(&err),
            };
            // The slider must not be replaced under the pointer.
            let held = scale.borrow().as_ref().is_some_and(|s: &gtk::Scale| s.state_flags().contains(gtk::StateFlags::ACTIVE));
            if !held && shown.borrow().as_ref() != Some(&state) {
                widgets::clear(&area);
                scale.replace(fill(&view, &area, side, &state));
                shown.replace(Some(state));
            }
        });
    }
}

fn fill(view: &Rc<View>, area: &gtk::Box, side: Side, state: &State) -> Option<gtk::Scale> {
    if state.devices.is_empty() {
        area.append(&Row::new(Some(side.glyph()), "No device found", "").card().area);
        return None;
    }
    let title = state.current().map_or("None chosen", |device| &device.title);
    let expander = Expander::new(Row::new(Some(side.glyph()), side.choose(), title), true);
    // Never shown; a single device without a group would look like a box to tick.
    let group = gtk::CheckButton::new();
    for device in &state.devices {
        let choice = gtk::CheckButton::builder().active(device.name == state.default).css_classes(["choice"]).build();
        choice.set_child(Some(&label(&device.title, "")));
        choice.set_group(Some(&group));
        let (ui, name) = (Rc::downgrade(&view.ui), device.name.clone());
        choice.connect_toggled(move |choice| {
            if let (true, Some(ui)) = (choice.is_active(), ui.upgrade()) {
                let name = name.clone();
                ui.act(async move { command(&side.choose_command(&name)).await.map(drop) });
            }
        });
        expander.add(&choice);
    }
    area.append(&expander.area);

    let device = state.current()?;
    let (ui, name) = (Rc::downgrade(&view.ui), device.name.clone());
    let (control, scale) = slider(0.0, f64::from(device.volume.min(100)), move |value| {
        let (Some(ui), name) = (ui.upgrade(), name.clone()) else { return };
        ui.act(async move { command(&side.volume_command(&name, &format!("{value:.0}%"))).await.map(drop) });
    });
    let (ui, name, muted) = (Rc::downgrade(&view.ui), device.name.clone(), device.muted);
    let mute = icon_button(if muted { MUTED } else { side.sound() }, if muted { "Unmute" } else { "Mute" }, move |_| {
        let (Some(ui), name) = (ui.upgrade(), name.clone()) else { return };
        ui.act(async move { command(&side.mute_command(&name, !muted)).await.map(drop) });
    });
    control.prepend(&mute);
    let about = if muted { "Muted" } else { "" };
    area.append(&Row::new(Some(side.sound()), side.volume(), about).with(&control).card().area);
    Some(scale)
}

impl Side {
    fn title(self) -> &'static str {
        if self == Self::Output { "Output" } else { "Input" }
    }

    fn choose(self) -> &'static str {
        if self == Self::Output { "Choose where to play sound" } else { "Choose a device for speaking or recording" }
    }

    fn volume(self) -> &'static str {
        if self == Self::Output { "Volume" } else { "Input volume" }
    }

    fn glyph(self) -> &'static str {
        if self == Self::Output { HEADPHONES } else { MICROPHONE }
    }

    fn sound(self) -> &'static str {
        if self == Self::Output { SPEAKER_HIGH } else { MICROPHONE }
    }

    /// The name PulseAudio has for it.
    fn word(self) -> &'static str {
        if self == Self::Output { "sink" } else { "source" }
    }

    fn choose_command(self, name: &str) -> [&str; 3] {
        ["pactl", if self == Self::Output { "set-default-sink" } else { "set-default-source" }, name]
    }

    fn volume_command<'a>(self, name: &'a str, volume: &'a str) -> [&'a str; 4] {
        ["pactl", if self == Self::Output { "set-sink-volume" } else { "set-source-volume" }, name, volume]
    }

    fn mute_command(self, name: &str, muted: bool) -> [&str; 4] {
        ["pactl", if self == Self::Output { "set-sink-mute" } else { "set-source-mute" }, name, if muted { "1" } else { "0" }]
    }

    async fn read(self) -> Result<State, String> {
        let default = command(&["pactl", &format!("get-default-{}", self.word())]).await?.trim().to_owned();
        // The JSON output loses names with letters outside ASCII.
        Ok(State { devices: parse(&command(&["pactl", "list", &format!("{}s", self.word())]).await?), default })
    }
}

/// Reads the devices in `pactl list sinks` or `sources`, without the monitors that repeat an output as an input.
fn parse(text: &str) -> Vec<Device> {
    let mut devices: Vec<Device> = Vec::new();
    for line in text.lines() {
        if line.starts_with("Sink #") || line.starts_with("Source #") {
            devices.push(Device { name: String::new(), title: String::new(), volume: 0, muted: false });
        }
        // Deeper lines belong to properties and ports.
        let (Some(device), Some(line)) = (devices.last_mut(), line.strip_prefix('\t').filter(|l| !l.starts_with('\t'))) else { continue };
        match line.split_once(": ") {
            Some(("Name", name)) => device.name = name.to_owned(),
            Some(("Description", title)) => device.title = title.to_owned(),
            Some(("Mute", muted)) => device.muted = muted == "yes",
            Some(("Volume", volume)) => {
                let percent = volume.split_whitespace().find_map(|word| word.strip_suffix('%')?.parse().ok());
                device.volume = percent.unwrap_or(0);
            }
            _ => {}
        }
    }
    devices.retain(|device| !device.name.is_empty() && !device.name.ends_with(".monitor"));
    devices
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices_without_monitors() {
        let text = "Source #1\n\tState: IDLE\n\tName: alsa_output.hdmi.monitor\n\tDescription: Monitor of HDMI\n\tMute: no\n\
            Source #2\n\tName: alsa_input.pci\n\tDescription: Yerleşik Ses: Stereo\n\tMute: yes\n\
            \tVolume: front-left: 15729 /  24% / -37.19 dB,   front-right: 15729 /  24% / -37.19 dB\n\
            \t        balance 0.00\n\tBase Volume: 65536 / 100% / 0.00 dB\n\tProperties:\n\t\tName: wrong\n";
        let expected = Device { name: "alsa_input.pci".into(), title: "Yerleşik Ses: Stereo".into(), volume: 24, muted: true };
        assert_eq!(parse(text), [expected]);
        assert!(parse("").is_empty());
    }

    #[test]
    fn commands() {
        assert_eq!(Side::Output.choose_command("a").join(" "), "pactl set-default-sink a");
        assert_eq!(Side::Input.volume_command("mic", "30%").join(" "), "pactl set-source-volume mic 30%");
        assert_eq!(Side::Output.mute_command("a", true).join(" "), "pactl set-sink-mute a 1");
        assert_eq!(Side::Input.mute_command("a", false).join(" "), "pactl set-source-mute a 0");
    }
}
