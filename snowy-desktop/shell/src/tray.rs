//! Icons of programs that run in the background, behind the arrow on the taskbar.
//!
//! Programs announce themselves to a "watcher" by the StatusNotifierItem protocol, which the shell runs as well.

use std::cell::{OnceCell, RefCell};
use std::rc::{Rc, Weak};

use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use crate::flyout::{menu, on_right_click, Flyout};

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const ITEM: &str = "org.kde.StatusNotifierItem";
const MENU: &str = "com.canonical.dbusmenu";
const PATH: &str = "/StatusNotifierWatcher";
const INTERFACE: &str = r#"<node><interface name="org.kde.StatusNotifierWatcher">
  <method name="RegisterStatusNotifierItem"><arg type="s" direction="in"/></method>
  <method name="RegisterStatusNotifierHost"><arg type="s" direction="in"/></method>
  <property name="RegisteredStatusNotifierItems" type="as" access="read"/>
  <property name="IsStatusNotifierHostRegistered" type="b" access="read"/>
  <property name="ProtocolVersion" type="i" access="read"/>
  <signal name="StatusNotifierItemRegistered"><arg type="s"/></signal>
  <signal name="StatusNotifierItemUnregistered"><arg type="s"/></signal>
  <signal name="StatusNotifierHostRegistered"/>
</interface></node>"#;
const PER_ROW: usize = 5;

struct Item {
    name: String,
    path: String,
    button: gtk::Button,
    image: gtk::Image,
    /// Where its menu is, and whether a left click should open that as well.
    menu: RefCell<Option<String>>,
    only_menu: std::cell::Cell<bool>,
    /// Stops watching for the end of the program.
    unwatch: RefCell<Option<Box<dyn FnOnce()>>>,
    signals: RefCell<Option<gio::SignalSubscriptionId>>,
}

pub struct Tray {
    items: RefCell<Vec<Rc<Item>>>,
    connection: OnceCell<gio::DBusConnection>,
    grid: gtk::Grid,
    /// One on every taskbar.
    arrows: RefCell<Vec<glib::WeakRef<gtk::Button>>>,
    flyout: OnceCell<Flyout>,
}

impl Tray {
    pub fn start(app: &gtk::Application) -> Rc<Self> {
        let grid = gtk::Grid::builder().css_classes(["tray"]).build();
        let panel = gtk::Box::builder().css_classes(["panel"]).halign(gtk::Align::End).valign(gtk::Align::End).build();
        panel.append(&grid);
        // Above the arrow rather than in the corner.
        panel.set_margin_end(150);
        let tray = Rc::new(Self {
            items: RefCell::default(),
            connection: OnceCell::new(),
            grid,
            arrows: RefCell::default(),
            flyout: OnceCell::new(),
        });
        tray.flyout.set(Flyout::new(app, "tray", &panel, None)).ok();
        tray.serve();
        tray
    }

    /// Takes a taskbar button that shows the icons; it hides while there are none.
    pub fn add_arrow(&self, arrow: &gtk::Button) {
        arrow.set_visible(!self.items.borrow().is_empty());
        let mut arrows = self.arrows.borrow_mut();
        arrows.retain(|old| old.upgrade().is_some());
        arrows.push(arrow.downgrade());
    }

    pub fn flyout(&self) -> Option<&Flyout> {
        self.flyout.get()
    }

    fn serve(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        gio::bus_own_name(
            gio::BusType::Session,
            WATCHER,
            gio::BusNameOwnerFlags::REPLACE,
            move |connection, _| {
                let Some(this) = weak.upgrade() else { return };
                let interface = gio::DBusNodeInfo::for_xml(INTERFACE).ok().and_then(|n| n.lookup_interface(WATCHER));
                let Some(interface) = interface else { return };
                let (calls, reads) = (weak.clone(), weak.clone());
                let registered = connection
                    .register_object(PATH, &interface)
                    .method_call(move |_, sender, _, _, method, args, call| {
                        if let (Some(this), "RegisterStatusNotifierItem") = (calls.upgrade(), method) {
                            let service = args.child_value(0).get::<String>().unwrap_or_default();
                            let (name, path) = address(&service, sender.unwrap_or_default());
                            this.add(name, path);
                        }
                        call.return_value(None);
                    })
                    .property(move |_, _, _, _, property| match property {
                        "RegisteredStatusNotifierItems" => reads.upgrade().map(|t| t.names()).unwrap_or_default().to_variant(),
                        "IsStatusNotifierHostRegistered" => true.to_variant(),
                        _ => 0_i32.to_variant(),
                    })
                    .build();
                match registered {
                    Ok(_) => drop(this.connection.set(connection)),
                    Err(err) => eprintln!("could not show background programs: {err}"),
                }
            },
            {
                let weak = Rc::downgrade(self);
                move |_, _| {
                    // Programs that started earlier wait for this before they show an icon.
                    if let Some(this) = weak.upgrade() {
                        this.signal("StatusNotifierHostRegistered", None);
                    }
                }
            },
            |_, name| eprintln!("another program answers to {name}, so background programs are shown there"),
        );
    }

