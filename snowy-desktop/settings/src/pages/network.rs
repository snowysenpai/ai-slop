//! Network state, Wi-Fi, cable and VPN through NetworkManager.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk::glib;
use gtk::glib::variant::ObjectPath;
use gtk::prelude::*;

use super::{card, children};
use crate::dbus::{self, get};
use crate::glyphs::SHIELD;
use crate::run::{self, command};
use crate::ui::{Ui, View};
use crate::widgets::{self, button, column, details, label, Expander, Row, Toggle};
use snowy_ui::glyph::{Glyph, ETHERNET, LOCK, OFFLINE, REFRESH, WIFI};

const SERVICE: &str = "org.freedesktop.NetworkManager";
const ROOT: &str = "/org/freedesktop/NetworkManager";

type Record = HashMap<String, String>;

/// Reads `nmcli -t -m multiline`: one "KEY:VALUE" on each line, a repeated first key begins the next record.
fn records(text: &str) -> Vec<Record> {
    let mut all: Vec<Record> = Vec::new();
    let mut first = "";
    for (key, value) in text.lines().filter_map(|line| line.split_once(':')) {
        if first.is_empty() || key == first {
            first = key;
            all.push(Record::new());
        }
        if let Some(record) = all.last_mut() {
            record.insert(key.to_owned(), value.to_owned());
        }
    }
    all
}

fn field<'a>(record: &'a Record, key: &str) -> &'a str {
    record.get(key).map_or("", String::as_str)
}

async fn ask(fields: &str, rest: &[&str]) -> Result<Vec<Record>, String> {
    let mut all = vec!["nmcli", "-t", "-m", "multiline", "-f", fields];
    all.extend(rest);
    command(&all).await.map(|text| records(&text))
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Kind {
    #[default]
    None,
    Wifi,
    Cable,
}

/// The connection in use, for the top of a page.
#[derive(Debug, Default, PartialEq)]
pub struct Status {
    pub name: String,
    pub state: &'static str,
    kind: Kind,
}

impl Status {
    pub fn glyph(&self) -> &'static str {
        match self.kind {
            Kind::None => OFFLINE,
            Kind::Wifi => WIFI,
            Kind::Cable => ETHERNET,
        }
    }
}

pub async fn status() -> Status {
    let active = ask("TYPE,NAME", &["connection", "show", "--active"]).await.unwrap_or_default();
    // What NetworkManager last found out, not a new check.
    let connectivity = command(&["nmcli", "networking", "connectivity"]).await.unwrap_or_default();
    summarize(&active, connectivity.trim())
}

fn summarize(active: &[Record], connectivity: &str) -> Status {
    let find = |kind: &str| active.iter().find(|c| field(c, "TYPE") == kind).map(|c| field(c, "NAME").to_owned());
    let (name, kind) = if let Some(name) = find("802-3-ethernet") {
        (name, Kind::Cable)
    } else if let Some(name) = find("802-11-wireless") {
        (name, Kind::Wifi)
    } else {
        return Status { name: "Not connected".into(), state: "You are not connected to a network", kind: Kind::None };
    };
    let state = match connectivity {
        "limited" | "none" => "No internet",
        "portal" => "Sign-in required",
        _ => "Connected",
    };
    Status { name, state, kind }
}

/// Reads again shortly after NetworkManager reports anything.
fn follow(view: &View, refresh: impl Fn() + 'static) {
    let refresh = run::soon(refresh);
    run::follow(view, &["nmcli", "monitor"], move |_| refresh());
}

pub fn build(view: &Rc<View>) {
    let glyph = Glyph::with_width(OFFLINE, 88, 0.7);
    glyph.area.add_css_class("accent-icon");
    let (name, state) = (label("", "big"), label("", ""));
    let texts = column(4);
    texts.set_valign(gtk::Align::Center);
    texts.append(&name);
    texts.append(&state);
    let hero = gtk::Box::builder().spacing(24).css_classes(["hero"]).build();
    hero.append(&glyph.area);
    hero.append(&texts);
    view.add(&hero);
    let weak = Rc::downgrade(view);
    let refresh = move || {
        let (Some(view), glyph, name, state) = (weak.upgrade(), glyph.clone(), name.clone(), state.clone()) else { return };
        view.spawn(async move {
            let status = status().await;
            glyph.set(status.glyph());
            name.set_label(&status.name);
            state.set_label(status.state);
        });
    };
    refresh();
    follow(view, refresh);
    children(view);
}

