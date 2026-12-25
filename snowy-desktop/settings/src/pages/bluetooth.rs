//! Bluetooth through BlueZ on the system bus: devices, pairing, and the search for new ones.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use gtk::prelude::*;
use gtk::{gio, glib};

use crate::dbus::{self, get, Properties};
use crate::glyphs::{HEADPHONES, KEYBOARD, MOUSE, PHONE};
use crate::ui::View;
use crate::widgets::{self, button, column, label, Row, Toggle};
use snowy_ui::glyph::{BLUETOOTH, SPEAKER_HIGH};

const BLUEZ: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
const AGENT: &str = "/org/snowytr/settings/agent";
/// What BlueZ asks a program that pairs a device.
const AGENT_XML: &str = r#"<node><interface name="org.bluez.Agent1">
    <method name="Release"/>
    <method name="Cancel"/>
    <method name="RequestPinCode"><arg type="o" direction="in"/><arg type="s" direction="out"/></method>
    <method name="DisplayPinCode"><arg type="o" direction="in"/><arg type="s" direction="in"/></method>
    <method name="RequestPasskey"><arg type="o" direction="in"/><arg type="u" direction="out"/></method>
    <method name="DisplayPasskey"><arg type="o" direction="in"/><arg type="u" direction="in"/><arg type="q" direction="in"/></method>
    <method name="RequestConfirmation"><arg type="o" direction="in"/><arg type="u" direction="in"/></method>
    <method name="RequestAuthorization"><arg type="o" direction="in"/></method>
    <method name="AuthorizeService"><arg type="o" direction="in"/><arg type="s" direction="in"/></method>
</interface></node>"#;

#[derive(Clone, Debug, PartialEq)]
struct Adapter {
    path: String,
    name: String,
    powered: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Device {
    path: String,
    name: String,
    icon: String,
    paired: bool,
    connected: bool,
    battery: Option<u8>,
    /// Seen by the running search.
    near: bool,
}

struct Bluetooth {
    view: Weak<View>,
    power: Row,
    toggle: Toggle,
    add: gtk::Button,
    known: gtk::Box,
    found_title: gtk::Label,
    found: gtk::Box,
    adapter: RefCell<Option<Adapter>>,
    shown: RefCell<Option<(Option<Adapter>, Vec<Device>)>>,
    searching: Cell<bool>,
    /// The device being paired, connected or removed.
    busy: RefCell<Option<String>>,
    /// Shows the code to type on a keyboard.
    code: RefCell<Option<gtk::Window>>,
}

pub fn build(view: &Rc<View>) {
    let bluetooth = Rc::new_cyclic(|page: &Weak<Bluetooth>| {
        let toggle = Toggle::new(false, glib::clone!(#[strong] page, move |_, on| {
            if let Some(page) = page.upgrade() {
                page.switch(on);
            }
        }));
        let add = button("Add device", "accent", glib::clone!(#[strong] page, move |_| {
            if let Some(page) = page.upgrade() {
                page.search();
            }
        }));
        add.set_sensitive(false);
        Bluetooth {
            view: Rc::downgrade(view),
            power: Row::new(Some(BLUETOOTH), "Bluetooth", "").with(&toggle.area).card(),
            toggle,
            add,
            known: column(4),
            found_title: label("", "heading"),
            found: column(4),
            adapter: RefCell::default(),
            shown: RefCell::default(),
            searching: Cell::default(),
            busy: RefCell::default(),
            code: RefCell::default(),
        }
    });
    bluetooth.power.add_to(view);
    let devices = Row::new(Some(HEADPHONES), "Devices", "Mouse, keyboard, audio and other Bluetooth devices").with(&bluetooth.add);
    devices.card().add_to(view);
    view.add(&bluetooth.known);
    view.add(&bluetooth.found_title);
    view.add(&bluetooth.found);
    bluetooth.found_title.set_visible(false);
    bluetooth.refresh();
    let page = bluetooth.clone();
    dbus::watch(view, BLUEZ, None, move || page.refresh());
    // Also keeps the page's state alive until the page is left.
    view.on_close(move || bluetooth.stop_search());
    super::children(view);
}

