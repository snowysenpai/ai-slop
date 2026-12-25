//! Panels that open above the taskbar and close with Escape or a click elsewhere.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, glib};
use crate::glass::Glass;
use snowy_ui::glyph::Glyph;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

type Hook = Rc<RefCell<Vec<Box<dyn Fn()>>>>;

pub struct Flyout {
    window: gtk::Window,
    opening: Hook,
    /// What gets the keyboard when the panel opens.
    focus: Option<gtk::Widget>,
    glass: Rc<Glass>,
    /// Being drawn for the first time, where nobody sees it.
    warming: Rc<Cell<bool>>,
}

impl Flyout {
    pub fn new(app: &gtk::Application, name: &str, panel: &impl IsA<gtk::Widget>, focus: Option<&gtk::Entry>) -> Self {
        Self::with_parts(app, name, panel, &[panel.upcast_ref()], focus)
    }

    /// The same for a panel that consists of several with a gap between them.
    pub fn with_parts(
        app: &gtk::Application, name: &str, panel: &impl IsA<gtk::Widget>, parts: &[&gtk::Widget], focus: Option<&gtk::Entry>,
    ) -> Self {
        let window = gtk::Window::builder().application(app).css_classes(["flyout"]).build();
        window.init_layer_shell();
        window.set_namespace(Some(name));
        window.set_layer(Layer::Overlay);
        window.set_keyboard_mode(KeyboardMode::Exclusive);
        // Covers everything but the taskbar, to notice clicks beside the panel.
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            window.set_anchor(edge, true);
        }
        let behind = gtk::Box::builder().hexpand(true).vexpand(true).build();
        let root = gtk::Overlay::builder().child(&behind).build();
        root.add_overlay(panel);
        window.set_child(Some(&root));

        let click = gtk::GestureClick::builder().button(0).build();
        click.connect_pressed(glib::clone!(
            #[weak]
            window,
            move |_, _, _, _| window.set_visible(false)
        ));
        behind.add_controller(click);
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(
            #[weak]
            window,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, _| {
                if key == gdk::Key::Escape {
                    window.set_visible(false);
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            }
        ));
        window.add_controller(keys);
        let glass = Glass::new(name, &window, parts.iter().map(|part| ((*part).clone(), 8.0)).collect());
        Self { glass, warming: Rc::default(), window, opening: Rc::default(), focus: focus.map(|e| e.clone().upcast()) }
    }

    /// Runs something every time the panel is about to be shown.
    pub fn on_open(&self, hook: impl Fn() + 'static) {
        self.opening.borrow_mut().push(Box::new(hook));
    }

    /// Whether what is behind the panel shines through.
    pub fn set_glass(&self, on: bool) {
        self.glass.set(on.then_some(true));
        if on {
            self.window.add_css_class("glass");
        } else {
            self.window.remove_css_class("glass");
        }
    }

    /// Runs something whenever the panel has opened or closed.
    pub fn on_change(&self, hook: impl Fn() + 'static) {
        self.window.connect_visible_notify(move |_| hook());
    }

    pub fn is_open(&self) -> bool {
        self.window.is_visible() && !self.warming.get()
    }

    pub fn is_on(&self, screen: Option<&gdk::Monitor>) -> bool {
        let own = self.window.monitor().or_else(|| WidgetExt::display(&self.window).monitor_at_surface(&self.window.surface()?));
        screen.is_none() || own.as_ref() == screen
    }

    /// Without a screen, the compositor takes the one in use.
    pub fn open(&self, screen: Option<&gdk::Monitor>) {
        self.cool();
        self.window.set_monitor(screen);
        self.opening.borrow().iter().for_each(|hook| hook());
        self.window.present();
        // Showing the window again would otherwise focus its first button.
        if let Some(widget) = &self.focus {
            widget.grab_focus();
        }
    }

    /// Draws the panel once without showing it. The first time takes long: every icon is loaded and every style worked out.
    pub fn warm(self: &Rc<Self>) {
        if self.window.is_visible() {
            return;
        }
        self.warming.set(true);
        self.window.set_opacity(0.0);
        self.window.set_keyboard_mode(KeyboardMode::None);
        self.window.present();
        if let Some(surface) = self.window.surface() {
            surface.set_input_region(&gtk::cairo::Region::create());
        }
        let flyout = self.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(600), move || flyout.cool());
    }

    fn cool(&self) {
        if self.warming.replace(false) {
            self.window.set_visible(false);
            // Takes clicks again, on a screen of any size.
            if let Some(surface) = self.window.surface() {
                let all = gtk::cairo::RectangleInt::new(0, 0, 32767, 32767);
                surface.set_input_region(&gtk::cairo::Region::create_rectangle(&all));
            }
            self.window.set_opacity(1.0);
            self.window.set_keyboard_mode(KeyboardMode::Exclusive);
        }
    }

    pub fn close(&self) {
        self.window.set_visible(false);
    }
}

