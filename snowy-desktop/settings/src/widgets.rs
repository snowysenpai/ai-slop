//! Cards, rows, switches and the other pieces the pages are made of.

use std::cell::Cell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, gdk_pixbuf, gio, glib, pango, Align, Orientation};

use snowy_ui::theme::{self, THEMES};
use snowy_ui::glyph::{Glyph, CHEVRON_RIGHT, DOWN, PERSON, UP};

use crate::ui::{Ui, View};

pub fn label(text: &str, class: &str) -> gtk::Label {
    let label = gtk::Label::builder().label(text).xalign(0.0).wrap(true).wrap_mode(pango::WrapMode::WordChar).build();
    if !class.is_empty() {
        label.add_css_class(class);
    }
    label
}

/// Text beside a control, which stays on one line.
pub fn note(text: &str, class: &str) -> gtk::Label {
    gtk::Label::builder().label(text).css_classes([class]).build()
}

pub fn clear(area: &gtk::Box) {
    while let Some(child) = area.first_child() {
        area.remove(&child);
    }
}

pub fn column(spacing: i32) -> gtk::Box {
    gtk::Box::new(Orientation::Vertical, spacing)
}

pub fn button(text: &str, class: &str, action: impl Fn(&gtk::Button) + 'static) -> gtk::Button {
    let button = gtk::Button::builder().label(text).css_classes([class]).valign(Align::Center).build();
    button.connect_clicked(action);
    button
}

/// A small button with an icon only.
pub fn icon_button(glyph: &'static str, tip: &str, action: impl Fn(&gtk::Button) + 'static) -> gtk::Button {
    let button = gtk::Button::builder().child(&Glyph::new(glyph, 16).area).css_classes(["flat"]).valign(Align::Center).build();
    button.set_tooltip_text(Some(tip));
    button.connect_clicked(action);
    button
}

/// Icon, title and explanation on the left, controls on the right.
#[derive(Clone)]
pub struct Row {
    pub area: gtk::Box,
    pub title: gtk::Label,
    pub about: gtk::Label,
}

impl Row {
    pub fn new(glyph: Option<&'static str>, title: &str, about: &str) -> Self {
        let icon = glyph.map(|glyph| Glyph::new(glyph, 20).area.upcast());
        Self::with_icon(icon, title, about)
    }

    pub fn with_icon(icon: Option<gtk::Widget>, title: &str, about: &str) -> Self {
        let area = gtk::Box::builder().css_classes(["row"]).build();
        if let Some(icon) = icon {
            icon.add_css_class("icon");
            icon.set_valign(Align::Center);
            area.append(&icon);
        }
        let texts = gtk::Box::builder().orientation(Orientation::Vertical).hexpand(true).valign(Align::Center).build();
        let row = Self { area, title: label(title, "name"), about: label(about, "small") };
        texts.append(&row.title);
        texts.append(&row.about);
        row.about.set_visible(!about.is_empty());
        row.area.append(&texts);
        row
    }

    pub fn with(self, control: &impl IsA<gtk::Widget>) -> Self {
        control.set_valign(Align::Center);
        self.area.append(control);
        self
    }

    /// Stands alone, instead of inside an expander.
    pub fn card(self) -> Self {
        self.area.add_css_class("card");
        self
    }

    pub fn set_about(&self, text: &str) {
        self.about.set_label(text);
        self.about.set_visible(!text.is_empty());
    }

    pub fn add_to(&self, view: &View) {
        view.add(&self.area);
    }

    pub fn append_to(&self, area: &gtk::Box) {
        area.append(&self.area);
    }
}

/// A card that leads somewhere.
pub fn link(row: Row, action: impl Fn() + 'static) -> gtk::Button {
    let row = row.with(&Glyph::new(CHEVRON_RIGHT, 16).area);
    let button = gtk::Button::builder().child(&row.area).css_classes(["card", "link"]).build();
    button.connect_clicked(move |_| action());
    button
}

/// A card that opens to show more rows.
pub struct Expander {
    pub area: gtk::Box,
    rows: gtk::Box,
}