impl Bluetooth {
    fn refresh(self: &Rc<Self>) {
        let (page, Some(view)) = (self.clone(), self.view.upgrade()) else { return };
        view.spawn(async move {
            let answer = dbus::call(BLUEZ, "/", "org.freedesktop.DBus.ObjectManager", "GetManagedObjects", None).await;
            match answer {
                Ok(objects) => {
                    let (adapter, devices) = parse(&objects.child_value(0));
                    page.show(adapter, devices);
                }
                Err(err) => {
                    page.toggle.area.set_sensitive(false);
                    page.power.set_about(&format!("Not available: {err}"));
                }
            }
        });
    }

    fn show(self: &Rc<Self>, adapter: Option<Adapter>, devices: Vec<Device>) {
        let new = Some((adapter.clone(), devices.clone()));
        if self.shown.replace(new.clone()) == new {
            return;
        }
        let on = adapter.as_ref().is_some_and(|adapter| adapter.powered);
        self.toggle.area.set_sensitive(adapter.is_some());
        self.toggle.set(on);
        self.add.set_sensitive(on);
        self.power.set_about(&match &adapter {
            None => "This PC has no Bluetooth adapter".into(),
            Some(adapter) if on => format!("Discoverable name: “{}”", adapter.name),
            Some(_) => "Turned off".into(),
        });
        self.adapter.replace(adapter);
        self.fill(&devices);
    }

    /// Builds the lists again without asking, after `busy` changed.
    fn redraw(self: &Rc<Self>) {
        let devices = self.shown.borrow().as_ref().map(|(_, devices)| devices.clone());
        self.fill(&devices.unwrap_or_default());
    }

    fn fill(self: &Rc<Self>, devices: &[Device]) {
        widgets::clear(&self.known);
        widgets::clear(&self.found);
        for device in devices.iter().filter(|device| device.paired) {
            self.known.append(&self.row(device).area);
        }
        self.found_title.set_visible(self.searching.get());
        if self.searching.get() {
            self.found_title.set_label("Searching for devices. Make sure yours is on and can be found.");
            for device in devices.iter().filter(|device| !device.paired && device.near) {
                self.found.append(&self.row(device).area);
            }
        }
    }

    fn row(self: &Rc<Self>, device: &Device) -> Row {
        let busy = self.busy.borrow().as_deref() == Some(&*device.path);
        let state = match (busy, device.connected, device.paired) {
            (true, ..) => "Working…".to_owned(),
            (_, true, _) => device.battery.map_or("Connected".into(), |level| format!("Connected, battery {level}%")),
            (_, _, true) => "Paired".into(),
            _ => "Not paired".into(),
        };
        let row = Row::new(Some(glyph(&device.icon)), &device.name, &state).card();
        let free = self.busy.borrow().is_none();
        let control = |text: &str, class: &str, action: fn(&Rc<Self>, &Device)| {
            let (page, device) = (Rc::downgrade(self), device.clone());
            let button = button(text, class, move |_| {
                if let Some(page) = page.upgrade() {
                    action(&page, &device);
                }
            });
            button.set_sensitive(free);
            row.area.append(&button);
        };
        if device.paired {
            // A device can only be connected while Bluetooth is on, but always be forgotten.
            if self.adapter.borrow().as_ref().is_some_and(|adapter| adapter.powered) {
                control(if device.connected { "Disconnect" } else { "Connect" }, "normal", Self::connect);
            }
            control("Remove", "normal", Self::remove);
        } else {
            control("Pair", "accent", Self::pair);
        }
        row
    }