/// Everything worth knowing about one device, from `nmcli device show`.
async fn device_details(device: &str) -> Result<Vec<(&'static str, String)>, String> {
    let all = ask("GENERAL,CAPABILITIES,IP4,IP6", &["device", "show", device]).await?;
    Ok(all.first().map(describe).unwrap_or_default())
}

fn describe(all: &Record) -> Vec<(&'static str, String)> {
    let list = |start: &str| {
        let mut found: Vec<_> = all.iter().filter(|(key, value)| key.starts_with(start) && !value.is_empty()).collect();
        found.sort();
        found.into_iter().map(|(_, value)| value.as_str()).collect::<Vec<_>>().join("\n")
    };
    let one = |key: &str| Some(field(all, key)).filter(|value| *value != "--" && *value != "unknown").unwrap_or("").to_owned();
    vec![
        ("Link speed", one("CAPABILITIES.SPEED")),
        ("IPv4 address", list("IP4.ADDRESS")),
        ("IPv4 default gateway", one("IP4.GATEWAY")),
        ("IPv4 DNS servers", list("IP4.DNS")),
        ("IPv6 address", list("IP6.ADDRESS")),
        ("IPv6 default gateway", one("IP6.GATEWAY")),
        ("IPv6 DNS servers", list("IP6.DNS")),
        ("Primary DNS suffix", list("IP4.DOMAIN")),
        ("Manufacturer", one("GENERAL.VENDOR")),
        ("Description", one("GENERAL.PRODUCT")),
        ("Driver", one("GENERAL.DRIVER")),
        ("Physical address (MAC)", one("GENERAL.HWADDR")),
        ("Interface", one("GENERAL.DEVICE")),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Security {
    Open,
    /// `true` if only WPA3 is offered, which allows shorter passwords.
    Password(bool),
    /// Needs a name and more, which this page does not offer.
    Other,
}

impl Security {
    /// From words such as "WPA1 WPA2", "WPA2 WPA3" or "WPA2 802.1X".
    fn of(text: &str) -> Self {
        let has = |word| text.split_whitespace().any(|w| w == word);
        if has("802.1X") || has("WEP") {
            Self::Other
        } else if has("WPA1") || has("WPA2") {
            Self::Password(false)
        } else if has("WPA3") {
            Self::Password(true)
        } else {
            Self::Open
        }
    }
}

fn valid_password(password: &str, short_allowed: bool) -> bool {
    let length = password.len();
    (8..=63).contains(&length) || (length == 64 && password.chars().all(|c| c.is_ascii_hexdigit())) || (short_allowed && (1..8).contains(&length))
}

#[derive(Clone, Debug, PartialEq)]
struct Spot {
    name: String,
    signal: u32,
    security: Security,
    connected: bool,
    device: String,
    /// The access point in NetworkManager.
    path: String,
}

/// Networks by strength, the connected one first, each name once.
fn spots(all: &[Record]) -> Vec<Spot> {
    let mut spots: Vec<Spot> = Vec::new();
    for one in all.iter().filter(|one| !field(one, "SSID").is_empty()) {
        let spot = Spot {
            name: field(one, "SSID").to_owned(),
            signal: field(one, "SIGNAL").parse().unwrap_or(0),
            security: Security::of(field(one, "SECURITY")),
            connected: field(one, "IN-USE") == "*",
            device: field(one, "DEVICE").to_owned(),
            path: field(one, "DBUS-PATH").to_owned(),
        };
        match spots.iter_mut().find(|other| other.name == spot.name) {
            Some(other) if (spot.connected, spot.signal) > (other.connected, other.signal) => *other = spot,
            Some(_) => {}
            None => spots.push(spot),
        }
    }
    spots.sort_by_key(|spot| (!spot.connected, std::cmp::Reverse(spot.signal)));
    spots
}

#[derive(Clone, Debug, PartialEq)]
struct Known {
    uuid: String,
    ssid: String,
    automatic: bool,
}

/// Saved Wi-Fi networks. Their passwords are neither asked for nor given.
async fn known_networks() -> Result<Vec<Known>, String> {
    let all = ask("UUID,TYPE", &["connection", "show"]).await?;
    let ids: Vec<&str> = all.iter().filter(|c| field(c, "TYPE") == "802-11-wireless").map(|c| field(c, "UUID")).collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut rest = vec!["connection", "show"];
    ids.iter().for_each(|id| rest.extend(["uuid", id]));
    let all = ask("connection.uuid,802-11-wireless.ssid,connection.autoconnect", &rest).await?;
    Ok(all.iter().map(parse_known).collect())
}

fn parse_known(one: &Record) -> Known {
    Known {
        uuid: field(one, "connection.uuid").to_owned(),
        ssid: field(one, "802-11-wireless.ssid").to_owned(),
        automatic: field(one, "connection.autoconnect") == "yes",
    }
}

struct Wifi {
    view: Weak<View>,
    toggle: Toggle,
    current: gtk::Box,
    list: gtk::Box,
    scan: gtk::Button,
    known: RefCell<Vec<Known>>,
    spots: RefCell<Vec<Spot>>,
    /// The network a connection is being made to.
    busy: RefCell<Option<String>>,
}

pub fn wifi(view: &Rc<View>) {
    let page = Rc::new_cyclic(|page: &Weak<Wifi>| {
        let toggle = Toggle::new(false, glib::clone!(#[strong] page, move |_, on| {
            if let Some(page) = page.upgrade() {
                page.switch(on);
            }
        }));
        let scan = widgets::icon_button(REFRESH, "Search again", glib::clone!(#[strong] page, move |_| {
            if let Some(page) = page.upgrade() {
                page.read("yes");
            }
        }));
        toggle.area.set_sensitive(false);
        Wifi {
            view: Rc::downgrade(view),
            toggle,
            current: column(4),
            list: column(0),
            scan,
            known: RefCell::default(),
            spots: RefCell::default(),
            busy: RefCell::default(),
        }
    });
    Row::new(Some(WIFI), "Wi-Fi", "").with(&page.toggle.area).card().add_to(view);
    view.add(&page.current);
    let available = Expander::new(Row::new(Some(WIFI), "Show available networks", "").with(&page.scan), true);
    available.add(&page.list);
    available.add_to(view);
    view.add(&card(view, "known"));
    // First what is known already, then a search if the last one is old.
    page.read("no");
    page.read("auto");
    let weak = Rc::downgrade(&page);
    follow(view, move || {
        if let Some(page) = weak.upgrade() {
            page.read("no");
        }
    });
    // Keeps the page's state alive until the page is left.
    view.on_close(move || drop(page));
}