    fn names(&self) -> Vec<String> {
        self.items.borrow().iter().map(|i| format!("{}{}", i.name, i.path)).collect()
    }

    fn signal(&self, name: &str, value: Option<&str>) {
        let values = value.map(|v| (v,).to_variant());
        if let Some(Err(err)) = self.connection.get().map(|c| c.emit_signal(None, PATH, WATCHER, name, values.as_ref())) {
            eprintln!("could not tell programs about the tray: {err}");
        }
    }

    fn add(self: &Rc<Self>, name: String, path: String) {
        let Some(connection) = self.connection.get() else { return };
        if self.items.borrow().iter().any(|i| i.name == name && i.path == path) {
            return;
        }
        let image = gtk::Image::builder().pixel_size(16).icon_name("application-x-executable").build();
        let button = gtk::Button::builder().child(&image).css_classes(["tray-item"]).build();
        let item = Rc::new(Item {
            name: name.clone(),
            path: path.clone(),
            button: button.clone(),
            image,
            menu: RefCell::default(),
            only_menu: Default::default(),
            unwatch: RefCell::default(),
            signals: RefCell::default(),
        });
        let (this, weak) = (Rc::downgrade(self), Rc::downgrade(&item));
        button.connect_clicked(move |_| {
            let (Some(this), Some(item)) = (this.upgrade(), weak.upgrade()) else { return };
            if item.only_menu.get() {
                return this.open_menu(&item);
            }
            if let Some(flyout) = this.flyout() {
                flyout.close();
            }
            this.call(&item, &item.path, ITEM, "Activate", &(0, 0).to_variant());
        });
        let (this, weak) = (Rc::downgrade(self), Rc::downgrade(&item));
        on_right_click(&button, move || {
            if let (Some(this), Some(item)) = (this.upgrade(), weak.upgrade()) {
                this.open_menu(&item);
            }
        });

        let (this, gone) = (Rc::downgrade(self), item.clone());
        let gone = Rc::downgrade(&gone);
        let watch = gio::bus_watch_name_on_connection(
            connection,
            &name,
            gio::BusNameWatcherFlags::NONE,
            |_, _, _| {},
            move |_, _| {
                if let (Some(this), Some(item)) = (this.upgrade(), gone.upgrade()) {
                    this.remove(&item);
                }
            },
        );
        item.unwatch.replace(Some(Box::new(move || gio::bus_unwatch_name(watch))));
        let (this, weak) = (Rc::downgrade(self), Rc::downgrade(&item));
        // NewIcon, NewStatus, NewToolTip and so on only say that something changed.
        let signals = connection.signal_subscribe(
            Some(&name),
            Some(ITEM),
            None,
            Some(&path),
            None,
            gio::DBusSignalFlags::NONE,
            move |_, _, _, _, _, _| refresh(&this, &weak),
        );
        item.signals.replace(Some(signals));
        self.items.borrow_mut().push(item.clone());
        self.lay_out();
        refresh(&Rc::downgrade(self), &Rc::downgrade(&item));
        self.signal("StatusNotifierItemRegistered", Some(&format!("{name}{path}")));
    }

    fn remove(&self, item: &Rc<Item>) {
        self.items.borrow_mut().retain(|i| !Rc::ptr_eq(i, item));
        if let Some(unwatch) = item.unwatch.take() {
            unwatch();
        }
        if let (Some(signals), Some(connection)) = (item.signals.take(), self.connection.get()) {
            connection.signal_unsubscribe(signals);
        }
        self.lay_out();
        self.signal("StatusNotifierItemUnregistered", Some(&format!("{}{}", item.name, item.path)));
    }

    fn lay_out(&self) {
        while let Some(child) = self.grid.first_child() {
            self.grid.remove(&child);
        }
        let items = self.items.borrow();
        for (index, item) in items.iter().enumerate() {
            self.grid.attach(&item.button, (index % PER_ROW) as i32, (index / PER_ROW) as i32, 1, 1);
        }
        self.arrows.borrow().iter().filter_map(|a| a.upgrade()).for_each(|arrow| arrow.set_visible(!items.is_empty()));
        if let Some(flyout) = self.flyout().filter(|_| items.is_empty()) {
            flyout.close();
        }
    }

