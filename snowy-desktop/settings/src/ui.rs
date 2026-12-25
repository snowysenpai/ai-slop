//! The window: title bar with search, navigation, and one page at a time.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, glib, Align, Orientation};

use snowy_ui::glyph::{Glyph, CHEVRON_RIGHT, CLOSE, LEFT, SEARCH};

use crate::pages::{self, Page};
use crate::store;
use crate::widgets::{self, clamp, label};

/// Widest content, as in the pictures.
const WIDTH: i32 = 1000;
pub const ACCENT: &str = "#4cc2ff";

pub struct Ui {
    pub window: gtk::ApplicationWindow,
    place: gtk::Box,
    navigation: Vec<(&'static str, gtk::Button)>,
    back: gtk::Button,
    history: RefCell<Vec<&'static Page>>,
    view: RefCell<Option<Rc<View>>>,
    accent: gtk::CssProvider,
    /// Picture and name at the top of the navigation.
    pub avatar: widgets::Avatar,
    pub name: gtk::Label,
}

/// An open page.
pub struct View {
    pub ui: Rc<Ui>,
    pub page: &'static Page,
    pub body: gtk::Box,
    alert: gtk::Box,
    closers: RefCell<Vec<Box<dyn FnOnce()>>>,
    closed: Cell<bool>,
}

impl Ui {
    pub fn new(app: &gtk::Application) -> Rc<Self> {
        prefer_dark();
        let window = gtk::ApplicationWindow::builder()
            .application(app)
            .title("Settings")
            .decorated(false)
            .default_width(1200)
            .default_height(800)
            .css_classes(["settings"])
            .build();
        window.set_size_request(760, 480);
        let back = gtk::Button::builder().child(&Glyph::new(LEFT, 16).area).css_classes(["back"]).tooltip_text("Back").build();
        let place = gtk::Box::builder().hexpand(true).vexpand(true).build();
        let avatar = widgets::Avatar::new(60);
        let name = label(&glib::real_name().to_string_lossy(), "strong");

        let side = gtk::Box::builder().orientation(Orientation::Vertical).css_classes(["navigation"]).hexpand(false).build();
        let who = gtk::Button::builder().css_classes(["who"]).build();
        let texts = gtk::Box::builder().orientation(Orientation::Vertical).valign(Align::Center).build();
        texts.append(&name);
        texts.append(&label("Local account", "small"));
        let inside = gtk::Box::new(Orientation::Horizontal, 12);
        inside.append(&avatar.area);
        inside.append(&texts);
        who.set_child(Some(&inside));
        side.append(&who);
        let navigation: Vec<_> = pages::PAGES
            .iter()
            .filter(|page| page.parent.is_none())
            .map(|page| {
                let inside = gtk::Box::new(Orientation::Horizontal, 0);
                inside.append(&gtk::Box::builder().css_classes(["mark"]).valign(Align::Center).build());
                inside.append(&crate::glyphs::color(page.id, 20));
                inside.append(&label(page.title, "name"));
                let button = gtk::Button::builder().child(&inside).css_classes(["place"]).build();
                side.append(&button);
                (page.id, button)
            })
            .collect();

        let accent = gtk::CssProvider::new();
        if let Some(display) = gdk::Display::default() {
            gtk::style_context_add_provider_for_display(&display, &accent, gtk::STYLE_PROVIDER_PRIORITY_USER + 5);
        }
        let ui = Rc::new(Self {
            window: window.clone(),
            place: place.clone(),
            navigation,
            back,
            history: RefCell::default(),
            view: RefCell::default(),
            accent,
            avatar,
            name,
        });
        ui.show_accent();
        for (id, button) in &ui.navigation {
            ui.open_on_click(button, id);
        }
        ui.open_on_click(&who, "accounts");
        ui.back.connect_clicked(glib::clone!(#[weak] ui, move |_| ui.go_back()));

        let left = gtk::Box::builder().css_classes(["title-left"]).build();
        left.append(&ui.back);
        left.append(&gtk::Label::builder().label("Settings").css_classes(["app-name"]).build());
        let bar = gtk::CenterBox::builder().css_classes(["title-bar"]).build();
        bar.set_start_widget(Some(&left));
        bar.set_center_widget(Some(&search(&ui)));
        bar.set_end_widget(Some(&snowy_ui::window_buttons(&window)));
        let main = gtk::Box::new(Orientation::Horizontal, 0);
        main.append(&side);
        main.append(&place);
        let all = gtk::Box::new(Orientation::Vertical, 0);
        all.append(&gtk::WindowHandle::builder().child(&bar).build());
        all.append(&main);
        window.set_child(Some(&all));
        resize_edges(&window);

        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(#[weak] ui, #[upgrade_or] glib::Propagation::Proceed, move |_, key, _, state| {
            if key == gdk::Key::Left && state.contains(gdk::ModifierType::ALT_MASK) {
                ui.go_back();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        }));
        window.add_controller(keys);
        // Ends what the page has running, such as a search for Bluetooth devices.
        window.connect_close_request(glib::clone!(#[weak] ui, #[upgrade_or] glib::Propagation::Proceed, move |_| {
            ui.close_view();
            glib::Propagation::Proceed
        }));
        crate::pages::accounts::show_user(&ui);
        ui
    }