impl Wifi {
    fn read(self: &Rc<Self>, rescan: &'static str) {
        let (page, Some(view)) = (self.clone(), self.view.upgrade()) else { return };
        if rescan != "no" {
            self.scan.set_sensitive(false);
        }
        view.spawn(async move {
            let fields = "IN-USE,SSID,SIGNAL,SECURITY,DEVICE,DBUS-PATH";
            let answer = async {
                let on = command(&["nmcli", "radio", "wifi"]).await?.trim() == "enabled";
                let known = known_networks().await?;
                let found = if on { ask(fields, &["device", "wifi", "list", "--rescan", rescan]).await? } else { Vec::new() };
                Ok((on, known, spots(&found)))
            };
            let answer: Result<_, String> = answer.await;
            if rescan != "no" {
                page.scan.set_sensitive(true);
            }
            let Some(view) = page.view.upgrade() else { return };
            match answer {
                Ok((on, known, found)) => {
                    page.toggle.area.set_sensitive(true);
                    page.toggle.set(on);
                    let connected = |spots: &[Spot]| spots.iter().find(|spot| spot.connected).map(|spot| spot.name.clone());
                    if connected(&page.spots.borrow()) != connected(&found) || page.current.first_child().is_none() {
                        page.show_current(found.iter().find(|spot| spot.connected)).await;
                    }
                    page.known.replace(known);
                    page.spots.replace(found);
                    page.fill();
                }
                Err(err) => view.show_error(&err),
            }
        });
    }

