//! Sound, network and battery, followed through the services that announce changes instead of asking over and over.

use std::cell::{Cell, RefCell};
use std::ffi::OsStr;
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gio, glib};

use snowy_ui::{glyph, output};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Network {
    #[default]
    Offline,
    Wifi,
    Wired,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// 0 to 1; `None` without a sound device.
    pub volume: Option<f64>,
    pub muted: bool,
    pub network: Network,
    /// Name of the connected network.
    pub connection: String,
    pub wifi_on: bool,
    /// Percent and whether it is charging; `None` without a battery.
    pub battery: Option<(f64, bool)>,
}

impl State {
    pub fn speaker(&self) -> &'static str {
        match self.volume {
            None => glyph::MUTED,
            Some(_) if self.muted => glyph::MUTED,
            Some(v) if v < 0.01 => glyph::SPEAKER,
            Some(v) if v < 0.5 => glyph::SPEAKER_LOW,
            Some(_) => glyph::SPEAKER_HIGH,
        }
    }

    pub fn network_glyph(&self) -> &'static str {
        match self.network {
            Network::Offline => glyph::OFFLINE,
            Network::Wifi => glyph::WIFI,
            Network::Wired => glyph::ETHERNET,
        }
    }
}

type Listener = Box<dyn Fn(&State)>;

pub struct Status {
    state: RefCell<State>,
    listeners: RefCell<Vec<Listener>>,
    /// Refreshes that are already on their way, for sound and network.
    pending: [Cell<bool>; 2],
    battery: RefCell<Option<gio::DBusProxy>>,
}

impl Status {
    pub fn watch() -> Rc<Self> {
        let status = Rc::new(Self {
            state: RefCell::default(),
            listeners: RefCell::default(),
            pending: Default::default(),
            battery: RefCell::default(),
        });
        status.refresh_sound();
        status.refresh_network();
        follow(&["pactl", "subscribe"], &status, |status, line| {
            if line.contains("sink") || line.contains("server") {
                status.refresh_sound();
            }
        });
        follow(&["nmcli", "monitor"], &status, |status, _| status.refresh_network());
        glib::spawn_future_local(watch_battery(status.clone()));
        status
    }

    /// Calls back now and after every change.
    pub fn listen(&self, listener: impl Fn(&State) + 'static) {
        listener(&self.state.borrow());
        self.listeners.borrow_mut().push(Box::new(listener));
    }

    fn change(&self, change: impl FnOnce(&mut State)) {
        let mut new = self.state.borrow().clone();
        change(&mut new);
        if *self.state.borrow() != new {
            self.state.replace(new.clone());
            self.listeners.borrow().iter().for_each(|listener| listener(&new));
        }
    }

    /// Changes come in bursts; one question shortly after the first is enough.
    fn soon(self: &Rc<Self>, which: usize, ask: impl AsyncFnOnce(&Self) + 'static) {
        if self.pending[which].replace(true) {
            return;
        }
        let status = self.clone();
        glib::spawn_future_local(async move {
            glib::timeout_future(Duration::from_millis(60)).await;
            status.pending[which].set(false);
            ask(&status).await;
        });
    }

    pub fn refresh_sound(self: &Rc<Self>) {
        self.soon(0, async |status| {
            let text = output(&["wpctl", "get-volume", "@DEFAULT_AUDIO_SINK@"]).await.unwrap_or_default();
            let (volume, muted) = parse_volume(&text);
            status.change(|s| (s.volume, s.muted) = (volume, muted));
        });
    }

    pub fn refresh_network(self: &Rc<Self>) {
        self.soon(1, async |status| {
            let active = output(&["nmcli", "-t", "-f", "TYPE,NAME", "connection", "show", "--active"]).await.unwrap_or_default();
            let radio = output(&["nmcli", "radio", "wifi"]).await.unwrap_or_default();
            let (network, connection) = parse_connections(&active);
            status.change(|s| {
                (s.network, s.connection) = (network, connection);
                // The answer is translated in some versions, "enabled" is not in the terse mode used by scripts.
                s.wifi_on = radio.trim() == "enabled";
            });
        });
    }
}