    pub fn is_empty(&self) -> bool {
        self.view.borrow().is_none()
    }

    pub fn open_on_click(self: &Rc<Self>, button: &gtk::Button, id: &'static str) {
        button.connect_clicked(glib::clone!(#[weak(rename_to = ui)] self, move |_| ui.open(id)));
    }

    pub fn open(self: &Rc<Self>, id: &str) {
        let Some(page) = pages::PAGES.iter().find(|page| page.id == id) else { return };
        if self.history.borrow().last().map(|last| last.id) != Some(page.id) {
            self.history.borrow_mut().push(page);
        }
        self.show(page);
    }

    /// Builds the open page again, after something it shows has changed.
    pub fn reload(self: &Rc<Self>, id: &str) {
        let page = self.view.borrow().as_ref().map(|view| view.page).filter(|page| page.id == id);
        if let Some(page) = page {
            self.show(page);
        }
    }

    fn go_back(self: &Rc<Self>) {
        let page = {
            let mut history = self.history.borrow_mut();
            if history.len() < 2 {
                return;
            }
            history.pop();
            history.last().copied()
        };
        if let Some(page) = page {
            self.show(page);
        }
    }

    fn close_view(&self) {
        if let Some(view) = self.view.take() {
            view.close();
        }
        while let Some(child) = self.place.first_child() {
            self.place.remove(&child);
        }
    }

    fn show(self: &Rc<Self>, page: &'static Page) {
        self.close_view();
        self.back.set_sensitive(self.history.borrow().len() > 1);
        let section = page.line().first().map_or(page.id, |top| top.id);
        for (id, button) in &self.navigation {
            button.set_css_classes(if *id == section { &["place", "on"] } else { &["place"] });
        }

        let title = gtk::Box::builder().css_classes(["title"]).build();
        let line = page.line();
        for (index, step) in line.iter().enumerate() {
            if index + 1 == line.len() {
                title.append(&label(step.title, "here"));
            } else {
                let button = gtk::Button::builder().label(step.title).css_classes(["crumb"]).build();
                self.open_on_click(&button, step.id);
                title.append(&button);
                title.append(&Glyph::with_width(CHEVRON_RIGHT, 20, 1.4).area);
            }
        }
        let body = gtk::Box::builder().orientation(Orientation::Vertical).css_classes(["page"]).build();
        let alert = gtk::Box::builder().css_classes(["alert"]).visible(false).build();
        let top = gtk::Box::new(Orientation::Vertical, 0);
        top.append(&title);
        top.append(&alert);
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&clamp(&body, WIDTH))
            .build();
        let all = gtk::Box::builder().orientation(Orientation::Vertical).hexpand(true).build();
        all.append(&clamp(&top, WIDTH));
        all.append(&scroll);
        self.place.append(&all);

        let view = Rc::new(View { ui: self.clone(), page, body, alert, closers: RefCell::default(), closed: Cell::new(false) });
        self.view.replace(Some(view.clone()));
        (page.build)(&view);
        // Not the search box, which GTK would choose.
        if let Some((_, button)) = self.navigation.iter().find(|(id, _)| *id == section) {
            button.grab_focus();
        }
    }

    /// Shows an error above the page that is open now.
    pub fn show_error(&self, text: &str) {
        eprintln!("{text}");
        if let Some(view) = self.view.borrow().as_ref() {
            view.show_error(text);
        }
    }

    /// Carries out something the user asked for. It goes on when the page is left, and a failure is shown.
    pub fn act(self: &Rc<Self>, work: impl Future<Output = Result<(), String>> + 'static) {
        let ui = self.clone();
        glib::spawn_future_local(async move {
            if let Err(err) = work.await {
                ui.show_error(&err);
            }
        });
    }

    /// Saves one key for the taskbar and the desktop, and returns whether that worked.
    pub fn save(&self, key: &str, value: Option<serde_json::Value>) -> bool {
        let done = store::write(key, value);
        if let Err(err) = &done {
            self.show_error(err);
        }
        done.is_ok()
    }

    /// Uses the chosen colour here too.
    pub fn show_accent(&self) {
        let accent = store::string("accent").filter(|text| gdk::RGBA::parse(text).is_ok()).unwrap_or_else(|| ACCENT.into());
        self.accent.load_from_string(&format!("@define-color accent {accent}; @define-color on_accent {};", text_on(&accent)));
    }
}

/// For the parts of GTK that the style does not cover. Its name changed in GTK 4.20.
fn prefer_dark() {
    let Some(settings) = gtk::Settings::default() else { return };
    let new = settings.find_property("gtk-interface-color-scheme").and_then(|p| glib::EnumClass::with_type(p.value_type()));
    match new.and_then(|class| class.to_value_by_nick("dark")) {
        Some(dark) => settings.set_property_from_value("gtk-interface-color-scheme", &dark),
        None => settings.set_gtk_application_prefer_dark_theme(true),
    }
}

/// Black or white, whichever can be read on a colour.
fn text_on(color: &str) -> &'static str {
    let bright = gdk::RGBA::parse(color).map_or(1.0, |c| 0.299 * c.red() + 0.587 * c.green() + 0.114 * c.blue());
    if bright > 0.5 { "#000" } else { "#fff" }
}

impl View {
    pub fn add(&self, widget: &impl IsA<gtk::Widget>) {
        self.body.append(widget);
    }