    async fn show_current(self: &Rc<Self>, spot: Option<&Spot>) {
        let facts = match spot {
            Some(spot) => device_details(&spot.device).await.unwrap_or_default(),
            None => Vec::new(),
        };
        widgets::clear(&self.current);
        if let Some(spot) = spot {
            let expander = Expander::new(Row::new(Some(WIFI), &format!("{} properties", spot.name), "Connected"), false);
            expander.add(&details(&facts));
            self.current.append(&expander.area);
        }
    }

    fn fill(self: &Rc<Self>) {
        widgets::clear(&self.list);
        let (spots, known) = (self.spots.borrow(), self.known.borrow());
        if spots.is_empty() {
            self.list.append(&label("No networks found", "nothing"));
        }
        for spot in spots.iter() {
            let saved = known.iter().find(|known| known.ssid == spot.name).cloned();
            let busy = self.busy.borrow().as_deref() == Some(&*spot.name);
            let secured = if spot.security == Security::Open { "Open" } else { "Secured" };
            let state = match (busy, spot.connected, &saved) {
                (true, ..) => "Connecting…".to_owned(),
                (_, true, _) => format!("Connected, {}", secured.to_lowercase()),
                (_, _, Some(_)) => format!("Saved, {}", secured.to_lowercase()),
                _ => secured.to_owned(),
            };
            let icon = Glyph::new(strength(spot.signal), 20).area.upcast();
            let row = Row::with_icon(Some(icon), &spot.name, &state);
            let lock = Glyph::new(LOCK, 14).area;
            lock.set_visible(spot.security != Security::Open);
            let (page, text) = (Rc::downgrade(self), if spot.connected { "Disconnect" } else { "Connect" });
            let chosen = spot.clone();
            let connect = button(text, "normal", move |_| {
                if let Some(page) = page.upgrade() {
                    page.choose(&chosen, saved.as_ref());
                }
            });
            connect.set_sensitive(self.busy.borrow().is_none());
            let row = row.with(&lock);
            if spot.security == Security::Other && !known.iter().any(|known| known.ssid == spot.name) {
                row.set_about("Secured in a way that cannot be set up here");
            } else {
                row.area.append(&connect);
            }
            row.area.add_css_class("sub");
            self.list.append(&row.area);
        }
    }

    fn switch(self: &Rc<Self>, on: bool) {
        let (page, Some(view)) = (self.clone(), self.view.upgrade()) else { return };
        view.ui.act(async move {
            let done = command(&["nmcli", "radio", "wifi", if on { "on" } else { "off" }]).await;
            page.read("no");
            done.map(drop)
        });
    }

    fn choose(self: &Rc<Self>, spot: &Spot, saved: Option<&Known>) {
        let Some(view) = self.view.upgrade() else { return };
        match (saved, spot.security) {
            (Some(known), _) => {
                let (uuid, on, device) = (known.uuid.clone(), !spot.connected, spot.device.clone());
                self.work(spot, async move { command(&switch_command(&uuid, on, Some(&device))).await.map(drop) });
            }
            (None, Security::Password(short)) => self.ask_password(&view.ui, spot, short),
            (None, _) => self.join(spot, None),
        }
    }

    fn ask_password(self: &Rc<Self>, ui: &Rc<Ui>, spot: &Spot, short: bool) {
        let content = column(8);
        content.append(&label("Enter the network security key", ""));
        let entry = gtk::PasswordEntry::builder().show_peek_icon(true).activates_default(true).build();
        content.append(&entry);
        let wrong = label("The key has at least 8 characters.", "wrong");
        wrong.set_visible(false);
        content.append(&wrong);
        let (page, spot, field) = (self.clone(), spot.clone(), entry.clone());
        widgets::dialog(&ui.window, &format!("Connect to {}", spot.name.clone()), &content, "Connect", move |_| {
            let good = valid_password(&field.text(), short);
            wrong.set_visible(!good);
            if good {
                page.join(&spot, Some(field.text().into()));
            }
            good
        });
        entry.grab_focus();
    }