impl Expander {
    pub fn new(row: Row, open: bool) -> Self {
        let arrow = Glyph::new(if open { UP } else { DOWN }, 16);
        let row = row.with(&arrow.area);
        let toggle = gtk::Button::builder().child(&row.area).css_classes(["link", "head"]).build();
        let rows = column(0);
        let reveal = gtk::Revealer::builder().child(&rows).reveal_child(open).transition_duration(120).build();
        let area = gtk::Box::builder().orientation(Orientation::Vertical).css_classes(["card", "expander"]).build();
        area.append(&toggle);
        area.append(&reveal);
        toggle.connect_clicked(move |_| {
            let open = !reveal.reveals_child();
            reveal.set_reveal_child(open);
            arrow.set(if open { UP } else { DOWN });
        });
        Self { area, rows }
    }

    pub fn add(&self, widget: &impl IsA<gtk::Widget>) {
        widget.add_css_class("sub");
        self.rows.append(widget);
    }

    pub fn add_to(&self, view: &View) {
        view.add(&self.area);
    }
}

/// A switch with "On" or "Off" beside it.
#[derive(Clone)]
pub struct Toggle {
    pub area: gtk::Box,
    switch: gtk::Switch,
    silent: Rc<Cell<bool>>,
}

impl Toggle {
    /// The action hears only the user, not `set`.
    pub fn new(on: bool, action: impl Fn(&Toggle, bool) + 'static) -> Self {
        let text = note("", "state");
        let switch = gtk::Switch::builder().valign(Align::Center).active(on).build();
        let area = gtk::Box::new(Orientation::Horizontal, 12);
        area.append(&text);
        area.append(&switch);
        let name = |on| if on { "On" } else { "Off" };
        text.set_label(name(on));
        let toggle = Self { area, switch, silent: Rc::default() };
        let (area, silent) = (toggle.area.downgrade(), toggle.silent.clone());
        toggle.switch.connect_active_notify(move |switch| {
            text.set_label(name(switch.is_active()));
            if let (false, Some(area)) = (silent.get(), area.upgrade()) {
                action(&Toggle { area, switch: switch.clone(), silent: silent.clone() }, switch.is_active());
            }
        });
        toggle
    }

    pub fn set(&self, on: bool) {
        self.silent.set(true);
        self.switch.set_active(on);
        self.silent.set(false);
    }
}

/// A list to choose one of. The action hears only the user.
pub fn combo<T: AsRef<str>>(names: &[T], chosen: Option<usize>, action: impl Fn(usize) + 'static) -> gtk::DropDown {
    let names: Vec<&str> = names.iter().map(AsRef::as_ref).collect();
    let combo = gtk::DropDown::from_strings(&names);
    combo.set_valign(Align::Center);
    combo.set_selected(chosen.map_or(gtk::INVALID_LIST_POSITION, |index| index as u32));
    combo.connect_selected_notify(move |combo| {
        if combo.selected() != gtk::INVALID_LIST_POSITION {
            action(combo.selected() as usize);
        }
    });
    combo
}

/// A slider that reports where the user puts it, at most every 40 ms, and its value as a number beside it.
pub fn slider(min: f64, value: f64, action: impl Fn(f64) + 'static) -> (gtk::Box, gtk::Scale) {
    let number = gtk::Label::builder().width_chars(4).xalign(1.0).label(format!("{value:.0}")).build();
    let scale = gtk::Scale::with_range(Orientation::Horizontal, min, 100.0, 1.0);
    scale.set_size_request(260, -1);
    scale.set_value(value);
    let shown = number.clone();
    scale.connect_value_changed(move |scale| shown.set_label(&format!("{:.0}", scale.value())));
    let (action, waiting) = (Rc::new(action), Rc::new(Cell::new(false)));
    scale.connect_change_value(move |scale, _, _| {
        if !waiting.replace(true) {
            let (scale, action, waiting) = (scale.clone(), action.clone(), waiting.clone());
            glib::timeout_add_local_once(std::time::Duration::from_millis(40), move || {
                waiting.set(false);
                action(scale.value());
            });
        }
        glib::Propagation::Proceed
    });
    let area = gtk::Box::new(Orientation::Horizontal, 8);
    area.append(&number);
    area.append(&scale);
    (area, scale)
}