    pub fn heading(&self, text: &str) -> gtk::Label {
        let heading = label(text, "heading");
        self.add(&heading);
        heading
    }

    /// Reads something for the page; stops when the page is left.
    pub fn spawn(&self, work: impl Future<Output = ()> + 'static) {
        if self.closed.get() {
            return;
        }
        let task = glib::spawn_future_local(work);
        self.on_close(move || task.abort());
    }

    pub fn on_close(&self, action: impl FnOnce() + 'static) {
        if self.closed.get() {
            action();
        } else {
            self.closers.borrow_mut().push(Box::new(action));
        }
    }

    pub fn show_error(&self, text: &str) {
        while let Some(child) = self.alert.first_child() {
            self.alert.remove(&child);
        }
        let text = label(text, "");
        text.set_hexpand(true);
        text.set_selectable(true);
        let close = gtk::Button::builder().child(&Glyph::new(CLOSE, 14).area).css_classes(["flat"]).tooltip_text("Close").build();
        let alert = self.alert.downgrade();
        close.connect_clicked(move |_| {
            if let Some(alert) = alert.upgrade() {
                alert.set_visible(false);
            }
        });
        self.alert.append(&Glyph::new(crate::glyphs::WARNING, 16).area);
        self.alert.append(&text);
        self.alert.append(&close);
        self.alert.set_visible(true);
    }

