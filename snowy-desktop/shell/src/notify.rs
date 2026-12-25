//! Notifications: the service programs send them to, the cards that pop up, and the list above the calendar.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use snowy_ui::glyph::{Glyph, BELL, CLOSE};

const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const INTERFACE: &str = r#"<node><interface name="org.freedesktop.Notifications">
  <method name="Notify">
    <arg type="s" direction="in"/><arg type="u" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/>
    <arg type="s" direction="in"/><arg type="as" direction="in"/><arg type="a{sv}" direction="in"/><arg type="i" direction="in"/>
    <arg type="u" direction="out"/>
  </method>
  <method name="CloseNotification"><arg type="u" direction="in"/></method>
  <method name="GetCapabilities"><arg type="as" direction="out"/></method>
  <method name="GetServerInformation">
    <arg type="s" direction="out"/><arg type="s" direction="out"/><arg type="s" direction="out"/><arg type="s" direction="out"/>
  </method>
  <signal name="NotificationClosed"><arg type="u"/><arg type="u"/></signal>
  <signal name="ActionInvoked"><arg type="u"/><arg type="s"/></signal>
</interface></node>"#;

/// Older ones are dropped from the list.
const KEEP: usize = 50;
const POPUPS: usize = 3;
/// A little longer than the animation "note-leave" in style.css.
const LEAVE: Duration = Duration::from_millis(220);

/// Why a notification went away, as the specification numbers it.
#[derive(Clone, Copy)]
enum Reason {
    Expired = 1,
    Dismissed = 2,
    Closed = 3,
}

#[derive(Clone, Default)]
pub struct Note {
    pub id: u32,
    pub app: String,
    pub title: String,
    pub body: String,
    pub icon: Option<gio::Icon>,
    pub picture: Option<gdk::Texture>,
    /// Keys and labels; the key "default" belongs to a click on the notification itself.
    pub actions: Vec<(String, String)>,
    /// Instead of telling a program: what a click on one of the shell's own notifications opens.
    pub opens: Option<gio::File>,
    pub urgent: bool,
    pub transient: bool,
    pub time: String,
}

pub struct Notifications {
    notes: RefCell<Vec<Note>>,
    popups: RefCell<Vec<(u32, gtk::Widget)>>,
    next: Cell<u32>,
    quiet: Cell<bool>,
    quiet_button: gtk::Button,
    seconds: Cell<u32>,
    /// Told when the user switches "do not disturb" here.
    pub on_quiet: OnceCell<Box<dyn Fn(bool)>>,
    connection: OnceCell<gio::DBusConnection>,
    window: gtk::Window,
    stack: gtk::Box,
    /// The panel above the calendar.
    pub panel: gtk::Box,
    list: gtk::Box,
}

impl Notifications {
    pub fn start(app: &gtk::Application) -> Rc<Self> {
        // Not resizable, it shrinks with the cards that go, and the others stay at the bottom.
        let window = gtk::Window::builder().application(app).css_classes(["flyout"]).resizable(false).build();
        window.init_layer_shell();
        window.set_namespace(Some("notifications"));
        window.set_layer(Layer::Overlay);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_anchor(Edge::Bottom, true);
        window.set_anchor(Edge::Right, true);
        let stack = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["popups"]).spacing(8).build();
        window.set_child(Some(&stack));

