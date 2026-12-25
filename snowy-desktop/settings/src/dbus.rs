//! Calls to the services of the system.

use std::collections::HashMap;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gio, glib};

use crate::run;
use crate::ui::View;

pub type Properties = HashMap<String, glib::Variant>;

pub async fn system() -> Result<gio::DBusConnection, String> {
    gio::bus_get_future(gio::BusType::System).await.map_err(message)
}

/// The text of an error, without the technical name D-Bus puts in front.
fn message(mut err: glib::Error) -> String {
    gio::DBusError::strip_remote_error(&mut err);
    err.message().to_owned()
}

/// Calls a method; the service may ask the user for a password, so there is no time limit.
pub async fn call(
    service: &str, path: &str, interface: &str, method: &str, arguments: Option<glib::Variant>,
) -> Result<glib::Variant, String> {
    let flags = gio::DBusCallFlags::ALLOW_INTERACTIVE_AUTHORIZATION;
    let bus = system().await?;
    bus.call_future(Some(service), path, interface, method, arguments.as_ref(), None, flags, i32::MAX).await.map_err(message)
}

pub async fn properties(service: &str, path: &str, interface: &str) -> Result<Properties, String> {
    let all = call(service, path, "org.freedesktop.DBus.Properties", "GetAll", Some((interface,).to_variant())).await?;
    all.child_value(0).get().ok_or_else(|| format!("{service} gave an unexpected answer."))
}

pub async fn set_property(
    service: &str, path: &str, interface: &str, name: &str, value: impl ToVariant,
) -> Result<(), String> {
    let arguments = (interface, name, value.to_variant()).to_variant();
    call(service, path, "org.freedesktop.DBus.Properties", "Set", Some(arguments)).await.map(drop)
}

pub fn get<T: glib::variant::FromVariant>(properties: &Properties, name: &str) -> Option<T> {
    properties.get(name)?.get()
}

/// Calls back shortly after a service announced changes, until the page is left. Changes come in bursts.
pub fn watch(view: &Rc<View>, service: &'static str, path: Option<&'static str>, action: impl Fn() + 'static) {
    let weak = Rc::downgrade(view);
    view.spawn(async move {
        let Ok(bus) = system().await else { return };
        let Some(view) = weak.upgrade() else { return };
        let action = run::soon(action);
        let id = bus.signal_subscribe(Some(service), None, None, path, None, gio::DBusSignalFlags::NONE, move |_, _, _, _, _, _| action());
        view.on_close(move || bus.signal_unsubscribe(id));
    });
}