/// Names and values below each other, with a button that copies them all.
pub fn details(values: &[(&str, String)]) -> gtk::Box {
    let grid = gtk::Grid::builder().column_spacing(24).row_spacing(8).hexpand(true).build();
    let shown: Vec<_> = values.iter().filter(|(_, value)| !value.is_empty()).collect();
    for (line, (name, value)) in shown.iter().enumerate() {
        let name = gtk::Label::builder().label(*name).xalign(0.0).css_classes(["name"]).width_request(190).build();
        name.set_valign(Align::Start);
        // Not wrapped: GTK would reserve the height the text needs in one narrow column.
        let value = gtk::Label::builder().label(value).xalign(0.0).ellipsize(pango::EllipsizeMode::End).css_classes(["value"]).build();
        value.set_selectable(true);
        // Otherwise the first value is selected as soon as the page opens.
        value.set_focusable(false);
        value.set_hexpand(true);
        grid.attach(&name, 0, line as i32, 1, 1);
        grid.attach(&value, 1, line as i32, 1, 1);
    }
    let text: String = shown.iter().map(|(name, value)| format!("{name}: {}\n", value.replace('\n', ", "))).collect();
    let copy = button("Copy", "normal", move |button| {
        button.clipboard().set_text(&text);
        button.set_label("Copied");
        let button = button.clone();
        glib::timeout_add_local_once(std::time::Duration::from_secs(2), move || button.set_label("Copy"));
    });
    copy.set_valign(Align::Start);
    let area = gtk::Box::builder().css_classes(["details"]).build();
    area.append(&grid);
    area.append(&copy);
    area
}

/// The user's picture in a circle, or a drawn person.
#[derive(Clone)]
pub struct Avatar {
    pub area: gtk::Overlay,
    picture: gtk::Picture,
}

impl Avatar {
    pub fn new(size: i32) -> Self {
        let person = gtk::Box::builder().css_classes(["avatar"]).build();
        let glyph = Glyph::new(PERSON, size * 3 / 4).area;
        glyph.set_hexpand(true);
        person.append(&glyph);
        person.set_size_request(size, size);
        let picture = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).css_classes(["round"]).build();
        picture.set_overflow(gtk::Overflow::Hidden);
        let area = gtk::Overlay::builder().child(&person).halign(Align::Start).valign(Align::Center).build();
        area.add_overlay(&picture);
        // The drawing inside wants all the room, the circle must not.
        area.set_hexpand(false);
        Self { area, picture }
    }

    pub async fn show(&self, path: &str) {
        // Without a readable picture the drawn person stays.
        if let Ok(texture) = texture(path.into(), 200).await {
            self.picture.set_paintable(Some(&texture));
        }
    }
}

/// Reads a picture at no more than the given size, away from the window's own thread.
pub async fn texture(path: String, size: i32) -> Result<gdk::Texture, String> {
    let read = move || {
        let picture = gdk_pixbuf::Pixbuf::from_file_at_scale(&path, size, size, true);
        picture.map(|p| gdk::Texture::for_pixbuf(&p.apply_embedded_orientation().unwrap_or(p))).map_err(|err| err.message().to_owned())
    };
    gio::spawn_blocking(read).await.unwrap_or_else(|_| Err("The picture could not be read.".into()))
}

/// A picture cut to a fixed size; on its own it would ask for the size of the file.
pub fn framed(picture: &gtk::Picture, width: i32, height: i32) -> gtk::Overlay {
    let frame = gtk::Box::builder().width_request(width).height_request(height).build();
    let area = gtk::Overlay::builder().child(&frame).build();
    picture.set_content_fit(gtk::ContentFit::Cover);
    area.add_overlay(picture);
    area
}