        let list = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["notes"]).spacing(4).build();
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(420)
            .child(&list)
            .build();
        let quiet = gtk::Button::builder().child(&Glyph::new(BELL, 16).area).css_classes(["note-tool"]).build();
        quiet.set_tooltip_text(Some("Do not disturb"));
        let clear = gtk::Button::builder().label("Clear all").css_classes(["note-tool", "wide"]).build();
        let header = gtk::Box::builder().spacing(8).css_classes(["notes-header"]).build();
        header.append(&gtk::Label::builder().label("Notifications").xalign(0.0).hexpand(true).css_classes(["heading"]).build());
        header.append(&quiet);
        header.append(&clear);
        let panel = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["panel", "notes-panel"])
            .width_request(336)
            .build();
        panel.append(&header);
        panel.append(&scroller);

        let this = Rc::new(Self {
            notes: RefCell::default(),
            popups: RefCell::default(),
            next: Cell::new(1),
            quiet: Cell::new(false),
            quiet_button: quiet.clone(),
            seconds: Cell::new(5),
            on_quiet: OnceCell::new(),
            connection: OnceCell::new(),
            window,
            stack,
            panel,
            list,
        });
        let weak = Rc::downgrade(&this);
        quiet.connect_clicked(move |_| {
            let Some(this) = weak.upgrade() else { return };
            this.set_quiet(!this.quiet.get());
            if let Some(changed) = this.on_quiet.get() {
                changed(this.quiet.get());
            }
        });
        let weak = Rc::downgrade(&this);
        clear.connect_clicked(move |_| {
            let Some(this) = weak.upgrade() else { return };
            let ids: Vec<u32> = this.notes.borrow().iter().map(|n| n.id).collect();
            ids.into_iter().for_each(|id| this.remove(id, Reason::Dismissed));
        });
        this.fill();
        this.serve();
        this
    }

    fn serve(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        // Lives as long as the shell.
        gio::bus_own_name(
            gio::BusType::Session,
            NAME,
            gio::BusNameOwnerFlags::REPLACE,
            move |connection, _| {
                let Some(this) = weak.upgrade() else { return };
                let interface = gio::DBusNodeInfo::for_xml(INTERFACE).ok().and_then(|n| n.lookup_interface(NAME));
                let Some(interface) = interface else { return };
                let weak = weak.clone();
                let registered = connection
                    .register_object(PATH, &interface)
                    .method_call(move |_, _, _, _, method, args, call| {
                        let Some(this) = weak.upgrade() else { return };
                        call.return_value(this.answer(method, &args).as_ref());
                    })
                    .build();
                match registered {
                    Ok(_) => drop(this.connection.set(connection)),
                    Err(err) => eprintln!("could not receive notifications: {err}"),
                }
            },
            |_, _| {},
            |_, name| eprintln!("another program answers to {name}, so its notifications are shown instead"),
        );
    }

    fn answer(self: &Rc<Self>, method: &str, args: &glib::Variant) -> Option<glib::Variant> {
        match method {
            "Notify" => Some((self.receive(args),).to_variant()),
            "CloseNotification" => {
                if let Some(id) = args.child_value(0).get::<u32>() {
                    self.remove(id, Reason::Closed);
                }
                None
            }
            "GetCapabilities" => {
                let can = ["body", "body-markup", "actions", "icon-static", "persistence"];
                Some((can.map(String::from).to_vec(),).to_variant())
            }
            _ => Some(("Snowy", "Snowy", env!("CARGO_PKG_VERSION"), "1.2").to_variant()),
        }
    }

    fn receive(self: &Rc<Self>, args: &glib::Variant) -> u32 {
        let text = |index| args.child_value(index).get::<String>().unwrap_or_default();
        let replaces = args.child_value(1).get::<u32>().unwrap_or_default();
        let hints = glib::VariantDict::new(Some(&args.child_value(6)));
        let hint = |names: &[&str]| names.iter().find_map(|n| hints.lookup_value(n, None));
        let actions: Vec<String> = args.child_value(5).get().unwrap_or_default();
        let entry = hint(&["desktop-entry"]).and_then(|v| v.get::<String>());
        let program = entry.and_then(|id| gio::DesktopAppInfo::new(&format!("{id}.desktop")));

        let picture = hint(&["image-data", "image_data", "icon_data"]).and_then(|v| picture(&v));
        let path = hint(&["image-path", "image_path"]).and_then(|v| v.get::<String>());
        let named = |name: &str| icon(name);
        let icon = named(&text(2)).or_else(|| path.as_deref().and_then(named)).or_else(|| program.as_ref()?.icon());
        let app = program.map(|p| p.display_name().to_string()).unwrap_or_else(|| text(0));
        self.show(Note {
            id: replaces,
            app,
            title: text(3),
            body: text(4),
            icon,
            picture,
            actions: actions.chunks_exact(2).map(|pair| (pair[0].clone(), pair[1].clone())).collect(),
            opens: None,
            urgent: hint(&["urgency"]).and_then(|v| v.get::<u8>()) == Some(2),
            transient: hint(&["transient"]).and_then(|v| v.get::<bool>()).unwrap_or(false),
            time: String::new(),
        })
    }

    fn set_quiet(&self, quiet: bool) {
        self.quiet.set(quiet);
        if quiet {
            self.quiet_button.add_css_class("on");
        } else {
            self.quiet_button.remove_css_class("on");
        }
    }

    pub fn configure(&self, quiet: bool, seconds: u32) {
        self.set_quiet(quiet);
        self.seconds.set(seconds.clamp(2, 300));
    }

    /// Shows a notification, in place of an older one if its ID says so.
    pub fn show(self: &Rc<Self>, mut note: Note) -> u32 {
        if note.id == 0 {
            note.id = self.next.get();
            self.next.set(note.id.checked_add(1).unwrap_or(1));
        }
        let id = note.id;
        let now = glib::DateTime::now_local().and_then(|t| t.format("%H:%M"));
        note.time = now.map(|t| t.to_string()).unwrap_or_default();
        // The new card takes its place at once.
        self.drop_popup(id);
        if !self.quiet.get() || note.urgent {
            self.pop_up(&note);
        }
        {
            let mut notes = self.notes.borrow_mut();
            notes.retain(|n| n.id != id);
            notes.insert(0, note);
            notes.truncate(KEEP);
        }
        self.fill();
        id
    }

    fn pop_up(self: &Rc<Self>, note: &Note) {
        let card = self.card(note, true);
        self.stack.append(&card);
        self.popups.borrow_mut().push((note.id, card));
        let oldest = (self.popups.borrow().len() > POPUPS).then(|| self.popups.borrow()[0].0);
        if let Some(id) = oldest {
            self.close_popup(id);
        }
        self.window.present();
        if !note.urgent {
            let (weak, id) = (Rc::downgrade(self), note.id);
            glib::timeout_add_local(Duration::from_millis(u64::from(self.seconds.get()) * 1000 + 500), move || {
                let Some(this) = weak.upgrade() else { return glib::ControlFlow::Break };
                let hovered = this.popups.borrow().iter().any(|(i, card)| {
                    *i == id && card.state_flags().contains(gtk::StateFlags::PRELIGHT)
                });
                if hovered {
                    return glib::ControlFlow::Continue;
                }
                this.close_popup(id);
                let transient = this.notes.borrow().iter().any(|n| n.id == id && n.transient);
                if transient {
                    this.remove(id, Reason::Expired);
                }
                glib::ControlFlow::Break
            });
        }
    }

    fn take_popup(&self, id: u32) -> Option<gtk::Widget> {
        let mut popups = self.popups.borrow_mut();
        popups.iter().position(|(i, _)| *i == id).map(|index| popups.remove(index).1)
    }

    /// Lets a card slide out of the screen to the right.
    fn close_popup(self: &Rc<Self>, id: u32) {
        let Some(card) = self.take_popup(id) else { return };
        card.set_can_target(false);
        card.add_css_class("leaving");
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(LEAVE, move || {
            if let Some(this) = weak.upgrade() {
                this.discard(&card);
            }
        });
    }

    fn drop_popup(&self, id: u32) {
        if let Some(card) = self.take_popup(id) {
            self.discard(&card);
        }
    }

    fn discard(&self, card: &gtk::Widget) {
        if card.parent().as_ref() == Some(self.stack.upcast_ref()) {
            self.stack.remove(card);
        }
        // Others may still be on their way out.
        if self.stack.first_child().is_none() {
            self.window.set_visible(false);
        }
    }

    /// The list shows them as well, once it is open.
    pub fn close_popups(&self) {
        let ids: Vec<u32> = self.popups.borrow().iter().map(|(id, _)| *id).collect();
        ids.into_iter().for_each(|id| self.drop_popup(id));
    }

    fn remove(self: &Rc<Self>, id: u32, reason: Reason) {
        self.close_popup(id);
        let known = {
            let mut notes = self.notes.borrow_mut();
            let before = notes.len();
            notes.retain(|n| n.id != id);
            notes.len() != before
        };
        if known {
            self.signal("NotificationClosed", &(id, reason as u32).to_variant());
            self.fill();
        }
    }

    fn signal(&self, name: &str, values: &glib::Variant) {
        if let Some(Err(err)) = self.connection.get().map(|c| c.emit_signal(None, PATH, NAME, name, Some(values))) {
            eprintln!("could not answer a program: {err}");
        }
    }

    fn act(self: &Rc<Self>, note: &Note, key: &str) {
        if let Some(file) = &note.opens {
            let opened = gio::AppInfo::launch_default_for_uri(&file.uri(), gio::AppLaunchContext::NONE);
            if let Err(err) = opened {
                eprintln!("could not open {}: {err}", file.uri());
            }
        } else if note.actions.iter().any(|(k, _)| k == key) {
            self.signal("ActionInvoked", &(note.id, key).to_variant());
        }
        self.remove(note.id, Reason::Dismissed);
    }

    fn fill(self: &Rc<Self>) {
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        let notes = self.notes.borrow();
        if notes.is_empty() {
            self.list.append(&gtk::Label::builder().label("No new notifications").css_classes(["no-notes"]).build());
        }
        for note in notes.iter() {
            self.list.append(&self.card(note, false));
        }
    }

    fn card(self: &Rc<Self>, note: &Note, popup: bool) -> gtk::Widget {
        let line = |text: &str, class: &str, lines: i32| {
            gtk::Label::builder()
                .label(text)
                .xalign(0.0)
                .hexpand(true)
                .wrap(true)
                .wrap_mode(pango::WrapMode::WordChar)
                .lines(lines)
                .ellipsize(pango::EllipsizeMode::End)
                .max_width_chars(1)
                .css_classes([class])
                .build()
        };
        let header = gtk::Box::builder().spacing(8).build();
        let small = note.icon.clone().unwrap_or_else(|| gio::ThemedIcon::new("dialog-information").upcast());
        header.append(&gtk::Image::builder().gicon(&small).pixel_size(16).build());
        header.append(&line(&note.app, "note-app", 1));
        header.append(&gtk::Label::builder().label(&note.time).css_classes(["below"]).build());
        let close = gtk::Button::builder().child(&Glyph::new(CLOSE, 12).area).css_classes(["note-close"]).build();
        let (weak, id) = (Rc::downgrade(self), note.id);
        close.connect_clicked(move |_| {
            let Some(this) = weak.upgrade() else { return };
            // The button goes away with its card, so its click has to end first.
            glib::idle_add_local_once(move || if popup { this.close_popup(id) } else { this.remove(id, Reason::Dismissed) });
        });
        header.append(&close);

        let texts = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).hexpand(true).build();
        texts.append(&line(&note.title, "note-title", 2));
        if !note.body.is_empty() {
            let body = line("", "below", if popup { 4 } else { 6 });
            // Programs may send markup, or plain text that only looks like it.
            match pango::parse_markup(&note.body, '\0') {
                Ok(_) => body.set_markup(&note.body),
                Err(_) => body.set_text(&note.body),
            }
            texts.append(&body);
        }
        let content = gtk::Box::builder().spacing(12).build();
        let wide = note.picture.as_ref().filter(|p| p.width() > 200);
        if let Some(picture) = note.picture.as_ref().filter(|_| wide.is_none()) {
            content.append(&gtk::Image::builder().paintable(picture).pixel_size(48).valign(gtk::Align::Start).build());
        }
        content.append(&texts);

        let card = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).css_classes(["note"]).build();
        if popup {
            card.add_css_class("popup");
            card.set_width_request(360);
        }
        card.append(&header);
        card.append(&content);
        if let Some(picture) = wide {
            let picture = gtk::Picture::builder().paintable(picture).can_shrink(true).content_fit(gtk::ContentFit::Contain).build();
            // An overlay does not ask for room, or the card would grow as large as the picture.
            let frame = gtk::Overlay::builder().child(&gtk::Box::builder().height_request(170).build()).build();
            frame.add_overlay(&picture);
            card.append(&frame);
        }
        let buttons = gtk::Box::builder().spacing(6).homogeneous(true).build();
        for (key, label) in note.actions.iter().filter(|(key, label)| key != "default" && !label.is_empty()) {
            let text = gtk::Label::builder().label(label).ellipsize(pango::EllipsizeMode::End).build();
            let button = gtk::Button::builder().child(&text).css_classes(["note-action"]).build();
            let (weak, note, key) = (Rc::downgrade(self), note.clone(), key.clone());
            button.connect_clicked(move |_| {
                let Some(this) = weak.upgrade() else { return };
                let (note, key) = (note.clone(), key.clone());
                glib::idle_add_local_once(move || this.act(&note, &key));
            });
            buttons.append(&button);
        }
        if buttons.first_child().is_some() {
            card.append(&buttons);
        }
        let click = gtk::GestureClick::new();
        let (weak, note) = (Rc::downgrade(self), note.clone());
        click.connect_released(move |_, _, _, _| {
            let Some(this) = weak.upgrade() else { return };
            let note = note.clone();
            glib::idle_add_local_once(move || this.act(&note, "default"));
        });
        card.add_controller(click);
        card.upcast()
    }
}