    /// Connects to a new network. The password goes over the system bus, so no other program can see it.
    fn join(self: &Rc<Self>, spot: &Spot, password: Option<String>) {
        let place = spot.clone();
        self.work(spot, async move {
            let manager = "org.freedesktop.NetworkManager";
            let device = dbus::call(SERVICE, ROOT, manager, "GetDeviceByIpIface", Some((&place.device,).to_variant())).await?;
            let device: ObjectPath = device.child_value(0).get().ok_or("NetworkManager gave an unexpected answer.")?;
            let point = ObjectPath::try_from(place.path.clone()).map_err(|_| "The network is gone. Search again.")?;
            let arguments = (new_connection(password.as_deref()), device, point).to_variant();
            let made = dbus::call(SERVICE, ROOT, manager, "AddAndActivateConnection", Some(arguments)).await?;
            let path = |index| made.child_value(index).str().unwrap_or_default().to_owned();
            if active(&path(1)).await {
                return Ok(());
            }
            // Otherwise the wrong password would be tried again and again.
            dbus::call(SERVICE, &path(0), "org.freedesktop.NetworkManager.Settings.Connection", "Delete", None).await.ok();
            Err(if password.is_some() { "Check the network security key and try again." } else { "The network did not let this PC in." }.into())
        });
    }

    fn work(self: &Rc<Self>, spot: &Spot, work: impl std::future::Future<Output = Result<(), String>> + 'static) {
        let Some(view) = self.view.upgrade() else { return };
        self.busy.replace(Some(spot.name.clone()));
        self.fill();
        let (page, name) = (self.clone(), spot.name.clone());
        view.ui.act(async move {
            let done = work.await;
            page.busy.take();
            page.fill();
            page.read("no");
            done.map_err(|err| format!("{name}: {err}"))
        });
    }
}

/// Waits until a connection is up, or `false` when it failed.
async fn active(path: &str) -> bool {
    for _ in 0..120 {
        // The object goes away soon after a failure.
        let Ok(all) = dbus::properties(SERVICE, path, "org.freedesktop.NetworkManager.Connection.Active").await else { return false };
        match get::<u32>(&all, "State") {
            Some(2) => return true,
            Some(3 | 4) => return false,
            _ => glib::timeout_future(Duration::from_millis(500)).await,
        }
    }
    false
}

/// What NetworkManager cannot find out by itself; it takes the rest from the access point.
fn new_connection(password: Option<&str>) -> HashMap<String, HashMap<String, glib::Variant>> {
    let secret = password.map(|password| {
        ("802-11-wireless-security".to_owned(), HashMap::from([("psk".to_owned(), password.to_variant())]))
    });
    secret.into_iter().collect()
}

/// `on` starts a saved connection, otherwise it ends.
fn switch_command<'a>(uuid: &'a str, on: bool, device: Option<&'a str>) -> Vec<&'a str> {
    let mut all = vec!["nmcli", "--wait", "45", "connection", if on { "up" } else { "down" }, "uuid", uuid];
    if let (true, Some(device)) = (on, device) {
        all.extend(["ifname", device]);
    }
    all
}

fn strength(signal: u32) -> &'static str {
    match signal {
        0..=33 => "M5.8 11 C7 9.8 9 9.8 10.2 11 M8 13.2 V13.3",
        34..=66 => "M3.5 8.6 C6 6.1 10 6.1 12.5 8.6 M5.8 11 C7 9.8 9 9.8 10.2 11 M8 13.2 V13.3",
        _ => WIFI,
    }
}

pub fn known(view: &Rc<View>) {
    let weak = Rc::downgrade(view);
    view.spawn(async move {
        let answer = known_networks().await;
        let Some(view) = weak.upgrade() else { return };
        match answer {
            Ok(mut all) => {
                if all.is_empty() {
                    view.add(&label("No saved networks", "nothing"));
                }
                all.sort_by_key(|known| known.ssid.to_lowercase());
                for known in all {
                    view.add(&known_card(&view, &known).area);
                }
            }
            Err(err) => view.show_error(&err),
        }
    });
}

