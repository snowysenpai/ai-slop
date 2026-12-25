//! The small sign above the taskbar after a special key: touchpad, keyboard light, fan mode. Helpers written for KDE ask
//! Plasma for such a sign, so the shell answers to that name, and tells of the touchpad the way Plasma does.

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gio, glib, Align};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use snowy_ui::glyph::{Glyph, KEYBOARD, LOCK, SUN, TOUCHPAD, UNLOCK};

const NAME: &str = "org.kde.plasmashell";
const PATH: &str = "/org/kde/osdService";
const SERVICE: &str = "org.kde.osdService";
const INTERFACE: &str = r#"<node><interface name="org.kde.osdService">
  <method name="showText"><arg type="s" direction="in"/><arg type="s" direction="in"/></method>
  <method name="keyboardBrightnessChanged"><arg type="i" direction="in"/></method>
  <signal name="osdText"><arg type="s"/><arg type="s"/></signal>
</interface></node>"#;
const SHOWN: Duration = Duration::from_millis(1800);

pub struct Osd {
    window: gtk::Window,
    content: gtk::Box,
    hiding: RefCell<Option<glib::SourceId>>,
    connection: OnceCell<gio::DBusConnection>,
}

impl Osd {
    /// `touchpad_off` is told as soon as someone can hear it.
    pub fn start(app: &gtk::Application, touchpad_off: bool) -> Rc<Self> {
        let window = gtk::Window::builder().application(app).css_classes(["flyout"]).build();
        window.init_layer_shell();
        window.set_namespace(Some("osd"));
        window.set_layer(Layer::Overlay);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_anchor(Edge::Bottom, true);
        window.set_margin(Edge::Bottom, 12);
        let content = gtk::Box::builder().spacing(12).css_classes(["osd"]).build();
        window.set_child(Some(&content));
        window.connect_realize(|window| {
            // Clicks go to what is behind it.
            if let Some(surface) = window.surface() {
                surface.set_input_region(&gtk::cairo::Region::create());
            }
        });
        let this = Rc::new(Self { window, content, hiding: RefCell::default(), connection: OnceCell::new() });
        this.serve(touchpad_off);
        this
    }

    fn serve(self: &Rc<Self>, touchpad_off: bool) {
        let weak = Rc::downgrade(self);
        // Lives as long as the shell. A real Plasma may have the name instead.
        gio::bus_own_name(
            gio::BusType::Session,
            NAME,
            gio::BusNameOwnerFlags::ALLOW_REPLACEMENT | gio::BusNameOwnerFlags::DO_NOT_QUEUE,
            move |connection, _| {
                let Some(this) = weak.upgrade() else { return };
                let interface = gio::DBusNodeInfo::for_xml(INTERFACE).ok().and_then(|n| n.lookup_interface(SERVICE));
                let Some(interface) = interface else { return };
                let weak = weak.clone();
                let registered = connection
                    .register_object(PATH, &interface)
                    .method_call(move |_, _, _, _, method, args, call| {
                        if let Some(this) = weak.upgrade() {
                            this.answer(method, &args);
                        }
                        call.return_value(None);
                    })
                    .build();
                match registered {
                    Ok(_) => drop(this.connection.set(connection)),
                    Err(err) => eprintln!("could not show signs of other programs: {err}"),
                }
                if touchpad_off {
                    this.tell_touchpad(false);
                }
            },
            |_, _| {},
            |_, name| eprintln!("another program answers to {name}, so it shows the signs of special keys"),
        );
    }

    fn answer(self: &Rc<Self>, method: &str, args: &glib::Variant) {
        if method == "keyboardBrightnessChanged" {
            let percent = args.child_value(0).get::<i32>().unwrap_or_default().clamp(0, 100);
            let level = gtk::LevelBar::builder().max_value(100.0).value(percent.into()).valign(Align::Center).hexpand(true).build();
            level.set_size_request(150, -1);
            self.show(&Glyph::new(SUN, 18).area, &level);
        } else {
            let text = |index| args.child_value(index).get::<String>().unwrap_or_default();
            let (icon, words) = (text(0), text(1));
            let picture: gtk::Widget = match icon.as_str() {
                "object-locked" => Glyph::new(LOCK, 18).area.upcast(),
                "object-unlocked" => Glyph::new(UNLOCK, 18).area.upcast(),
                name => gtk::Image::builder().icon_name(name).pixel_size(20).build().upcast(),
            };
            self.show(&picture, &gtk::Label::new(Some(&words)));
        }
    }

    fn show(self: &Rc<Self>, picture: &impl IsA<gtk::Widget>, content: &impl IsA<gtk::Widget>) {
        while let Some(child) = self.content.first_child() {
            self.content.remove(&child);
        }
        self.content.append(picture);
        self.content.append(content);
        self.window.set_default_size(-1, -1);
        self.window.set_visible(true);
        let weak = Rc::downgrade(self);
        let hide = glib::timeout_add_local_once(SHOWN, move || {
            if let Some(this) = weak.upgrade() {
                this.hiding.take();
                this.window.set_visible(false);
            }
        });
        if let Some(old) = self.hiding.replace(Some(hide)) {
            old.remove();
        }
    }

    pub fn show_touchpad(self: &Rc<Self>, on: bool) {
        self.show(&Glyph::new(TOUCHPAD, 18).area, &gtk::Label::new(Some(if on { "Touchpad on" } else { "Touchpad off" })));
        self.tell_touchpad(on);
    }

    pub fn show_layout(self: &Rc<Self>, name: &str) {
        self.show(&Glyph::new(KEYBOARD, 18).area, &gtk::Label::new(Some(name)));
    }

    /// The helper that lights the lamp on the touchpad listens for this.
    pub fn tell_touchpad(&self, on: bool) {
        let Some(connection) = self.connection.get() else { return };
        let words = (if on { "input-touchpad-on" } else { "input-touchpad-off" }, "").to_variant();
        if let Err(err) = connection.emit_signal(None, PATH, SERVICE, "osdText", Some(&words)) {
            eprintln!("could not tell of the touchpad: {err}");
        }
    }
}

/// Shows on every screen for a moment which number it has in Settings.
pub fn identify(app: &gtk::Application, numbers: &[String]) {
    for (screen, _) in crate::desktop::screens() {
        let number = numbers.iter().position(|name| screen.connector().as_deref() == Some(name));
        let Some(number) = number else { continue };
        let window = gtk::Window::builder().application(app).css_classes(["flyout"]).build();
        window.init_layer_shell();
        window.set_namespace(Some("identify"));
        window.set_monitor(Some(&screen));
        window.set_layer(Layer::Overlay);
        window.set_keyboard_mode(KeyboardMode::None);
        for edge in [Edge::Bottom, Edge::Left] {
            window.set_anchor(edge, true);
            window.set_margin(edge, 24);
        }
        window.set_child(Some(&gtk::Label::builder().label((number + 1).to_string()).css_classes(["osd", "number"]).build()));
        window.present();
        glib::timeout_add_seconds_local_once(3, move || window.destroy());
    }
}
