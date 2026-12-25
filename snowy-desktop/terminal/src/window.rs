//! The window: tabs in the title bar, the menu beside them, and everything the keyboard can do.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use snowy_ui::glyph::{Glyph, CLOSE, DOWN, GEAR, PLUS, UP};
use vte::prelude::*;

use crate::config::{Config, Profile};
use crate::tab::{confirm, dialog, Tab};
use crate::{glyphs, settings};

thread_local! {
    static CONFIG: RefCell<Config> = RefCell::new(Config::load());
    static WINDOWS: RefCell<Vec<Rc<Window>>> = const { RefCell::new(Vec::new()) };
}

pub fn config() -> Config {
    CONFIG.with_borrow(Clone::clone)
}

/// Saves the settings and shows them in every window.
pub fn set_config(new: Config) -> Result<(), String> {
    let new = new.checked();
    new.save()?;
    CONFIG.replace(new.clone());
    for window in WINDOWS.with_borrow(Clone::clone) {
        window.tabs.borrow().iter().filter_map(|t| t.session.as_ref()).for_each(|s| s.apply(&new));
        window.size_tabs();
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Action {
    NewTab,
    NewTabWith(usize),
    NewWindow,
    Duplicate,
    CloseTab,
    CloseOthers,
    Step(isize),
    Show(usize),
    Copy,
    Paste,
    SelectAll,
    Find,
    Zoom(i32),
    FullScreen,
    Settings,
    Palette,
    Clear,
    About,
}

/// What the palette and the page with shortcuts list.
pub const ACTIONS: [(&str, &str, Action); 18] = [
    ("New tab", "Ctrl+Shift+T", Action::NewTab),
    ("New window", "Ctrl+Shift+N", Action::NewWindow),
    ("Duplicate tab", "Ctrl+Shift+D", Action::Duplicate),
    ("Close tab", "Ctrl+Shift+W", Action::CloseTab),
    ("Close all other tabs", "", Action::CloseOthers),
    ("Next tab", "Ctrl+Tab", Action::Step(1)),
    ("Previous tab", "Ctrl+Shift+Tab", Action::Step(-1)),
    ("Copy text", "Ctrl+Shift+C", Action::Copy),
    ("Paste", "Ctrl+Shift+V", Action::Paste),
    ("Select all text", "Ctrl+Shift+A", Action::SelectAll),
    ("Find", "Ctrl+Shift+F", Action::Find),
    ("Increase font size", "Ctrl++", Action::Zoom(1)),
    ("Decrease font size", "Ctrl+-", Action::Zoom(-1)),
    ("Reset font size", "Ctrl+0", Action::Zoom(0)),
    ("Toggle fullscreen", "F11", Action::FullScreen),
    ("Clear buffer", "", Action::Clear),
    ("Open settings", "Ctrl+,", Action::Settings),
    ("About", "", Action::About),
];

/// The number on a key of the top row, whatever Shift or the keyboard layout make of it.
fn digit(code: u32) -> Option<usize> {
    (10..=18).contains(&code).then(|| code as usize - 10)
}

fn action_for(key: gdk::Key, code: u32, mods: gdk::ModifierType) -> Option<Action> {
    use gdk::Key;
    let (ctrl, shift, alt) = (
        mods.contains(gdk::ModifierType::CONTROL_MASK),
        mods.contains(gdk::ModifierType::SHIFT_MASK),
        mods.contains(gdk::ModifierType::ALT_MASK),
    );
    Some(match (ctrl, shift, alt, key.to_lower()) {
        (true, true, false, _) if digit(code).is_some() => Action::NewTabWith(digit(code)?),
        (true, false, true, _) if digit(code).is_some() => Action::Show(digit(code)?),
        (true, true, false, Key::t) => Action::NewTab,
        (true, true, false, Key::n) => Action::NewWindow,
        (true, true, false, Key::d) => Action::Duplicate,
        (true, true, false, Key::w) => Action::CloseTab,
        (true, true, false, Key::c) | (true, false, false, Key::Insert) => Action::Copy,
        (true, _, false, Key::v) | (false, true, false, Key::Insert) => Action::Paste,
        (true, true, false, Key::a) => Action::SelectAll,
        (true, true, false, Key::f) => Action::Find,
        (true, true, false, Key::p) => Action::Palette,
        (true, false, false, Key::comma) => Action::Settings,
        (true, _, false, Key::Tab | Key::ISO_Left_Tab) => Action::Step(if shift { -1 } else { 1 }),
        (true, _, false, Key::plus | Key::equal | Key::KP_Add) => Action::Zoom(1),
        (true, false, false, Key::minus | Key::KP_Subtract) => Action::Zoom(-1),
        (true, false, false, Key::_0 | Key::KP_0) => Action::Zoom(0),
        (false, false, false, Key::F11) | (false, false, true, Key::Return) => Action::FullScreen,
        _ => return None,
    })
}

pub struct Window {
    pub window: gtk::Window,
    app: gtk::Application,
    strip: gtk::Box,
    pages: gtk::Stack,
    pub tabs: RefCell<Vec<Rc<Tab>>>,
    current: Cell<usize>,
    menu_button: gtk::Button,
    find: gtk::Box,
    find_entry: gtk::Entry,
    /// The user agreed to close all tabs.
    closing: Cell<bool>,
}

impl Window {
    /// Opens a window with one tab.
    pub fn open(app: &gtk::Application, profile: Option<Profile>, directory: Option<String>) -> Rc<Self> {
        let strip = gtk::Box::builder().css_classes(["tabs"]).build();
        let plus = gtk::Button::builder().child(&Glyph::new(PLUS, 16).area).css_classes(["plus"]).focusable(false).build();
        plus.set_tooltip_text(Some("New Tab"));
        let menu_button = gtk::Button::builder().child(&Glyph::new(DOWN, 12).area).css_classes(["plus", "arrow"]).focusable(false).build();
        let split = gtk::Box::builder().css_classes(["split"]).valign(gtk::Align::Center).build();
        split.append(&plus);
        split.append(&menu_button);
        let title = gtk::Box::builder().css_classes(["title"]).build();
        title.append(&strip);
        title.append(&split);
        title.append(&gtk::WindowHandle::builder().hexpand(true).build());

        let pages = gtk::Stack::builder().hhomogeneous(false).vhomogeneous(false).build();
        let find_entry = gtk::Entry::builder().placeholder_text("Find").width_chars(26).build();
        let find = gtk::Box::builder().css_classes(["find"]).halign(gtk::Align::End).valign(gtk::Align::Start).visible(false).build();
        find.append(&find_entry);
        let layers = gtk::Overlay::builder().child(&pages).build();
        layers.add_overlay(&find);

        let window = gtk::Window::builder().application(app).title("Terminal").css_classes(["main"]).child(&layers).build();
        title.append(&snowy_ui::window_buttons(&window));
        window.set_titlebar(Some(&title));

        let this = Rc::new(Self {
            window,
            app: app.clone(),
            strip,
            pages,
            tabs: RefCell::default(),
            current: Cell::new(0),
            menu_button,
            find,
            find_entry,
            closing: Cell::new(false),
        });
        this.on_click(&plus, |w| w.act(Action::NewTab));
        this.on_click(&this.menu_button.clone(), Self::open_menu);
        this.connect_find();
        this.connect_window();
        WINDOWS.with_borrow_mut(|all| all.push(this.clone()));
        let config = config();
        this.add_terminal(profile.unwrap_or_else(|| config.profiles[config.default_profile].clone()), directory);
        this.window.present();
        this
    }

    fn on_click(self: &Rc<Self>, button: &gtk::Button, action: impl Fn(&Rc<Self>) + 'static) {
        let weak = Rc::downgrade(self);
        button.connect_clicked(move |_| {
            if let Some(window) = weak.upgrade() {
                action(&window);
            }
        });
    }

    fn connect_window(self: &Rc<Self>) {
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, code, mods| {
            let handled = weak.upgrade().is_some_and(|w| w.key(key, code, mods));
            if handled { glib::Propagation::Stop } else { glib::Propagation::Proceed }
        });
        self.window.add_controller(keys);
        let weak = Rc::downgrade(self);
        self.window.connect_close_request(move |_| {
            let Some(this) = weak.upgrade() else { return glib::Propagation::Proceed };
            let count = this.tabs.borrow().len();
            if count > 1 && !this.closing.get() && config().warn_before_closing {
                let weak = weak.clone();
                confirm(&this.window, "Do you want to close all tabs?", &format!("{count} tabs are open."), "Close all", move || {
                    if let Some(this) = weak.upgrade() {
                        this.closing.set(true);
                        this.window.close();
                    }
                });
                return glib::Propagation::Stop;
            }
            WINDOWS.with_borrow_mut(|all| all.retain(|w| !Rc::ptr_eq(w, &this)));
            glib::Propagation::Proceed
        });
        let weak = Rc::downgrade(self);
        self.window.connect_default_width_notify(move |_| {
            if let Some(this) = weak.upgrade() {
                this.size_tabs();
            }
        });
    }

    fn tab(&self) -> Option<Rc<Tab>> {
        self.tabs.borrow().get(self.current.get()).cloned()
    }

    /// Returns whether the key was for the window rather than the program in the terminal.
    fn key(self: &Rc<Self>, key: gdk::Key, code: u32, mods: gdk::ModifierType) -> bool {
        let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
        let session = self.tab().and_then(|t| t.session.clone());
        // In the search field and in the settings, copying and pasting is about their own text.
        let in_terminal = session.as_ref().is_some_and(|s| s.terminal.has_focus());
        if let Some(session) = session.filter(|_| in_terminal) {
            if session.ended.get() {
                match key.to_lower() {
                    gdk::Key::Return | gdk::Key::KP_Enter => session.restart(),
                    gdk::Key::d if ctrl => self.act(Action::CloseTab),
                    _ => return action_for(key, code, mods).map(|a| self.act(a)).is_some(),
                }
                return true;
            }
            // Ctrl+C copies marked text, and otherwise interrupts the program as ever.
            if ctrl && key == gdk::Key::c && session.terminal.has_selection() {
                self.act(Action::Copy);
                return true;
            }
        }
        match action_for(key, code, mods) {
            Some(Action::Copy | Action::Paste | Action::SelectAll) if !in_terminal => false,
            Some(action) => {
                self.act(action);
                true
            }
            None => false,
        }
    }

    pub fn act(self: &Rc<Self>, action: Action) {
        let session = self.tab().and_then(|t| t.session.clone());
        let config = config();
        match (action, session) {
            (Action::NewTab, _) => self.add_terminal(config.profiles[config.default_profile].clone(), None),
            (Action::NewTabWith(index), _) => {
                if let Some(profile) = config.profiles.get(index) {
                    self.add_terminal(profile.clone(), None);
                }
            }
            (Action::NewWindow, _) => drop(Self::open(&self.app, None, None)),
            (Action::Duplicate, Some(session)) => {
                // Shells that report where they are get that folder, others the one they began in.
                let here = session.terminal.current_directory_uri().and_then(|uri| gio::File::for_uri(&uri).path());
                let here = here.map_or_else(|| session.directory.clone(), |p| p.to_string_lossy().into_owned());
                self.add_terminal(session.profile.clone(), Some(here));
            }
            (Action::CloseTab, _) => {
                if let Some(tab) = self.tab() {
                    self.close_tab(&tab);
                }
            }
            (Action::CloseOthers, _) => {
                let (current, tabs) = (self.tab(), self.tabs.borrow().clone());
                tabs.iter().filter(|t| current.as_ref().is_some_and(|c| !Rc::ptr_eq(c, t))).for_each(|t| self.close_tab(t));
            }
            (Action::Step(step), _) => {
                let count = self.tabs.borrow().len().max(1) as isize;
                self.show((self.current.get() as isize + step).rem_euclid(count) as usize);
            }
            (Action::Show(index), _) => self.show(index),
            (Action::Copy, Some(session)) => {
                if session.terminal.has_selection() {
                    session.terminal.copy_clipboard_format(vte::Format::Text);
                    session.terminal.unselect_all();
                }
            }
            (Action::Paste, Some(session)) => self.paste(&session.terminal),
            (Action::SelectAll, Some(session)) => session.terminal.select_all(),
            (Action::Find, Some(_)) => {
                self.find.set_visible(true);
                self.find_entry.grab_focus();
            }
            (Action::Zoom(step), Some(session)) => session.zoom(step.into()),
            (Action::Clear, Some(session)) => session.terminal.reset(false, true),
            (Action::FullScreen, _) => self.window.set_fullscreened(!self.window.is_fullscreen()),
            (Action::Settings, _) => self.show_settings(),
            (Action::Palette, _) => self.open_palette(),
            (Action::About, _) => self.about(),
            // The rest is about a terminal, and the settings are open.
            (_, None) => {}
        }
    }

    fn paste(self: &Rc<Self>, terminal: &vte::Terminal) {
        let (weak, terminal) = (Rc::downgrade(self), terminal.clone());
        glib::spawn_future_local(async move {
            // An error means that the clipboard holds no text.
            let Ok(Some(text)) = terminal.clipboard().read_text_future().await else { return };
            let Some(this) = weak.upgrade() else { return };
            let text = text.trim_end_matches(['\r', '\n']).to_owned();
            let lines = text.lines().count();
            if lines > 1 && config().warn_before_pasting_lines {
                let about = format!(
                    "You are about to paste {lines} lines. If you paste them into your shell, commands in them may run at once. Do you \
                     want to continue?"
                );
                let target = terminal.clone();
                confirm(&this.window, "Warning", &about, "Paste anyway", move || {
                    target.paste_text(&text);
                    target.grab_focus();
                });
            } else {
                terminal.paste_text(&text);
            }
        });
    }

    fn add_terminal(self: &Rc<Self>, profile: Profile, directory: Option<String>) {
        let config = config();
        let tab = Tab::terminal(&config, profile, directory);
        self.add(&tab);
        let Some(session) = &tab.session else { return };
        let (weak, target) = (Rc::downgrade(self), Rc::downgrade(&tab));
        session.terminal.connect_window_title_changed(move |terminal| {
            let (Some(this), Some(tab)) = (weak.upgrade(), target.upgrade()) else { return };
            let title = terminal.window_title().filter(|t| !t.trim().is_empty());
            let name = tab.session.as_ref().map(|s| s.profile.name.clone()).unwrap_or_default();
            tab.label.set_label(&title.map_or(name, Into::into));
            this.show_title();
        });
        let (weak, target) = (Rc::downgrade(self), Rc::downgrade(&tab));
        session.terminal.connect_child_exited(move |_, status| {
            let (weak, target) = (weak.clone(), target.clone());
            // The terminal is still busy with its own part of this.
            glib::idle_add_local_once(move || {
                let (Some(this), Some(tab)) = (weak.upgrade(), target.upgrade()) else { return };
                match &tab.session {
                    Some(session) if status != 0 => session.ended_with(status),
                    _ => this.close_tab(&tab),
                }
            });
        });
        session.terminal.connect_selection_changed(|terminal| {
            if terminal.has_selection() && CONFIG.with_borrow(|c| c.copy_on_select) {
                terminal.copy_clipboard_format(vte::Format::Text);
            }
        });
        let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).propagation_phase(gtk::PropagationPhase::Capture).build();
        let (weak, target) = (Rc::downgrade(self), session.terminal.downgrade());
        click.connect_pressed(move |click, _, _, _| {
            let (Some(this), Some(terminal)) = (weak.upgrade(), target.upgrade()) else { return };
            click.set_state(gtk::EventSequenceState::Claimed);
            this.act(if terminal.has_selection() { Action::Copy } else { Action::Paste });
        });
        session.terminal.add_controller(click);
        let click = gtk::GestureClick::builder().button(gdk::BUTTON_PRIMARY).propagation_phase(gtk::PropagationPhase::Capture).build();
        let target = session.terminal.downgrade();
        click.connect_released(move |click, _, x, y| {
            let Some(terminal) = target.upgrade() else { return };
            let link = terminal.check_hyperlink_at(x, y);
            if let Some(link) = link.filter(|_| click.current_event_state().contains(gdk::ModifierType::CONTROL_MASK)) {
                if link.starts_with("https://") || link.starts_with("http://") {
                    gtk::UriLauncher::new(&link).launch(gtk::Window::NONE, gio::Cancellable::NONE, |_| {});
                }
            }
        });
        session.terminal.add_controller(click);
        session.start();
    }

    fn add(self: &Rc<Self>, tab: &Rc<Tab>) {
        let count = self.tabs.borrow().len();
        let index = if config().new_tab_after_current && count > 0 { self.current.get() + 1 } else { count };
        let before = index.checked_sub(1).and_then(|i| self.tabs.borrow().get(i).cloned());
        self.strip.insert_child_after(&tab.header, before.as_ref().map(|t| &t.header));
        self.pages.add_child(&tab.content);
        self.tabs.borrow_mut().insert(index, tab.clone());

        let (weak, target) = (Rc::downgrade(self), Rc::downgrade(tab));
        let with = move |action: fn(&Rc<Self>, &Rc<Tab>)| {
            let (weak, target): (Weak<Self>, Weak<Tab>) = (weak.clone(), target.clone());
            move || {
                if let (Some(this), Some(tab)) = (weak.upgrade(), target.upgrade()) {
                    action(&this, &tab);
                }
            }
        };
        let close = with(|this, tab| this.close_tab(tab));
        let middle = close.clone();
        tab.close.connect_clicked(move |_| {
            // The button goes away with its tab, so its click has to end first.
            let close = close.clone();
            glib::idle_add_local_once(close);
        });
        let select = with(|this, tab| {
            let index = this.tabs.borrow().iter().position(|t| Rc::ptr_eq(t, tab));
            if let Some(index) = index {
                this.show(index);
            }
        });
        let menu = with(|this, tab| this.open_tab_menu(tab));
        let click = gtk::GestureClick::builder().button(0).build();
        click.connect_pressed(move |click, _, _, _| match click.current_button() {
            gdk::BUTTON_PRIMARY => select(),
            gdk::BUTTON_MIDDLE => {
                let close = middle.clone();
                glib::idle_add_local_once(close);
            }
            gdk::BUTTON_SECONDARY => {
                select();
                menu();
            }
            _ => {}
        });
        tab.header.add_controller(click);
        self.size_tabs();
        self.show(index);
    }

    fn size_tabs(&self) {
        let (tabs, compact) = (self.tabs.borrow(), config().compact_tabs);
        // Before the window is shown it has no width yet.
        let whole = self.window.default_width().max(self.window.width()).max(700);
        let room = ((whole - 260) / (tabs.len() as i32).max(1)).clamp(48, 240);
        for (index, tab) in tabs.iter().enumerate() {
            let small = compact && index != self.current.get();
            tab.label.set_visible(!small);
            tab.close.set_visible(!small);
            tab.header.set_width_request(if small { 40 } else { room });
        }
    }

    fn show(self: &Rc<Self>, index: usize) {
        let Some(tab) = self.tabs.borrow().get(index).cloned() else { return };
        self.current.set(index);
        for (other, tab) in self.tabs.borrow().iter().enumerate() {
            if other == index {
                tab.header.add_css_class("active");
            } else {
                tab.header.remove_css_class("active");
            }
        }
        self.pages.set_visible_child(&tab.content);
        self.find.set_visible(false);
        self.size_tabs();
        self.show_title();
        match &tab.session {
            Some(session) => drop(session.terminal.grab_focus()),
            None => drop(tab.content.child_focus(gtk::DirectionType::TabForward)),
        }
    }

    fn show_title(&self) {
        if let Some(tab) = self.tab() {
            self.window.set_title(Some(&tab.title()));
        }
    }

    pub fn close_tab(self: &Rc<Self>, tab: &Rc<Tab>) {
        let current = self.tab();
        let Some(index) = self.tabs.borrow().iter().position(|t| Rc::ptr_eq(t, tab)) else { return };
        self.tabs.borrow_mut().remove(index);
        self.strip.remove(&tab.header);
        // The program inside is told to end once nothing holds its terminal any more.
        self.pages.remove(&tab.content);
        let left = self.tabs.borrow().len();
        if left == 0 {
            return self.window.close();
        }
        let same = current.and_then(|c| self.tabs.borrow().iter().position(|t| Rc::ptr_eq(t, &c)));
        self.show(same.unwrap_or(index.min(left - 1)));
    }

    fn show_settings(self: &Rc<Self>) {
        let open = self.tabs.borrow().iter().position(|t| t.session.is_none());
        match open {
            Some(index) => self.show(index),
            None => self.add(&Tab::settings(&settings::build(&self.window))),
        }
    }

    fn connect_find(self: &Rc<Self>) {
        for (glyph, tip, up) in [(UP, "Find Up", true), (DOWN, "Find Down", false)] {
            let button = gtk::Button::builder().child(&Glyph::new(glyph, 14).area).tooltip_text(tip).build();
            self.on_click(&button, move |w| w.find_next(up));
            self.find.append(&button);
        }
        let close = gtk::Button::builder().child(&Glyph::new(CLOSE, 12).area).tooltip_text("Close").build();
        self.on_click(&close, Self::end_find);
        self.find.append(&close);

        let weak = Rc::downgrade(self);
        self.find_entry.connect_changed(move |entry| {
            let session = weak.upgrade().and_then(|w| w.tab()).and_then(|t| t.session.clone());
            let Some(session) = session else { return };
            // PCRE2's numbers for "ignore case", "lines are separate" and "text is UTF-8".
            const FLAGS: u32 = 0x8 | 0x400 | 0x8_0000;
            let wanted = glib::Regex::escape_string(entry.text().as_str());
            let regex = (!wanted.is_empty()).then(|| vte::Regex::for_search(&wanted, FLAGS).ok()).flatten();
            session.terminal.search_set_regex(regex.as_ref(), 0);
            session.terminal.search_set_wrap_around(true);
            if regex.is_some() {
                // From the end each time, or every letter typed would go one match further up.
                session.terminal.unselect_all();
                session.terminal.search_find_previous();
            }
        });
        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(move |_, key, _, mods| {
            let Some(this) = weak.upgrade() else { return glib::Propagation::Proceed };
            match key {
                gdk::Key::Escape => this.end_find(),
                gdk::Key::Return | gdk::Key::KP_Enter => this.find_next(!mods.contains(gdk::ModifierType::SHIFT_MASK)),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        self.find_entry.add_controller(keys);
    }

    fn find_next(self: &Rc<Self>, up: bool) {
        let Some(session) = self.tab().and_then(|t| t.session.clone()) else { return };
        let search = || if up { session.terminal.search_find_previous() } else { session.terminal.search_find_next() };
        // Finding nothing else drops the match it stood on, and looking again finds that one.
        if !search() {
            search();
        }
    }

    fn end_find(self: &Rc<Self>) {
        self.find.set_visible(false);
        if let Some(session) = self.tab().and_then(|t| t.session.clone()) {
            session.terminal.grab_focus();
        }
    }

    /// One line of a menu, which closes the menu and does something.
    fn entry(self: &Rc<Self>, popover: &gtk::Popover, icon: &impl IsA<gtk::Widget>, text: &str, keys: &str, action: Action) -> gtk::Button {
        let line = gtk::Box::builder().spacing(12).build();
        line.append(icon);
        line.append(&gtk::Label::builder().label(text).xalign(0.0).hexpand(true).build());
        line.append(&gtk::Label::builder().label(keys).css_classes(["keys"]).build());
        let button = gtk::Button::builder().child(&line).build();
        let popover = popover.downgrade();
        self.on_click(&button, move |this| {
            if let Some(popover) = popover.upgrade() {
                popover.popdown();
            }
            // After the menu gave the keyboard back.
            let this = this.clone();
            glib::idle_add_local_once(move || this.act(action));
        });
        button
    }

    fn popover(parent: &impl IsA<gtk::Widget>, content: &impl IsA<gtk::Widget>) -> gtk::Popover {
        let popover = gtk::Popover::builder().has_arrow(false).css_classes(["menu"]).child(content).build();
        popover.set_position(gtk::PositionType::Bottom);
        popover.set_parent(parent);
        popover.connect_closed(|popover| {
            let popover = popover.clone();
            glib::idle_add_local_once(move || popover.unparent());
        });
        popover
    }

    fn open_menu(self: &Rc<Self>) {
        let list = gtk::Box::builder().orientation(gtk::Orientation::Vertical).width_request(280).build();
        let popover = Self::popover(&self.menu_button, &list);
        popover.set_halign(gtk::Align::Start);
        let config = config();
        for (index, profile) in config.profiles.iter().enumerate() {
            let keys = if index < 9 { format!("Ctrl+Shift+{}", index + 1) } else { String::new() };
            let icon = glyphs::profile(&profile.command, 16);
            let line = self.entry(&popover, &icon, &profile.name, &keys, Action::NewTabWith(index));
            if index == config.default_profile {
                line.add_css_class("default");
            }
            list.append(&line);
        }
        list.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        for (glyph, text, keys, action) in [
            (GEAR, "Settings", "Ctrl+,", Action::Settings),
            (glyphs::LIGHTNING, "Command palette", "Ctrl+Shift+P", Action::Palette),
            (glyphs::QUESTION, "About", "", Action::About),
        ] {
            list.append(&self.entry(&popover, &Glyph::new(glyph, 16).area, text, keys, action));
        }
        popover.popup();
    }

    fn open_tab_menu(self: &Rc<Self>, tab: &Rc<Tab>) {
        let list = gtk::Box::builder().orientation(gtk::Orientation::Vertical).width_request(220).build();
        let popover = Self::popover(&tab.header, &list);
        if tab.session.is_some() {
            list.append(&self.entry(&popover, &Glyph::new(glyphs::COPY, 16).area, "Duplicate tab", "", Action::Duplicate));
        }
        list.append(&self.entry(&popover, &Glyph::new(CLOSE, 16).area, "Close other tabs", "", Action::CloseOthers));
        list.append(&self.entry(&popover, &Glyph::new(CLOSE, 16).area, "Close tab", "", Action::CloseTab));
        popover.popup();
    }

    /// Every action by name, narrowed down by typing.
    fn open_palette(self: &Rc<Self>) {
        let entry = gtk::Entry::builder().placeholder_text("Type a command name...").build();
        let list = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        let scroller = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).height_request(330).child(&list).build();
        let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).width_request(520).css_classes(["palette"]).build();
        content.append(&entry);
        content.append(&scroller);
        // A stack does not place popovers, so it hangs on the button, moved to the middle of the window.
        let button = &self.menu_button;
        let popover = Self::popover(button, &content);
        let middle = gtk::graphene::Point::new(self.window.width() as f32 / 2.0, 0.0);
        let x = self.window.compute_point(button, &middle).map_or(0, |p| p.x() as i32);
        popover.set_pointing_to(Some(&gdk::Rectangle::new(x, 0, 1, button.height())));
        let mut lines = Vec::new();
        let profiles = config().profiles;
        let profiles = profiles.iter().enumerate().map(|(i, p)| (format!("New tab, profile: {}", p.name), String::new(), Action::NewTabWith(i)));
        let all = ACTIONS.iter().map(|(name, keys, action)| (name.to_string(), keys.to_string(), *action)).chain(profiles);
        for (name, keys, action) in all {
            let line = self.entry(&popover, &gtk::Box::builder().build(), &name, &keys, action);
            list.append(&line);
            lines.push((snowy_ui::plain(&name), line));
        }
        let shown = lines.clone();
        entry.connect_changed(move |entry| {
            let wanted = snowy_ui::plain(entry.text().trim());
            shown.iter().for_each(|(name, line)| line.set_visible(name.contains(&wanted)));
        });
        entry.connect_activate(move |_| {
            if let Some((_, line)) = lines.iter().find(|(_, line)| line.is_visible()) {
                line.emit_clicked();
            }
        });
        popover.popup();
        entry.grab_focus();
    }

    fn about(&self) {
        let buttons = gtk::Box::builder().css_classes(["dialog-buttons"]).homogeneous(true).build();
        let ok = gtk::Button::builder().label("OK").css_classes(["push", "blue"]).build();
        buttons.append(&ok);
        let version = env!("CARGO_PKG_VERSION");
        let window = dialog(&self.window, "Terminal", &format!("Version {version}\nThe terminal of the Snowy desktop."), &buttons);
        ok.connect_clicked(glib::clone!(#[weak] window, move |_| window.destroy()));
        window.present();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_work_on_a_turkish_keyboard() {
        let (ctrl, shift) = (gdk::ModifierType::CONTROL_MASK, gdk::ModifierType::SHIFT_MASK);
        // Shift+1 is "!" and Shift+2 is an apostrophe there.
        assert_eq!(action_for(gdk::Key::exclam, 10, ctrl | shift), Some(Action::NewTabWith(0)));
        assert_eq!(action_for(gdk::Key::apostrophe, 11, ctrl | shift), Some(Action::NewTabWith(1)));
        assert_eq!(action_for(gdk::Key::T, 28, ctrl | shift), Some(Action::NewTab));
    }

    #[test]
    fn programs_keep_their_own_keys() {
        let ctrl = gdk::ModifierType::CONTROL_MASK;
        for key in [gdk::Key::c, gdk::Key::d, gdk::Key::w, gdk::Key::t, gdk::Key::r, gdk::Key::l] {
            assert_eq!(action_for(key, 0, ctrl), None);
        }
        assert_eq!(action_for(gdk::Key::_1, 10, gdk::ModifierType::empty()), None);
    }
}