fn known_card(view: &Rc<View>, known: &Known) -> Expander {
    let expander = Expander::new(Row::new(Some(WIFI), &known.ssid, ""), false);
    let (ui, uuid) = (Rc::downgrade(&view.ui), known.uuid.clone());
    let toggle = Toggle::new(known.automatic, move |toggle, on| {
        let (Some(ui), uuid, toggle) = (ui.upgrade(), uuid.clone(), toggle.clone()) else { return };
        ui.act(async move {
            let done = command(&automatic_command(&uuid, on)).await;
            if done.is_err() {
                toggle.set(!on);
            }
            done.map(drop)
        });
    });
    expander.add(&Row::new(None, "Connect automatically when in range", "").with(&toggle.area).area);
    let (ui, known) = (Rc::downgrade(&view.ui), known.clone());
    let forget = button("Forget", "normal", move |_| {
        let Some(ui) = ui.upgrade() else { return };
        ask_delete(&ui, &format!("Forget {}?", known.ssid), "Its password will be deleted from this PC.", "Forget", &known.uuid, "known");
    });
    expander.add(&Row::new(None, "Forget this network", "").with(&forget).area);
    expander
}

fn automatic_command(uuid: &str, on: bool) -> [&str; 7] {
    ["nmcli", "connection", "modify", "uuid", uuid, "connection.autoconnect", if on { "yes" } else { "no" }]
}

fn ask_delete(ui: &Rc<Ui>, question: &str, about: &str, yes: &str, uuid: &str, page: &'static str) {
    let (weak, uuid) = (Rc::downgrade(ui), uuid.to_owned());
    widgets::confirm(ui, question, about, yes, move || {
        let (Some(ui), uuid) = (weak.upgrade(), uuid.clone()) else { return };
        ui.clone().act(async move {
            command(&["nmcli", "connection", "delete", "uuid", &uuid]).await?;
            ui.reload(page);
            Ok(())
        });
    });
}

/// Devices NetworkManager takes care of.
async fn devices(kinds: &[&str]) -> Result<Vec<Record>, String> {
    let mut all = ask("DEVICE,TYPE,STATE,CONNECTION,CON-UUID", &["device", "status"]).await?;
    all.retain(|one| kinds.contains(&field(one, "TYPE")) && field(one, "STATE") != "unmanaged");
    Ok(all)
}

/// Fills a list now and whenever the network changes, unless nothing in it is different.
fn list_devices(
    view: &Rc<View>, kinds: &'static [&'static str], nothing: &'static str, make: impl Fn(&Rc<View>, &Record, Vec<(&'static str, String)>) -> Expander + 'static,
) {
    let area = column(4);
    view.add(&area);
    let (weak, make, shown) = (Rc::downgrade(view), Rc::new(make), Rc::new(RefCell::new(None)));
    let refresh = move || {
        let (Some(view), area, make, shown) = (weak.upgrade(), area.clone(), make.clone(), shown.clone()) else { return };
        let weak = weak.clone();
        view.spawn(async move {
            let answer = devices(kinds).await;
            let Some(view) = weak.upgrade() else { return };
            let all = match answer {
                Ok(all) => all,
                Err(err) => return view.show_error(&err),
            };
            let mut found = Vec::new();
            for one in all {
                let facts = device_details(field(&one, "DEVICE")).await.unwrap_or_default();
                found.push((one, facts));
            }
            if shown.borrow().as_ref() == Some(&found) {
                return;
            }
            widgets::clear(&area);
            if found.is_empty() && !nothing.is_empty() {
                area.append(&label(nothing, "nothing"));
            }
            for (one, facts) in &found {
                area.append(&make(&view, one, facts.clone()).area);
            }
            shown.replace(Some(found));
        });
    };
    refresh();
    follow(view, refresh);
}

fn state(text: &str) -> &'static str {
    match text {
        "connected" | "connected (externally)" => "Connected",
        "unavailable" => "Not connected: no cable",
        text if text.starts_with("connecting") => "Connecting…",
        _ => "Not connected",
    }
}