/// A small desktop: the wallpaper, the taskbar and a window in the accent colour.
pub fn preview(view: &View, width: i32) -> gtk::Box {
    let area = gtk::Box::builder().css_classes(["preview"]).halign(Align::Start).valign(Align::Center).build();
    area.set_overflow(gtk::Overflow::Hidden);
    let picture = gtk::Picture::new();
    picture.add_css_class(&theme::class(crate::store::string("theme").as_deref()));
    let overlay = framed(&picture, width, width * 9 / 16);
    let window = gtk::Box::builder().orientation(Orientation::Vertical).css_classes(["small-window"]).build();
    window.set_halign(Align::End);
    window.set_valign(Align::Center);
    window.set_margin_end(width / 14);
    window.set_size_request(width * 2 / 5, width * 7 / 20);
    let knob = gtk::Box::builder().css_classes(["small-button"]).halign(Align::End).valign(Align::End).vexpand(true).build();
    if width > 200 {
        let lines = column(8);
        lines.set_margin_top(10);
        for part in [10, 10, 10, 6] {
            let line = gtk::Box::builder().css_classes(["small-line"]).halign(Align::Start).margin_start(10).build();
            line.set_size_request((width * 2 / 5 - 20) * part / 10, 1);
            lines.append(&line);
        }
        window.append(&lines);
    }
    window.append(&knob);
    overlay.add_overlay(&window);
    let bar = gtk::Box::builder().css_classes(["small-bar"]).valign(Align::End).build();
    overlay.add_overlay(&bar);
    area.append(&overlay);
    if let Some(path) = crate::store::string("wallpaper") {
        view.spawn(async move {
            // The page says what is wrong with the file.
            if let Ok(texture) = texture(path, 600).await {
                picture.set_paintable(Some(&texture));
            }
        });
    }
    area
}

/// Pictures of the themes, three beside each other. A click uses one, and shows the page again.
pub fn themes(view: &View, page: &'static str) -> gtk::Grid {
    let grid = gtk::Grid::builder().column_spacing(8).row_spacing(8).halign(Align::Start).build();
    let current = crate::store::string("wallpaper").is_none().then(|| crate::store::string("theme").unwrap_or_else(|| THEMES[0].id.into()));
    for (index, theme) in THEMES.iter().enumerate() {
        let back = gtk::Box::builder().width_request(112).height_request(90).css_classes(["theme"]).build();
        back.add_css_class(&theme::class(Some(theme.id)));
        let inside = gtk::Overlay::builder().child(&back).build();
        let window = gtk::Box::builder().css_classes(["theme-window"]).halign(Align::End).valign(Align::End).build();
        window.set_size_request(42, 42);
        let knob = gtk::DrawingArea::builder().content_width(22).content_height(8).hexpand(true).vexpand(true).build();
        knob.set_halign(Align::Center);
        knob.set_valign(Align::End);
        knob.set_margin_bottom(8);
        let color = gdk::RGBA::parse(theme.accent).unwrap_or(gdk::RGBA::WHITE);
        knob.set_draw_func(move |_, cr, _, _| {
            cr.set_source_rgb(color.red().into(), color.green().into(), color.blue().into());
            // A failed drawing leaves the button out.
            cr.paint().ok();
        });
        window.append(&knob);
        inside.add_overlay(&window);
        let choice = gtk::Button::builder().child(&inside).css_classes(["swatch"]).tooltip_text(theme.name).build();
        if current.as_deref() == Some(theme.id) {
            choice.add_css_class("on");
        }
        let ui = Rc::downgrade(&view.ui);
        choice.connect_clicked(move |_| {
            let Some(ui) = ui.upgrade() else { return };
            if ui.save("theme", Some(theme.id.into())) && ui.save("wallpaper", None) && ui.save("accent", Some(theme.accent.into())) {
                ui.show_accent();
                ui.reload(page);
            }
        });
        grid.attach(&choice, index as i32 % 3, index as i32 / 3, 1, 1);
    }
    grid
}

/// Asks before something that cannot be taken back.
pub fn confirm(ui: &Ui, question: &str, about: &str, yes: &str, action: impl Fn() + 'static) {
    let content = column(0);
    content.append(&label(about, ""));
    dialog(&ui.window, question, &content, yes, move |_| {
        action();
        true
    });
}

/// A window with a title, content, and two buttons. The action returns whether to close it.
pub fn dialog(
    parent: &gtk::ApplicationWindow, title: &str, content: &gtk::Box, yes: &str, action: impl Fn(&gtk::Window) -> bool + 'static,
) -> gtk::Window {
    question(parent, title, content, yes, "Cancel", action)
}