    fn close(&self) {
        self.closed.set(true);
        for closer in self.closers.take() {
            closer();
        }
        // Buttons hold this view; without them it can be freed.
        widgets::clear(&self.body);
    }
}

fn search(ui: &Rc<Ui>) -> gtk::Box {
    let entry = gtk::Text::builder().placeholder_text("Find a setting").hexpand(true).build();
    let area = gtk::Box::builder().css_classes(["search"]).valign(Align::Center).hexpand(false).build();
    area.append(&Glyph::new(SEARCH, 16).area);
    area.append(&entry);
    let results = gtk::Box::new(Orientation::Vertical, 0);
    let popover = gtk::Popover::builder().child(&results).has_arrow(false).autohide(false).css_classes(["menu", "found"]).build();
    popover.set_parent(&area);
    let first: Rc<Cell<Option<&'static str>>> = Rc::default();

    entry.connect_changed(glib::clone!(#[weak] ui, #[strong] first, #[weak] popover, #[weak] results, move |entry| {
        widgets::clear(&results);
        let found = pages::search(&entry.text());
        first.set(found.first().map(|(_, page)| page.id));
        for (index, (text, page)) in found.iter().enumerate() {
            let inside = gtk::Box::new(Orientation::Horizontal, 12);
            inside.append(&Glyph::new(page.glyph, 16).area);
            let texts = gtk::Box::new(Orientation::Vertical, 0);
            texts.append(&label(text, ""));
            if *text != page.title {
                texts.append(&label(page.title, "small"));
            }
            inside.append(&texts);
            let button = gtk::Button::builder().child(&inside).focusable(false).build();
            if index == 0 {
                button.add_css_class("first");
            }
            let id = page.id;
            button.connect_clicked(glib::clone!(#[weak] ui, #[weak] entry, move |_| {
                entry.set_text("");
                ui.open(id);
            }));
            results.append(&button);
        }
        if found.is_empty() && !entry.text().trim().is_empty() {
            results.append(&label("No results", "nothing"));
        }
        if results.first_child().is_some() { popover.popup() } else { popover.popdown() }
    }));
    entry.connect_activate(glib::clone!(#[weak] ui, move |entry| {
        if let Some(id) = first.get() {
            entry.set_text("");
            ui.open(id);
        }
    }));
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(glib::clone!(#[weak] entry, #[upgrade_or] glib::Propagation::Proceed, move |_, key, _, _| {
        if key == gdk::Key::Escape {
            entry.set_text("");
        }
        glib::Propagation::Proceed
    }));
    entry.add_controller(keys);
    let focus = gtk::EventControllerFocus::new();
    focus.connect_leave(glib::clone!(#[weak] popover, move |_| popover.popdown()));
    entry.add_controller(focus);
    area
}

/// A window without a frame has no borders to pull, so the outermost pixels take their place.
fn resize_edges(window: &gtk::ApplicationWindow) {
    const BORDER: f64 = 5.0;
    let edge = |window: &gtk::ApplicationWindow, x: f64, y: f64| {
        use gdk::SurfaceEdge::*;
        if window.is_maximized() || window.is_fullscreen() {
            return None;
        }
        let (left, right) = (x < BORDER, x >= f64::from(window.width()) - BORDER);
        let (top, bottom) = (y < BORDER, y >= f64::from(window.height()) - BORDER);
        Some(match (left, right, top, bottom) {
            (true, _, true, _) => (NorthWest, "nw-resize"),
            (_, true, true, _) => (NorthEast, "ne-resize"),
            (true, _, _, true) => (SouthWest, "sw-resize"),
            (_, true, _, true) => (SouthEast, "se-resize"),
            (true, ..) => (West, "w-resize"),
            (_, true, ..) => (East, "e-resize"),
            (_, _, true, _) => (North, "n-resize"),
            (_, _, _, true) => (South, "s-resize"),
            _ => return None,
        })
    };
    let motion = gtk::EventControllerMotion::new();
    motion.set_propagation_phase(gtk::PropagationPhase::Capture);
    motion.connect_motion(glib::clone!(#[weak] window, move |_, x, y| {
        window.set_cursor_from_name(edge(&window, x, y).map(|(_, cursor)| cursor));
    }));
    window.add_controller(motion);
    let press = gtk::GestureClick::builder().propagation_phase(gtk::PropagationPhase::Capture).button(1).build();
    press.connect_pressed(glib::clone!(#[weak] window, move |press, _, x, y| {
        let Some((edge, _)) = edge(&window, x, y) else { return };
        let Some(toplevel) = window.surface().and_downcast::<gdk::Toplevel>() else { return };
        press.set_state(gtk::EventSequenceState::Claimed);
        toplevel.begin_resize(edge, press.device().as_ref(), 1, x, y, press.current_event_time());
    }));
    window.add_controller(press);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accent_text_can_be_read() {
        assert_eq!(text_on(ACCENT), "#000");
        assert_eq!(text_on("#0063b1"), "#fff");
    }
}