pub fn ethernet(view: &Rc<View>) {
    list_devices(view, &["ethernet"], "This PC has no network port in use", |view, one, facts| {
        let connected = field(one, "STATE").starts_with("connected");
        let name = if connected { field(one, "CONNECTION") } else { "Ethernet" };
        let mut row = Row::new(Some(ETHERNET), name, state(field(one, "STATE")));
        if connected || field(one, "STATE") == "disconnected" {
            let (ui, device) = (Rc::downgrade(&view.ui), field(one, "DEVICE").to_owned());
            row = row.with(&button(if connected { "Disconnect" } else { "Connect" }, "normal", move |_| {
                let (Some(ui), device) = (ui.upgrade(), device.clone()) else { return };
                ui.act(async move { command(&["nmcli", "device", if connected { "disconnect" } else { "connect" }, &device]).await.map(drop) });
            }));
        }
        let expander = Expander::new(row, true);
        expander.add(&details(&facts));
        expander
    });
}

pub fn vpn(view: &Rc<View>) {
    let ui = Rc::downgrade(&view.ui);
    let add = button("Add VPN", "accent", move |_| {
        if let Some(ui) = ui.upgrade() {
            import(&ui);
        }
    });
    Row::new(None, "VPN connections", "Add one from a WireGuard (.conf) or OpenVPN (.ovpn) file").with(&add).card().add_to(view);
    let list = column(4);
    view.add(&list);
    let weak = Rc::downgrade(view);
    view.spawn(async move {
        let answer = ask("NAME,UUID,TYPE,ACTIVE", &["connection", "show"]).await;
        let Some(view) = weak.upgrade() else { return };
        match answer {
            Ok(all) => {
                for one in all.iter().filter(|one| ["vpn", "wireguard"].contains(&field(one, "TYPE"))) {
                    list.append(&vpn_card(&view, one).area);
                }
            }
            Err(err) => view.show_error(&err),
        }
    });
    view.heading("Active tunnels");
    list_devices(view, &["tun", "wireguard", "vpn"], "No tunnel is active", |_, one, facts| {
        let by = if field(one, "STATE").contains("externally") { "Connected, managed by its own app" } else { state(field(one, "STATE")) };
        let expander = Expander::new(Row::new(Some(SHIELD), field(one, "CONNECTION"), by), true);
        expander.add(&details(&facts));
        expander
    });
}

fn vpn_card(view: &Rc<View>, one: &Record) -> Row {
    let (name, uuid) = (field(one, "NAME").to_owned(), field(one, "UUID").to_owned());
    let kind = if field(one, "TYPE") == "wireguard" { "WireGuard" } else { "VPN" };
    let (ui, id) = (Rc::downgrade(&view.ui), uuid.clone());
    let toggle = Toggle::new(field(one, "ACTIVE") == "yes", move |toggle, on| {
        let (Some(ui), id, toggle) = (ui.upgrade(), id.clone(), toggle.clone()) else { return };
        ui.act(async move {
            let done = command(&switch_command(&id, on, None)).await;
            if done.is_err() {
                toggle.set(!on);
            }
            done.map(drop)
        });
    });
    let ui = Rc::downgrade(&view.ui);
    let title = name.clone();
    let remove = button("Remove", "normal", move |_| {
        if let Some(ui) = ui.upgrade() {
            ask_delete(&ui, &format!("Remove {title}?"), "The connection and its keys will be deleted from this PC.", "Remove", &uuid, "vpn");
        }
    });
    Row::new(Some(SHIELD), &name, kind).with(&remove).with(&toggle.area).card()
}

fn import(ui: &Rc<Ui>) {
    let filter = gtk::FileFilter::new();
    filter.set_name(Some("VPN files"));
    filter.add_pattern("*.conf");
    filter.add_pattern("*.ovpn");
    let ui = ui.clone();
    ui.clone().act(async move {
        let Some(path) = widgets::choose_file(&ui, "Add a VPN", &filter).await? else { return Ok(()) };
        command(&import_command(&path)).await?;
        ui.reload("vpn");
        Ok(())
    });
}