    /// Runs one step with a device at a time and shows it on its row.
    fn work(self: &Rc<Self>, device: &Device, work: impl std::future::Future<Output = Result<(), String>> + 'static) {
        let Some(view) = self.view.upgrade() else { return };
        self.busy.replace(Some(device.path.clone()));
        self.redraw();
        let (page, name) = (self.clone(), device.name.clone());
        view.ui.act(async move {
            let done = work.await;
            page.busy.take();
            if let Some(code) = page.code.take() {
                code.destroy();
            }
            page.redraw();
            page.refresh();
            done.map_err(|err| format!("{name}: {err}"))
        });
    }

    fn connect(self: &Rc<Self>, device: &Device) {
        let (path, method) = (device.path.clone(), if device.connected { "Disconnect" } else { "Connect" });
        self.work(device, async move { dbus::call(BLUEZ, &path, DEVICE, method, None).await.map(drop) });
    }

    fn remove(self: &Rc<Self>, device: &Device) {
        let Some(view) = self.view.upgrade() else { return };
        let (page, device) = (self.clone(), device.clone());
        let about = "You will have to pair this device again to use it.";
        widgets::confirm(&view.ui, &format!("Remove {}?", device.name), about, "Remove", move || {
            let Some(adapter) = page.adapter.borrow().clone() else { return };
            let Ok(path) = glib::variant::ObjectPath::try_from(device.path.clone()) else { return };
            page.work(&device, async move {
                dbus::call(BLUEZ, &adapter.path, ADAPTER, "RemoveDevice", Some((path,).to_variant())).await.map(drop)
            });
        });
    }

    fn pair(self: &Rc<Self>, device: &Device) {
        let path = device.path.clone();
        self.work(device, async move {
            dbus::call(BLUEZ, &path, DEVICE, "Pair", None).await?;
            // Lets the device connect by itself later.
            dbus::set_property(BLUEZ, &path, DEVICE, "Trusted", true).await?;
            dbus::call(BLUEZ, &path, DEVICE, "Connect", None).await.map(drop)
        });
    }

    fn switch(self: &Rc<Self>, on: bool) {
        let (Some(view), Some(adapter)) = (self.view.upgrade(), self.adapter.borrow().clone()) else { return };
        let page = self.clone();
        view.ui.act(async move {
            let done = dbus::set_property(BLUEZ, &adapter.path, ADAPTER, "Powered", on).await;
            // Moves the switch back if nothing changed.
            page.shown.take();
            page.refresh();
            done
        });
    }

    /// Searches until the page is left. BlueZ also ends the search if this program dies.
    fn search(self: &Rc<Self>) {
        let (Some(view), Some(adapter)) = (self.view.upgrade(), self.adapter.borrow().clone()) else { return };
        if self.searching.replace(true) {
            return;
        }
        self.add.set_sensitive(false);
        self.redraw();
        let page = self.clone();
        view.ui.act(async move {
            let done = async {
                page.offer_agent().await?;
                dbus::call(BLUEZ, &adapter.path, ADAPTER, "StartDiscovery", None).await.map(drop)
            };
            let done = done.await;
            if done.is_err() {
                page.searching.set(false);
                page.add.set_sensitive(true);
                page.redraw();
            }
            done
        });
    }

    fn stop_search(&self) {
        let (true, Some(adapter)) = (self.searching.replace(false), self.adapter.borrow().clone()) else { return };
        glib::spawn_future_local(async move {
            // The search may have ended with Bluetooth itself.
            dbus::call(BLUEZ, &adapter.path, ADAPTER, "StopDiscovery", None).await.ok();
        });
    }