/// An icon from a name, a path or a file address.
pub fn icon(name: &str) -> Option<gio::Icon> {
    if name.is_empty() {
        None
    } else if name.starts_with("file://") {
        Some(gio::FileIcon::new(&gio::File::for_uri(name)).upcast())
    } else if name.starts_with('/') {
        Some(gio::FileIcon::new(&gio::File::for_path(name)).upcast())
    } else {
        Some(gio::ThemedIcon::new(name).upcast())
    }
}

/// The picture a program sends along: width, height, bytes per line, transparency, bits, channels, pixels.
fn picture(value: &glib::Variant) -> Option<gdk::Texture> {
    let (width, height, stride, alpha, bits, channels, pixels) = value.get::<(i32, i32, i32, bool, i32, i32, Vec<u8>)>()?;
    let needed = i64::from(stride) * (i64::from(height) - 1) + i64::from(width) * i64::from(channels);
    let sane = width > 0 && height > 0 && bits == 8 && channels == if alpha { 4 } else { 3 } && stride >= width * channels;
    if !sane || (pixels.len() as i64) < needed {
        return None;
    }
    let format = if alpha { gdk::MemoryFormat::R8g8b8a8 } else { gdk::MemoryFormat::R8g8b8 };
    Some(gdk::MemoryTexture::new(width, height, format, &glib::Bytes::from_owned(pixels), stride as usize).upcast())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broken_pictures_are_refused() {
        let send = |w: i32, h: i32, stride: i32, len: usize| (w, h, stride, true, 8, 4, vec![0_u8; len]).to_variant();
        assert!(picture(&send(2, 2, 8, 16)).is_some());
        assert!(picture(&send(2, 2, 8, 15)).is_none());
        assert!(picture(&send(-1, 2, 8, 16)).is_none());
        assert!(picture(&send(4, 2, 8, 16)).is_none());
        assert!(picture(&"text".to_variant()).is_none());
    }

    #[test]
    fn the_interface_can_be_read() {
        assert!(gio::DBusNodeInfo::for_xml(INTERFACE).is_ok());
    }
}