    /// Asks a program for something without waiting for an answer.
    fn call(&self, item: &Item, path: &str, interface: &str, method: &str, args: &glib::Variant) {
        let Some(connection) = self.connection.get() else { return };
        let what = format!("{method} of {}", item.name);
        connection.call(
            Some(&item.name), path, interface, method, Some(args), None, gio::DBusCallFlags::NONE, 5000, gio::Cancellable::NONE,
            move |answer| {
                if let Err(err) = answer {
                    eprintln!("{what}: {err}");
                }
            },
        );
    }

    fn open_menu(self: &Rc<Self>, item: &Rc<Item>) {
        let (this, item) = (self.clone(), item.clone());
        glib::spawn_future_local(async move {
            let Some(path) = item.menu.borrow().clone() else {
                // Without a menu of the common kind the program shows its own.
                return this.call(&item, &item.path, ITEM, "ContextMenu", &(0, 0).to_variant());
            };
            let Some(connection) = this.connection.get() else { return };
            let ask = |method: &'static str, args: glib::Variant| {
                connection.call_future(
                    Some(&item.name), &path, MENU, method, Some(&args), None, gio::DBusCallFlags::NONE, 3000,
                )
            };
            // Some programs only fill their menu when asked; those that do not know this fail harmlessly.
            ask("AboutToShow", (0_i32,).to_variant()).await.ok();
            match ask("GetLayout", (0_i32, -1_i32, Vec::<String>::new()).to_variant()).await {
                Ok(answer) => this.show_menu(&item, &path, &entries(&answer.child_value(1))),
                Err(err) => eprintln!("could not read the menu of {}: {err}", item.name),
            }
        });
    }

    fn show_menu(self: &Rc<Self>, item: &Rc<Item>, path: &str, list: &[Entry]) {
        let shown = list.iter().map(|entry| {
            let (this, item, path, entry) = (Rc::downgrade(self), item.clone(), path.to_owned(), entry.clone());
            let label = match (entry.checked, entry.children.is_empty()) {
                (true, _) => format!("✓ {}", entry.label),
                (_, false) => format!("{}  ›", entry.label),
                _ => entry.label.clone(),
            };
            let action: Box<dyn Fn()> = Box::new(move || {
                let Some(this) = this.upgrade() else { return };
                if !entry.children.is_empty() {
                    return this.show_menu(&item, &path, &entry.children);
                }
                if let Some(flyout) = this.flyout() {
                    flyout.close();
                }
                let args = (entry.id, "clicked", 0_i32.to_variant(), 0_u32).to_variant();
                this.call(&item, &path, MENU, "Event", &args);
            });
            (label, action)
        });
        menu(&item.button, shown.collect());
    }
}