fn import_command(path: &str) -> [&str; 7] {
    ["nmcli", "connection", "import", "type", if path.ends_with(".ovpn") { "openvpn" } else { "wireguard" }, "file", path]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_begin_with_the_first_key() {
        let all = records("NAME:a:b\nTYPE:wifi\n\nNAME:\nTYPE:x\n");
        assert_eq!(all.len(), 2);
        assert_eq!((field(&all[0], "NAME"), field(&all[1], "TYPE"), field(&all[1], "NONE")), ("a:b", "x", ""));
        assert!(records("").is_empty());
    }

    #[test]
    fn networks_once_and_in_order() {
        let text = "IN-USE: \nSSID:Cafe\nSIGNAL:90\nSECURITY:\nDEVICE:w\nDBUS-PATH:/1\n\
            IN-USE: \nSSID:Home: 5G\nSIGNAL:80\nSECURITY:WPA2\nDEVICE:w\nDBUS-PATH:/2\n\
            IN-USE:*\nSSID:Home: 5G\nSIGNAL:40\nSECURITY:WPA2\nDEVICE:w\nDBUS-PATH:/3\n\
            IN-USE: \nSSID:\nSIGNAL:99\nSECURITY:WPA2\nDEVICE:w\nDBUS-PATH:/4\n";
        let found = spots(&records(text));
        let short: Vec<_> = found.iter().map(|s| (&*s.name, s.connected, &*s.path)).collect();
        assert_eq!(short, [("Home: 5G", true, "/3"), ("Cafe", false, "/1")]);
        assert_eq!(found[1].security, Security::Open);
    }

    #[test]
    fn security_and_passwords() {
        assert_eq!(Security::of("WPA2 WPA3"), Security::Password(false));
        assert_eq!(Security::of("WPA3"), Security::Password(true));
        assert_eq!(Security::of("WPA2 802.1X"), Security::Other);
        assert!(valid_password("12345678", false) && valid_password(&"a".repeat(64), false) && valid_password("short", true));
        assert!(!valid_password("1234567", false) && !valid_password(&"x".repeat(64), false) && !valid_password("", true));
    }

    #[test]
    fn a_new_connection_has_the_type_networkmanager_wants() {
        assert_eq!(new_connection(Some("secret123")).to_variant().type_().as_str(), "a{sa{sv}}");
        assert_eq!(new_connection(None).to_variant().print(true), "@a{sa{sv}} {}");
        let path = ObjectPath::try_from("/a").unwrap();
        assert_eq!((new_connection(None), path.clone(), path).to_variant().type_().as_str(), "(a{sa{sv}}oo)");
    }

    #[test]
    fn commands() {
        assert_eq!(switch_command("U", true, Some("wlo1")).join(" "), "nmcli --wait 45 connection up uuid U ifname wlo1");
        assert_eq!(switch_command("U", false, Some("wlo1")).join(" "), "nmcli --wait 45 connection down uuid U");
        assert_eq!(automatic_command("U", false).join(" "), "nmcli connection modify uuid U connection.autoconnect no");
        assert_eq!(import_command("/x/a.ovpn")[4], "openvpn");
        assert_eq!(import_command("/x/wg0.conf")[4], "wireguard");
    }

    #[test]
    fn status_in_words() {
        let wifi = records("TYPE:802-11-wireless\nNAME:Home\nTYPE:tun\nNAME:warp\n");
        assert_eq!(summarize(&wifi, "full"), Status { name: "Home".into(), state: "Connected", kind: Kind::Wifi });
        assert_eq!(summarize(&wifi, "none").state, "No internet");
        assert_eq!(summarize(&[], "full").glyph(), OFFLINE);
    }

    #[test]
    fn details_join_lists() {
        let all = records("GENERAL.DEVICE:e\nIP4.DNS[1]:1.1.1.1\nIP4.DNS[2]:9.9.9.9\nIP4.GATEWAY:--\n");
        let facts: HashMap<_, _> = describe(&all[0]).into_iter().collect();
        assert_eq!((&*facts["IPv4 DNS servers"], &*facts["IPv4 default gateway"]), ("1.1.1.1\n9.9.9.9", ""));
    }
}