pub type Entries = Vec<(String, Box<dyn Fn()>)>;

/// A small menu above a widget; it disappears for good once closed. An entry without a label is a line.
pub fn menu(parent: &impl IsA<gtk::Widget>, entries: Entries) {
    menu_at(parent, None, entries);
}

/// The same with its corner at a point of the widget.
pub fn menu_at(parent: &impl IsA<gtk::Widget>, at: Option<(f64, f64)>, entries: Entries) {
    let popover = build_menu(parent, entries.into_iter().map(|(label, action)| (None, label, action)));
    if let Some((x, y)) = at {
        popover.set_position(gtk::PositionType::Bottom);
        popover.set_halign(gtk::Align::Start);
        popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    }
    popover.popup();
}

/// A menu with icons over a widget, in line with a point of it.
pub fn menu_over(parent: &impl IsA<gtk::Widget>, x: f64, entries: Vec<(&'static str, &str, Box<dyn Fn()>)>) {
    let entries = entries.into_iter().map(|(icon, label, action)| (Some(icon), label.to_owned(), action));
    let popover = build_menu(parent, entries);
    popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, 0, 1, 1)));
    popover.popup();
}

fn build_menu(
    parent: &impl IsA<gtk::Widget>, entries: impl Iterator<Item = (Option<&'static str>, String, Box<dyn Fn()>)>,
) -> gtk::Popover {
    let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let popover = gtk::Popover::builder().child(&list).has_arrow(false).css_classes(["menu"]).build();
    popover.set_position(gtk::PositionType::Top);
    popover.set_parent(parent);
    for (icon, label, action) in entries {
        if label.is_empty() {
            list.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            continue;
        }
        let text = gtk::Label::builder().label(label).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(40);
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        if let Some(icon) = icon {
            line.append(&Glyph::new(icon, 16).area);
        }
        line.append(&text.build());
        let button = gtk::Button::builder().child(&line).build();
        button.connect_clicked(glib::clone!(
            #[weak]
            popover,
            move |_| {
                popover.popdown();
                action();
            }
        ));
        list.append(&button);
    }
    popover.connect_closed(|popover| {
        let popover = popover.clone();
        // GTK still uses it while this signal runs.
        glib::idle_add_local_once(move || popover.unparent());
    });
    popover
}

/// Calls back on a right click, instead of whatever a left click does.
pub fn on_right_click(widget: &impl IsA<gtk::Widget>, action: impl Fn() + 'static) {
    on_right_click_at(widget, move |_| action());
}

/// The same, told how far from the left the click was.
pub fn on_right_click_at(widget: &impl IsA<gtk::Widget>, action: impl Fn(f64) + 'static) {
    let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
    click.connect_pressed(move |gesture, _, x, _| {
        gesture.set_state(gtk::EventSequenceState::Claimed);
        action(x);
    });
    widget.add_controller(click);
}