/// The bus name and object of an item: programs send either one, or both.
fn address(service: &str, sender: &str) -> (String, String) {
    match service.find('/') {
        Some(0) => (sender.to_owned(), service.to_owned()),
        Some(index) => (service[..index].to_owned(), service[index..].to_owned()),
        None if service.is_empty() => (sender.to_owned(), "/StatusNotifierItem".into()),
        None => (service.to_owned(), "/StatusNotifierItem".into()),
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Entry {
    id: i32,
    /// Empty for a line between entries.
    label: String,
    checked: bool,
    children: Vec<Entry>,
}

/// The visible entries below a menu node: ID, properties, children.
fn entries(node: &glib::Variant) -> Vec<Entry> {
    let list = node.child_value(2);
    (0..list.n_children())
        .filter_map(|index| {
            let node = list.child_value(index).as_variant()?;
            let properties = glib::VariantDict::new(Some(&node.child_value(1)));
            let flag = |name| properties.lookup_value(name, None).and_then(|v| v.get::<bool>()).unwrap_or(true);
            let text = |name| properties.lookup_value(name, None).and_then(|v| v.get::<String>()).unwrap_or_default();
            if !flag("visible") || !flag("enabled") {
                return None;
            }
            let line = text("type") == "separator";
            let checked = properties.lookup_value("toggle-state", None).and_then(|v| v.get::<i32>()) == Some(1);
            let label = if line { String::new() } else { without_underlines(&text("label")) };
            (line || !label.is_empty()).then(|| Entry { id: node.child_value(0).get().unwrap_or(0), label, checked, children: entries(&node) })
        })
        .collect()
}

/// "_File" underlines the F; a doubled underscore is a real one.
fn without_underlines(label: &str) -> String {
    label.replace("__", "\u{0}").replace('_', "").replace('\u{0}', "_")
}

/// Reads everything about an item again.
fn refresh(tray: &Weak<Tray>, item: &Weak<Item>) {
    let (Some(tray), Some(item)) = (tray.upgrade(), item.upgrade()) else { return };
    glib::spawn_future_local(async move {
        let Some(connection) = tray.connection.get() else { return };
        let answer = connection
            .call_future(
                Some(&item.name), &item.path, "org.freedesktop.DBus.Properties", "GetAll", Some(&(ITEM,).to_variant()), None,
                gio::DBusCallFlags::NONE, 3000,
            )
            .await;
        let answer = match answer {
            Ok(answer) => answer.child_value(0),
            Err(err) => return eprintln!("could not ask {}: {err}", item.name),
        };
        let all = glib::VariantDict::new(Some(&answer));
        let text = |name| all.lookup_value(name, None).and_then(|v| v.str().map(str::to_owned)).filter(|t| !t.is_empty());
        item.only_menu.set(all.lookup_value("ItemIsMenu", None).and_then(|v| v.get::<bool>()).unwrap_or(false));
        item.menu.replace(text("Menu").filter(|path| path != "/NO_DBUSMENU"));
        let tip = all.lookup_value("ToolTip", None).filter(|t| t.n_children() == 4).and_then(|t| t.child_value(2).get::<String>());
        item.button.set_tooltip_text(tip.filter(|t| !t.is_empty()).or_else(|| text("Title")).as_deref());

        let attention = text("Status").as_deref() == Some("NeedsAttention");
        let names = if attention { ["AttentionIconName", "IconName"] } else { ["IconName", "AttentionIconName"] };
        let pictures = if attention { ["AttentionIconPixmap", "IconPixmap"] } else { ["IconPixmap", "AttentionIconPixmap"] };
        if let (Some(dir), Some(display)) = (text("IconThemePath"), gdk::Display::default()) {
            let theme = gtk::IconTheme::for_display(&display);
            if !theme.search_path().iter().any(|p| p.as_os_str() == dir.as_str()) {
                theme.add_search_path(&dir);
            }
        }
        let known = |name: &String| {
            name.starts_with('/') || gdk::Display::default().is_some_and(|d| gtk::IconTheme::for_display(&d).has_icon(name))
        };
        let icon = names.iter().find_map(|n| text(n)).filter(known).and_then(|name| crate::notify::icon(&name));
        if let Some(icon) = icon {
            item.image.set_from_gicon(&icon);
        } else if let Some(picture) = pictures.iter().find_map(|n| pixmap(&all.lookup_value(n, None)?)) {
            item.image.set_paintable(Some(&picture));
        }
    });
}

/// The best of the sizes a program offers; pixels are alpha, red, green, blue.
fn pixmap(value: &glib::Variant) -> Option<gdk::Texture> {
    let sizes: Vec<(i32, i32, Vec<u8>)> = value.get()?;
    let fits = |(w, h, pixels): &&(i32, i32, Vec<u8>)| *w > 0 && *h > 0 && pixels.len() as i64 >= i64::from(*w) * i64::from(*h) * 4;
    // The smallest that need not be enlarged, else the largest.
    let (w, h, pixels) = sizes.iter().filter(fits).min_by_key(|(w, ..)| if *w >= 16 { *w } else { 10_000 - *w })?;
    let bytes = glib::Bytes::from(&pixels[..]);
    Some(gdk::MemoryTexture::new(*w, *h, gdk::MemoryFormat::A8r8g8b8, &bytes, *w as usize * 4).upcast())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_by_name_by_path_or_both() {
        let to = |service| address(service, ":1.5");
        assert_eq!(to("org.kde.StatusNotifierItem-7-1").1, "/StatusNotifierItem");
        assert_eq!(to("/org/ayatana/x"), (":1.5".into(), "/org/ayatana/x".into()));
        assert_eq!(to(":1.9/Item"), (":1.9".into(), "/Item".into()));
    }

    #[test]
    fn menus_leave_out_what_cannot_be_used() {
        type Node = (i32, glib::VariantDict, Vec<glib::Variant>);
        let node = |id: i32, set: &[(&str, glib::Variant)], children: Vec<glib::Variant>| {
            let properties = glib::VariantDict::new(None);
            set.iter().for_each(|(k, v)| properties.insert_value(k, v));
            let node: Node = (id, properties, children);
            glib::Variant::tuple_from_iter([
                node.0.to_variant(),
                node.1.end(),
                glib::Variant::array_from_iter_with_type(glib::VariantTy::VARIANT, node.2.iter().map(|c| c.to_variant())),
            ])
        };
        let root = node(0, &[], vec![
            node(1, &[("label", "_Open__it".to_variant()), ("toggle-state", 1.to_variant())], vec![]),
            node(2, &[("type", "separator".to_variant())], vec![]),
            node(3, &[("label", "Hidden".to_variant()), ("visible", false.to_variant())], vec![]),
        ]);
        let found = entries(&root);
        assert_eq!(found.len(), 2);
        assert_eq!((found[0].id, found[0].label.as_str(), found[0].checked), (1, "Open_it", true));
        assert!(found[1].label.is_empty());
    }
}