/// The same, with other words for no.
pub fn question(
    parent: &gtk::ApplicationWindow, title: &str, content: &gtk::Box, yes: &str, no: &str,
    action: impl Fn(&gtk::Window) -> bool + 'static,
) -> gtk::Window {
    let window = gtk::Window::builder()
        .transient_for(parent)
        .modal(true)
        .decorated(false)
        .resizable(false)
        .title(title)
        .default_width(420)
        .css_classes(["dialog"])
        .build();
    let top = gtk::Box::builder().orientation(Orientation::Vertical).css_classes(["dialog-top"]).build();
    top.append(&label(title, "dialog-title"));
    top.append(content);
    let buttons = gtk::Box::builder().css_classes(["dialog-buttons"]).homogeneous(true).spacing(8).build();
    let weak = window.downgrade();
    let accept = button(yes, "accent", move |_| {
        if let Some(window) = weak.upgrade() {
            if action(&window) {
                window.destroy();
            }
        }
    });
    let weak = window.downgrade();
    let cancel = button(no, "normal", move |_| {
        if let Some(window) = weak.upgrade() {
            window.destroy();
        }
    });
    buttons.append(&accept);
    buttons.append(&cancel);
    let all = column(0);
    all.append(&top);
    all.append(&buttons);
    window.set_child(Some(&all));
    window.set_default_widget(Some(&accept));
    close_on_escape(&window);
    window.present();
    window
}

/// Asks for a file on this PC. `None` means the user closed the dialog.
pub async fn choose_file(ui: &Ui, title: &str, filter: &gtk::FileFilter) -> Result<Option<String>, String> {
    let dialog = gtk::FileDialog::builder().title(title).default_filter(filter).build();
    match dialog.open_future(Some(&ui.window)).await {
        Ok(file) => {
            let path = file.path().ok_or("Only files on this PC can be used.")?;
            Ok(Some(path.to_str().ok_or("The name of this file cannot be used.")?.to_owned()))
        }
        Err(err) if err.matches(gtk::DialogError::Dismissed) || err.matches(gtk::DialogError::Cancelled) => Ok(None),
        Err(err) => Err(format!("The file dialog did not open: {}", err.message())),
    }
}

pub fn pictures_only() -> gtk::FileFilter {
    let filter = gtk::FileFilter::new();
    filter.set_name(Some("Pictures"));
    filter.add_pixbuf_formats();
    filter
}

pub fn close_on_escape(window: &gtk::Window) {
    let keys = gtk::EventControllerKey::new();
    let weak = window.downgrade();
    keys.connect_key_pressed(move |_, key, _, _| {
        if let (gdk::Key::Escape, Some(window)) = (key, weak.upgrade()) {
            window.destroy();
        }
        glib::Propagation::Proceed
    });
    window.add_controller(keys);
}

/// Centres a widget and keeps it from getting too wide.
pub fn clamp(child: &impl IsA<gtk::Widget>, width: i32) -> gtk::Box {
    let area = gtk::Box::builder().css_classes(["clamp"]).build();
    let layout: Clamp = glib::Object::new();
    layout.imp().0.set(width);
    area.append(child);
    area.set_layout_manager(Some(layout));
    area
}

glib::wrapper! {
    pub struct Clamp(ObjectSubclass<layout::Clamp>) @extends gtk::LayoutManager;
}

mod layout {
    use super::*;

    #[derive(Default)]
    pub struct Clamp(pub Cell<i32>);

    #[glib::object_subclass]
    impl ObjectSubclass for Clamp {
        const NAME: &'static str = "SnowySettingsClamp";
        type Type = super::Clamp;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for Clamp {}

    impl LayoutManagerImpl for Clamp {
        fn request_mode(&self, _: &gtk::Widget) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, widget: &gtk::Widget, orientation: Orientation, size: i32) -> (i32, i32, i32, i32) {
            let Some(child) = widget.first_child() else { return (0, 0, -1, -1) };
            if orientation == Orientation::Horizontal {
                let (min, natural, ..) = child.measure(orientation, -1);
                (min, natural.max(min), -1, -1)
            } else {
                let (min, natural, ..) = child.measure(orientation, if size < 0 { -1 } else { size.min(self.0.get()) });
                (min, natural, -1, -1)
            }
        }

        fn allocate(&self, widget: &gtk::Widget, width: i32, height: i32, _: i32) {
            let Some(child) = widget.first_child() else { return };
            let inner = width.min(self.0.get()).max(child.measure(Orientation::Horizontal, -1).0);
            child.size_allocate(&gtk::Allocation::new((width - inner) / 2, 0, inner, height), -1);
        }
    }
}
