//! Answers the desktop portal, through which browsers and most other programs ask for files. D-Bus starts it when it is
//! needed first (data/*.service.in), and it ends when it had nothing to do for a while.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gio, glib};

use crate::picker::{self, Choice, Goal, Kind, Request};

const NAME: &str = "org.freedesktop.impl.portal.desktop.snowy";
const PATH: &str = "/org/freedesktop/portal/desktop";
const CHOOSER: &str = "org.freedesktop.impl.portal.FileChooser";
const REQUEST: &str = "org.freedesktop.impl.portal.Request";
const INTERFACES: &str = r#"<node>
  <interface name="org.freedesktop.impl.portal.FileChooser">
    <method name="OpenFile"><arg type="o" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="a{sv}" direction="in"/><arg type="u" direction="out"/><arg type="a{sv}" direction="out"/></method>
    <method name="SaveFile"><arg type="o" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="a{sv}" direction="in"/><arg type="u" direction="out"/><arg type="a{sv}" direction="out"/></method>
    <method name="SaveFiles"><arg type="o" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="a{sv}" direction="in"/><arg type="u" direction="out"/><arg type="a{sv}" direction="out"/></method>
  </interface>
  <interface name="org.freedesktop.impl.portal.Request"><method name="Close"/></interface>
</node>"#;
const IDLE: Duration = Duration::from_secs(120);

type Options = HashMap<String, glib::Variant>;

/// Keeps the program alive while windows are open, and a while after the last one.
struct Service {
    app: gtk::Application,
    main: glib::MainLoop,
    open: Cell<u32>,
    quit: RefCell<Option<glib::SourceId>>,
}

impl Service {
    fn began(&self) {
        self.open.set(self.open.get() + 1);
        if let Some(quit) = self.quit.take() {
            quit.remove();
        }
    }

    fn ended(self: &Rc<Self>) {
        self.open.set(self.open.get().saturating_sub(1));
        self.wait();
    }

    fn wait(self: &Rc<Self>) {
        if self.open.get() > 0 {
            return;
        }
        let this = self.clone();
        let quit = glib::timeout_add_local_once(IDLE, move || {
            this.quit.take();
            this.main.quit();
        });
        if let Some(old) = self.quit.replace(Some(quit)) {
            old.remove();
        }
    }
}

pub fn run() -> glib::ExitCode {
    // GTK asks the portal for its settings when it starts, and the portal waits for this program when that starts. So the
    // name comes first, and GTK only with the first window. Otherwise both, and the shell with them, wait for 25 seconds
    // after every sign-in.
    let main = glib::MainLoop::new(None, false);
    // The same name as the Explorer, for its icon on the taskbar.
    let app = gtk::Application::builder().application_id("org.snowytr.SnowyExplorer").flags(gio::ApplicationFlags::NON_UNIQUE).build();
    app.connect_startup(|_| snowy_ui::init(include_str!("style.css")));
    let service = Rc::new(Service { app, main: main.clone(), open: Cell::new(0), quit: RefCell::default() });
    service.wait();
    let lost = main.clone();
    gio::bus_own_name(
        gio::BusType::Session,
        NAME,
        gio::BusNameOwnerFlags::NONE,
        move |bus, _| {
            if let Err(err) = serve(&bus, &service) {
                eprintln!("could not offer the file chooser: {err}");
                service.main.quit();
            }
        },
        |_, _| {},
        move |_, _| lost.quit(),
    );
    main.run();
    glib::ExitCode::SUCCESS
}

fn interface(name: &str) -> Result<gio::DBusInterfaceInfo, glib::Error> {
    let node = gio::DBusNodeInfo::for_xml(INTERFACES)?;
    node.lookup_interface(name).ok_or_else(|| glib::Error::new(gio::IOErrorEnum::NotFound, name))
}

fn serve(bus: &gio::DBusConnection, service: &Rc<Service>) -> Result<(), glib::Error> {
    let (service, connection) = (service.clone(), bus.clone());
    bus.register_object(PATH, &interface(CHOOSER)?)
        .method_call(move |_, _, _, _, method, values, call| {
            let asked = values.get::<(glib::variant::ObjectPath, String, String, String, Options)>();
            let Some((handle, _, parent, title, options)) = asked else {
                return call.return_dbus_error("org.freedesktop.DBus.Error.InvalidArgs", "Unexpected values");
            };
            // Starts GTK, once.
            if let Err(err) = service.app.register(gio::Cancellable::NONE) {
                return call.return_dbus_error("org.freedesktop.DBus.Error.Failed", err.message());
            }
            let request = read(method, parent, title, &options);
            let (service, connection) = (service.clone(), connection.clone());
            service.began();
            glib::spawn_future_local(async move {
                let kinds: Vec<_> = request.kinds.iter().map(|k| k.sent.clone()).collect();
                let withdrawal = Rc::new(RefCell::new(None));
                let kept = withdrawal.clone();
                let bus = connection.clone();
                let answer = picker::ask(&service.app, request, move |window| {
                    // The program can take its question back. Must not keep the window alive.
                    let window = window.downgrade();
                    let close = interface(REQUEST).and_then(|interface| {
                        bus.register_object(handle.as_str(), &interface)
                            .method_call(move |_, _, _, _, _, _, call| {
                                if let Some(window) = window.upgrade() {
                                    window.close();
                                }
                                call.return_value(None);
                            })
                            .build()
                    });
                    kept.replace(close.inspect_err(|err| eprintln!("the question cannot be taken back: {err}")).ok());
                });
                let answer = answer.await;
                if let Some(id) = withdrawal.take() {
                    connection.unregister_object(id).ok();
                }
                let results = glib::VariantDict::new(None);
                let code: u32 = match answer {
                    Some(answer) => {
                        results.insert("uris", answer.uris);
                        results.insert("choices", answer.choices);
                        results.insert("writable", true);
                        if let Some(kind) = kinds.get(answer.kind) {
                            results.insert_value("current_filter", kind);
                        }
                        0
                    }
                    None => 1,
                };
                call.return_value(Some(&glib::Variant::tuple_from_iter([code.to_variant(), results.end()])));
                service.ended();
            });
        })
        .build()?;
    Ok(())
}

