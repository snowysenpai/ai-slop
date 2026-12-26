//! "Show in folder" of browsers and other programs. They ask for the file manager by its name on D-Bus. Held only while the
//! shell runs, so another desktop keeps its own file manager.

use gtk::{gio, glib};

use crate::desktop;

const NAME: &str = "org.freedesktop.FileManager1";
const PATH: &str = "/org/freedesktop/FileManager1";
const INTERFACE: &str = r#"<node><interface name="org.freedesktop.FileManager1">
  <method name="ShowFolders"><arg type="as" name="URIs" direction="in"/><arg type="s" name="StartupId" direction="in"/></method>
  <method name="ShowItems"><arg type="as" name="URIs" direction="in"/><arg type="s" name="StartupId" direction="in"/></method>
  <method name="ShowItemProperties"><arg type="as" name="URIs" direction="in"/><arg type="s" name="StartupId" direction="in"/></method>
</interface></node>"#;

pub fn serve() {
    // If another program has the name, this one gets it when that ends.
    gio::bus_own_name(
        gio::BusType::Session,
        NAME,
        gio::BusNameOwnerFlags::NONE,
        |connection, _| {
            let interface = gio::DBusNodeInfo::for_xml(INTERFACE).ok().and_then(|n| n.lookup_interface(NAME));
            let Some(interface) = interface else { return };
            let registered = connection
                .register_object(PATH, &interface)
                .method_call(|_, _, _, _, method, values, call| {
                    let uris = values.child_value(0).get::<Vec<String>>().unwrap_or_default();
                    if let Some(args) = arguments(method, &uris) {
                        desktop::start("snowy-explorer", &args);
                    }
                    call.return_value(None);
                })
                .build();
            if let Err(err) = registered {
                eprintln!("programs cannot show files in the Explorer: {err}");
            }
        },
        |_, _| {},
        |_, name| eprintln!("another program answers to {name} for now, so files are shown there"),
    );
}

/// What the Explorer is started with. Only addresses get through, nothing that it could take for an option.
fn arguments<'a>(method: &str, uris: &'a [String]) -> Option<Vec<&'a str>> {
    let uris = uris.iter().map(String::as_str).filter(|uri| glib::Uri::peek_scheme(uri).is_some());
    let mut args: Vec<_> = if method == "ShowFolders" { Vec::new() } else { vec!["--show"] };
    let options = args.len();
    args.extend(uris);
    (args.len() > options).then_some(args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_addresses_reach_the_explorer() {
        assert!(gio::DBusNodeInfo::for_xml(INTERFACE).is_ok());
        let uris = ["--portal".to_owned(), "file:///a%20b".to_owned()];
        assert_eq!(arguments("ShowItems", &uris), Some(vec!["--show", "file:///a%20b"]));
        assert_eq!(arguments("ShowFolders", &uris), Some(vec!["file:///a%20b"]));
        assert_eq!(arguments("ShowItems", &uris[..1]), None);
    }
}