/// UPower reads the battery at its own slow pace; asking the hardware here would add to that.
async fn watch_battery(status: Rc<Status>) {
    let proxy = gio::DBusProxy::for_bus_future(
        gio::BusType::System,
        gio::DBusProxyFlags::NONE,
        None,
        "org.freedesktop.UPower",
        "/org/freedesktop/UPower/devices/DisplayDevice",
        "org.freedesktop.UPower.Device",
    )
    .await;
    let proxy = match proxy {
        Ok(proxy) => proxy,
        Err(err) => return eprintln!("could not read the battery: {err}"),
    };
    let read = |proxy: &gio::DBusProxy| {
        let present = proxy.cached_property("IsPresent")?.get::<bool>()?;
        let percent = proxy.cached_property("Percentage")?.get::<f64>()?;
        // 1 is charging, 4 fully charged.
        let charging = matches!(proxy.cached_property("State")?.get::<u32>()?, 1 | 4);
        present.then_some((percent, charging))
    };
    status.change(|s| s.battery = read(&proxy));
    let weak = Rc::downgrade(&status);
    proxy.connect_local("g-properties-changed", false, move |values| {
        let proxy = values[0].get::<gio::DBusProxy>().ok()?;
        weak.upgrade()?.change(|s| s.battery = read(&proxy));
        None
    });
    status.battery.replace(Some(proxy));
}

/// Reads "Volume: 0.45 [MUTED]".
fn parse_volume(text: &str) -> (Option<f64>, bool) {
    (text.split_whitespace().nth(1).and_then(|v| v.parse().ok()), text.contains("[MUTED]"))
}

/// Reads lines such as "802-11-wireless:Home".
fn parse_connections(text: &str) -> (Network, String) {
    let find = |kind: &str| {
        text.lines().find_map(|l| l.strip_prefix(kind)?.strip_prefix(':')).map(|name| name.replace("\\:", ":"))
    };
    if let Some(name) = find("802-3-ethernet") {
        (Network::Wired, name)
    } else if let Some(name) = find("802-11-wireless") {
        (Network::Wifi, name)
    } else {
        (Network::Offline, String::new())
    }
}

/// Calls back for every line a program prints for as long as it runs.
fn follow(command: &[&str], status: &Rc<Status>, action: impl Fn(&Rc<Status>, &str) + 'static) {
    let args: Vec<&OsStr> = command.iter().map(OsStr::new).collect();
    let launcher = gio::SubprocessLauncher::new(gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE);
    launcher.setenv("LC_ALL", "C.UTF-8", true);
    let process = match launcher.spawn(&args) {
        Ok(process) => process,
        Err(err) => return eprintln!("could not follow {command:?}: {err}"),
    };
    let Some(stdout) = process.stdout_pipe() else { return };
    let (lines, status) = (gio::DataInputStream::new(&stdout), status.clone());
    glib::spawn_future_local(async move {
        while let Ok(Some(line)) = lines.read_line_utf8_future(glib::Priority::DEFAULT).await {
            action(&status, &line);
        }
        drop(process);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_and_mute() {
        assert_eq!(parse_volume("Volume: 0.45\n"), (Some(0.45), false));
        assert_eq!(parse_volume("Volume: 1.00 [MUTED]\n"), (Some(1.0), true));
        assert_eq!(parse_volume(""), (None, false));
    }

    #[test]
    fn cable_wins_over_wifi() {
        assert_eq!(parse_connections("802-11-wireless:Ev\\: 5G\nloopback:lo\n"), (Network::Wifi, "Ev: 5G".into()));
        assert_eq!(parse_connections("802-11-wireless:Ev\n802-3-ethernet:Kablo\n").0, Network::Wired);
        assert_eq!(parse_connections("tun:CloudflareWARP\n"), (Network::Offline, String::new()));
    }
}