/// Paths come as bytes with a zero at the end.
fn path(value: &glib::Variant) -> Option<PathBuf> {
    let bytes = value.get::<Vec<u8>>()?;
    let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
    let text: &std::ffi::OsStr = std::os::unix::ffi::OsStrExt::from_bytes(&bytes[..end]);
    (!text.is_empty()).then(|| text.into())
}

fn read(method: &str, parent: String, title: String, options: &Options) -> Request {
    let flag = |key: &str| options.get(key).and_then(|v| v.get::<bool>()).unwrap_or(false);
    let text = |key: &str| options.get(key).and_then(|v| v.get::<String>()).filter(|t| !t.is_empty());
    let file = options.get("current_file").and_then(path);
    let goal = match method {
        "SaveFile" => {
            let name = file.as_ref().and_then(|f| f.file_name()).map(|n| n.to_string_lossy().into_owned()).or_else(|| text("current_name"));
            // Only a name: the folder is the choice of the user.
            Goal::Save(name.unwrap_or_default().replace('/', "_"))
        }
        "SaveFiles" => {
            let names = options.get("files").map(|all| all.iter().filter_map(|v| path(&v)).collect::<Vec<_>>()).unwrap_or_default();
            Goal::SaveAll(names.iter().filter_map(|n| n.file_name().map(PathBuf::from)).collect())
        }
        _ if flag("directory") => Goal::Folder { many: flag("multiple") },
        _ => Goal::Open { many: flag("multiple") },
    };
    let folder = file.as_deref().and_then(Path::parent).map(Path::to_owned).or_else(|| options.get("current_folder").and_then(path));
    let mut kinds: Vec<Kind> = options.get("filters").map(|all| all.iter().filter_map(|v| Kind::new(&v)).collect()).unwrap_or_default();
    let current = options.get("current_filter");
    let mut kind = current.and_then(|c| kinds.iter().position(|k| k.sent == *c));
    if let (None, Some(only)) = (kind, current.and_then(Kind::new)) {
        kinds.push(only);
        kind = Some(kinds.len() - 1);
    }
    let choices = options.get("choices").and_then(|v| v.get::<Vec<(String, String, Vec<(String, String)>, String)>>()).unwrap_or_default();
    Request {
        title,
        goal,
        accept: text("accept_label"),
        kind: kind.unwrap_or(0),
        kinds,
        folder: folder.filter(|f| f.is_dir()).map(gio::File::for_path),
        choices: choices.into_iter().map(|(id, label, options, initial)| Choice { id, label, options, initial }).collect(),
        parent,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_programs_ask_for() {
        for name in [CHOOSER, REQUEST] {
            assert!(interface(name).is_ok(), "{name}");
        }
        let kinds = vec![("SQL".to_owned(), vec![(0u32, "*.sql".to_owned())]), ("All".to_owned(), vec![(0, "*".to_owned())])];
        let options = HashMap::from([
            ("current_name".to_owned(), "../a.sql".to_variant()),
            ("current_folder".to_owned(), b"/tmp\0".to_vec().to_variant()),
            ("current_filter".to_owned(), kinds[1].to_variant()),
            ("filters".to_owned(), kinds.to_variant()),
        ]);
        let save = read("SaveFile", String::new(), "Save".into(), &options);
        assert_eq!(save.goal, Goal::Save(".._a.sql".into()));
        assert_eq!(save.folder.and_then(|f| f.path()), Some("/tmp".into()));
        assert_eq!((save.kinds.len(), save.kind), (2, 1));

        let options = HashMap::from([("directory".to_owned(), true.to_variant()), ("multiple".to_owned(), true.to_variant())]);
        assert_eq!(read("OpenFile", String::new(), String::new(), &options).goal, Goal::Folder { many: true });
        let options = HashMap::from([("files".to_owned(), vec![b"a\0".to_vec(), b"/x/b\0".to_vec()].to_variant())]);
        assert_eq!(read("SaveFiles", String::new(), String::new(), &options).goal, Goal::SaveAll(vec!["a".into(), "b".into()]));
    }
}