    /// Registers this page as the one that answers questions while pairing.
    async fn offer_agent(self: &Rc<Self>) -> Result<(), String> {
        let bus = dbus::system().await?;
        let failed = |err: glib::Error| err.message().to_owned();
        let node = gio::DBusNodeInfo::for_xml(AGENT_XML).map_err(failed)?;
        let interface = node.lookup_interface("org.bluez.Agent1").ok_or("The pairing agent is not described.")?;
        let page = Rc::downgrade(self);
        let id = bus
            .register_object(AGENT, &interface)
            .method_call(move |_, _, _, _, method, arguments, question| match page.upgrade() {
                Some(page) => page.answer(method, &arguments, question),
                None => question.return_dbus_error("org.bluez.Error.Rejected", "The page was closed."),
            })
            .build()
            .map_err(failed)?;
        let path = glib::variant::ObjectPath::try_from(AGENT).map_err(|err| err.to_string())?;
        let arguments = (path.clone(), "KeyboardDisplay").to_variant();
        let done = dbus::call(BLUEZ, "/org/bluez", "org.bluez.AgentManager1", "RegisterAgent", Some(arguments)).await;
        let Some(view) = self.view.upgrade() else { return Ok(()) };
        view.on_close(move || {
            glib::spawn_future_local(async move {
                let arguments = Some((path,).to_variant());
                // BlueZ forgets the agent by itself when this program ends.
                dbus::call(BLUEZ, "/org/bluez", "org.bluez.AgentManager1", "UnregisterAgent", arguments).await.ok();
                bus.unregister_object(id).ok();
            });
        });
        done.map(drop)
    }

    fn answer(self: &Rc<Self>, method: &str, arguments: &glib::Variant, question: gio::DBusMethodInvocation) {
        let rejected = |question: gio::DBusMethodInvocation| question.return_dbus_error("org.bluez.Error.Rejected", "Rejected.");
        if matches!(method, "Release" | "Cancel") {
            if let Some(code) = self.code.take() {
                code.destroy();
            }
            return question.return_value(None);
        }
        // Only for the device the user is pairing here, never for one that comes by itself.
        let path = arguments.child_value(0).str().map(str::to_owned);
        let (Some(view), true) = (self.view.upgrade(), path.is_some() && path == *self.busy.borrow()) else {
            return rejected(question);
        };
        match method {
            // Old devices without buttons all use this code.
            "RequestPinCode" => question.return_value(Some(&("0000",).to_variant())),
            "RequestAuthorization" | "AuthorizeService" => question.return_value(None),
            "DisplayPinCode" | "DisplayPasskey" => {
                let code = arguments.child_value(1);
                let code = code.str().map_or_else(|| passkey(code.get().unwrap_or(0)), str::to_owned);
                self.show_code(&view, &code);
                question.return_value(None);
            }
            "RequestConfirmation" => {
                let code = passkey(arguments.child_value(1).get().unwrap_or(0));
                let content = column(8);
                content.append(&label("Pair if this code is the same on both devices.", ""));
                content.append(&label(&code, "code"));
                let question = Rc::new(Cell::new(Some(question)));
                let asked = question.clone();
                let dialog = widgets::dialog(&view.ui.window, "Pair device", &content, "Pair", move |_| {
                    if let Some(question) = asked.take() {
                        question.return_value(None);
                    }
                    true
                });
                dialog.connect_destroy(move |_| {
                    if let Some(question) = question.take() {
                        rejected(question);
                    }
                });
            }
            _ => rejected(question),
        }
    }

    fn show_code(&self, view: &View, code: &str) {
        let content = column(8);
        content.append(&label("Type this code on the device, then press Enter there.", ""));
        content.append(&label(code, "code"));
        let new = widgets::dialog(&view.ui.window, "Pair device", &content, "OK", |_| true);
        if let Some(old) = self.code.replace(Some(new)) {
            old.destroy();
        }
    }
}

/// Codes have six digits; zeros in front count.
fn passkey(code: u32) -> String {
    format!("{code:06}")
}

fn glyph(icon: &str) -> &'static str {
    match icon {
        "audio-headset" | "audio-headphones" => HEADPHONES,
        "audio-card" | "multimedia-player" => SPEAKER_HIGH,
        "input-mouse" | "input-tablet" => MOUSE,
        "input-keyboard" => KEYBOARD,
        "phone" => PHONE,
        _ => BLUETOOTH,
    }
}

