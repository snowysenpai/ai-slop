//! Menus that open at a button or at the pointer.

use std::cell::RefCell;

use gtk::prelude::*;
use gtk::{gdk, glib, pango};
use snowy_ui::glyph::Glyph;

use crate::glyphs::{duo, CHECK};

pub enum Row {
    Line,
    Entry { icon: &'static str, label: String, keys: &'static str, enabled: bool, action: Box<dyn Fn()> },
    /// Small buttons beside each other: both parts of the icon, the name, and if it can be used.
    Icons(Vec<(&'static str, &'static str, &'static str, bool, Box<dyn Fn()>)>),
}

pub fn entry(icon: &'static str, label: impl Into<String>, keys: &'static str, action: impl Fn() + 'static) -> Row {
    Row::Entry { icon, label: label.into(), keys, enabled: true, action: Box::new(action) }
}

/// An entry with a tick when it is chosen.
pub fn choice(label: &str, chosen: bool, action: impl Fn() + 'static) -> Row {
    entry(if chosen { CHECK } else { "" }, label, "", action)
}

impl Row {
    pub fn enable(mut self, on: bool) -> Self {
        if let Self::Entry { enabled, .. } = &mut self {
            *enabled = on;
        }
        self
    }
}

thread_local! {
    static OPEN: RefCell<glib::WeakRef<gtk::Popover>> = RefCell::default();
}

/// Closes the menu that is open, if there is one.
pub fn close() {
    // Closing runs code that may come back here.
    let open = OPEN.with_borrow(|open| open.upgrade());
    if let Some(popover) = open.filter(|popover| popover.is_visible()) {
        popover.popdown();
    }
}

/// Opens a menu below a widget, or at a point in it.
pub fn open(parent: &impl IsA<gtk::Widget>, at: Option<(f64, f64)>, rows: Vec<Row>) {
    let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let popover = gtk::Popover::builder().child(&list).has_arrow(false).css_classes(["menu"]).halign(gtk::Align::Start).build();
    popover.set_position(gtk::PositionType::Bottom);
    popover.set_parent(parent);
    if let Some((x, y)) = at {
        popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    }
    let connect = |button: &gtk::Button, action: Box<dyn Fn()>| {
        button.connect_clicked(glib::clone!(
            #[weak]
            popover,
            move |_| {
                popover.popdown();
                action();
            }
        ));
    };
    for row in rows {
        match row {
            Row::Line => list.append(&gtk::Separator::new(gtk::Orientation::Horizontal)),
            Row::Entry { icon, label, keys, enabled, action } => {
                let content = gtk::Box::new(gtk::Orientation::Horizontal, 12);
                content.append(&Glyph::new(icon, 16).area);
                let text = gtk::Label::builder().label(label).xalign(0.0).hexpand(true).ellipsize(pango::EllipsizeMode::End).max_width_chars(40);
                content.append(&text.build());
                content.append(&gtk::Label::builder().label(keys).css_classes(["keys"]).build());
                let button = gtk::Button::builder().child(&content).sensitive(enabled).build();
                connect(&button, action);
                list.append(&button);
            }
            Row::Icons(icons) => {
                let line = gtk::Box::builder().css_classes(["icons"]).homogeneous(true).build();
                for (white, blue, name, enabled, action) in icons {
                    let button = gtk::Button::builder().child(&duo(white, blue, 16)).sensitive(enabled).tooltip_text(name).build();
                    connect(&button, action);
                    line.append(&button);
                }
                list.append(&line);
            }
        }
    }
    popover.connect_closed(|popover| {
        let popover = popover.clone();
        // GTK still uses it while this signal runs.
        glib::idle_add_local_once(move || popover.unparent());
    });
    // GTK does not show a second one beside it, and then takes the window for one with a menu open.
    close();
    OPEN.with_borrow(|open| open.set(Some(&popover)));
    popover.popup();
}