/// Reads everything BlueZ knows: the first adapter and its devices, connected ones first.
fn parse(objects: &glib::Variant) -> (Option<Adapter>, Vec<Device>) {
    let mut adapter: Option<Adapter> = None;
    let mut devices = Vec::new();
    for object in objects.iter() {
        let Some(path) = object.child_value(0).str().map(str::to_owned) else { continue };
        let Some(parts) = object.child_value(1).get::<HashMap<String, Properties>>() else { continue };
        if let Some(all) = parts.get(ADAPTER) {
            let new = Adapter { path, name: get(all, "Alias").unwrap_or_default(), powered: get(all, "Powered") == Some(true) };
            if adapter.as_ref().is_none_or(|old| new.path < old.path) {
                adapter = Some(new);
            }
        } else if let Some(all) = parts.get(DEVICE) {
            let paired = get(all, "Paired") == Some(true);
            // Without a name there is only an address, which tells nobody which device it is.
            let Some(name) = get::<String>(all, "Name").and(get(all, "Alias")).or_else(|| get(all, "Address").filter(|_| paired)) else { continue };
            devices.push(Device {
                path,
                name,
                icon: get(all, "Icon").unwrap_or_default(),
                paired,
                connected: get(all, "Connected") == Some(true),
                battery: parts.get("org.bluez.Battery1").and_then(|battery| get(battery, "Percentage")),
                near: all.contains_key("RSSI"),
            });
        }
    }
    if let Some(adapter) = &adapter {
        devices.retain(|device| device.path.starts_with(&adapter.path));
    }
    devices.sort_by_key(|device| (!device.connected, device.name.to_lowercase()));
    (adapter, devices)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(interface: &str, values: &[(&str, glib::Variant)]) -> (String, Properties) {
        (interface.into(), values.iter().map(|(name, value)| (name.to_string(), value.clone())).collect())
    }

    #[test]
    fn devices_of_the_adapter() {
        let object = |path: &str, parts: Vec<(String, Properties)>| {
            let path = glib::variant::ObjectPath::try_from(path.to_owned()).unwrap();
            glib::Variant::from_dict_entry(&path.to_variant(), &parts.into_iter().collect::<HashMap<_, _>>().to_variant())
        };
        let device = |name: &str, paired: bool, connected: bool| {
            part(DEVICE, &[
                ("Name", name.to_variant()), ("Alias", name.to_variant()), ("Paired", paired.to_variant()),
                ("Connected", connected.to_variant()), ("Icon", "input-mouse".to_variant()),
            ])
        };
        let nameless = part(DEVICE, &[("Alias", "AA-BB".to_variant()), ("Address", "AA:BB".to_variant()), ("RSSI", (-60i16).to_variant())]);
        let battery = part("org.bluez.Battery1", &[("Percentage", 80u8.to_variant())]);
        let objects = [
            object("/org/bluez/hci0", vec![part(ADAPTER, &[("Alias", "snowy".to_variant()), ("Powered", true.to_variant())])]),
            object("/org/bluez/hci0/dev_1", vec![device("Zed", true, true), battery]),
            object("/org/bluez/hci0/dev_2", vec![device("Alpha", true, false)]),
            object("/org/bluez/hci0/dev_3", vec![nameless]),
        ];
        let all = glib::Variant::array_from_iter_with_type(glib::VariantTy::new("{oa{sa{sv}}}").unwrap(), objects);
        let (adapter, devices) = parse(&all);
        assert_eq!(adapter, Some(Adapter { path: "/org/bluez/hci0".into(), name: "snowy".into(), powered: true }));
        let names: Vec<_> = devices.iter().map(|device| (&*device.name, device.connected, device.battery)).collect();
        assert_eq!(names, [("Zed", true, Some(80)), ("Alpha", false, None)]);
    }

    #[test]
    fn codes_and_agent() {
        assert_eq!(passkey(42), "000042");
        assert!(gio::DBusNodeInfo::for_xml(AGENT_XML).unwrap().lookup_interface("org.bluez.Agent1").is_some());
    }
}
