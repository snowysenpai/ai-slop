//! The window: tabs in the title bar, the address bar, the commands and the pane with places.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};
use snowy_ui::glyph::{self, Glyph};

use crate::files::{self, Meta};
use crate::glyphs::{self as icons, duo};
use crate::places::{self, Drive, Location};
use crate::picker::Picker;
use crate::view::{Mode, View};
use crate::{clip, dialogs, menu, ops, pages, settings, thumbs};

pub struct Tab {
    header: gtk::Box,
    icon: gtk::Image,
    title: gtk::Label,
    /// Either the files or one of the other pages.
    stack: gtk::Stack,
    page: gtk::ScrolledWindow,
    pub view: Rc<View>,
    history: RefCell<Vec<Location>>,
    at: Cell<usize>,
    /// Items on a page that is not a folder.
    count: Cell<u32>,
    search: RefCell<String>,
}

impl Tab {
    pub fn location(&self) -> Location {
        self.history.borrow().get(self.at.get()).cloned().unwrap_or(Location::Home)
    }
}

pub struct Commands {
    pub new: gtk::Button,
    pub cut: gtk::Button,
    pub copy: gtk::Button,
    pub paste: gtk::Button,
    pub rename: gtk::Button,
    pub delete: gtk::Button,
    pub sort: gtk::Button,
    pub view: gtk::Button,
    pub more: gtk::Button,
    pub details: gtk::Button,
}

pub struct Window {
    pub window: gtk::ApplicationWindow,
    /// Set if the window is there for another program that wants to know a file.
    pub picker: Option<Picker>,
    pub volumes: gio::VolumeMonitor,
    tabs: RefCell<Vec<Rc<Tab>>>,
    current: Cell<usize>,
    strip: gtk::Box,
    pages: gtk::Stack,
    back: gtk::Button,
    forward: gtk::Button,
    up: gtk::Button,
    address: gtk::Stack,
    crumbs: gtk::Box,
    path: gtk::Entry,
    pub search: gtk::Entry,
    /// The search text is being changed by the program, not by the user.
    quiet: Cell<bool>,
    typing: RefCell<Option<glib::SourceId>>,
    pub commands: Commands,
    places: gtk::Box,
    place_rows: RefCell<Vec<(Location, gtk::Button)>>,
    drives_shown: Cell<bool>,
    details: gtk::Box,
    details_scroller: gtk::ScrolledWindow,
    /// What the details pane shows, to leave it alone while nothing changes.
    detailed: RefCell<Option<Vec<Rc<Meta>>>>,
    ticket: RefCell<Option<thumbs::Ticket>>,
    count: gtk::Label,
    chosen: gtk::Label,
    small_views: gtk::Box,
    updating: Cell<bool>,
    signals: RefCell<Vec<(glib::Object, glib::SignalHandlerId)>>,
}

// Keeps the windows alive as long as they are on the screen.
thread_local!(static WINDOWS: RefCell<Vec<Rc<Window>>> = RefCell::default());

fn tool(white: &'static str, tip: &str) -> gtk::Button {
    gtk::Button::builder().child(&Glyph::new(white, 16).area).tooltip_text(tip).css_classes(["tool"]).focusable(false).build()
}

fn command(white: &'static str, blue: &'static str, text: &str, arrow: bool, tip: &str) -> gtk::Button {
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    content.append(&duo(white, blue, 16));
    if !text.is_empty() {
        content.append(&gtk::Label::new(Some(text)));
    }
    if arrow {
        content.append(&Glyph::new(glyph::DOWN, 8).area);
    }
    let button = gtk::Button::builder().child(&content).focusable(false).css_classes(["command"]).build();
    button.set_tooltip_text(Some(tip).filter(|t| !t.is_empty()));
    button
}

fn separator() -> gtk::Separator {
    gtk::Separator::new(gtk::Orientation::Vertical)
}

impl Window {
    pub fn open(app: &gtk::Application, locations: Vec<Location>) -> Rc<Self> {
        Self::build(app, if locations.is_empty() { vec![Location::Home] } else { locations }, None)
    }

    pub fn choose(app: &gtk::Application, location: Location, picker: Picker) -> Rc<Self> {
        Self::build(app, vec![location], Some(picker))
    }

    fn build(app: &gtk::Application, locations: Vec<Location>, picker: Option<Picker>) -> Rc<Self> {
        let saved = settings::get();
        let strip = gtk::Box::builder().hexpand(false).css_classes(["tabs"]).build();
        let plus = gtk::Button::builder().child(&Glyph::new(glyph::PLUS, 14).area).css_classes(["plus"]).tooltip_text("New tab (Ctrl+T)").build();
        plus.set_focusable(false);
        plus.set_valign(gtk::Align::Center);

        let (back, forward) = (tool(glyph::LEFT, "Back (Alt+Left)"), tool(glyph::RIGHT, "Forward (Alt+Right)"));
        let (up, refresh) = (tool("M8 14 V2.5 M3.5 7 L8 2.5 L12.5 7", "Up (Alt+Up)"), tool(glyph::REFRESH, "Refresh (F5)"));
        let crumbs = gtk::Box::builder().css_classes(["crumbs"]).build();
        let path = gtk::Entry::builder().css_classes(["path"]).build();
        let address = gtk::Stack::builder().css_classes(["address"]).hexpand(true).build();
        // A long path must not make the window wide.
        let crumbs_scroller = gtk::ScrolledWindow::builder().child(&crumbs).hscrollbar_policy(gtk::PolicyType::External).vscrollbar_policy(gtk::PolicyType::Never).build();
        address.add_named(&crumbs_scroller, Some("crumbs"));
        address.add_named(&path, Some("path"));
        let search = gtk::Entry::builder().hexpand(true).build();
        let search_box = gtk::Box::builder().css_classes(["address", "search"]).build();
        search_box.append(&search);
        search_box.append(&Glyph::new(glyph::SEARCH, 14).area);
        let bars = gtk::Grid::builder().column_homogeneous(true).column_spacing(8).hexpand(true).valign(gtk::Align::Center).build();
        bars.attach(&address, 0, 0, 5, 1);
        bars.attach(&search_box, 5, 0, 2, 1);
        let toolbar = gtk::Box::builder().css_classes(["toolbar"]).build();
        for button in [&back, &forward, &up, &refresh] {
            toolbar.append(button);
        }
        toolbar.append(&bars);

        let commands = Commands {
            new: command(icons::CIRCLE, icons::PLUS_IN, "New", true, ""),
            cut: command(icons::CUT, icons::CUT_IN, "", false, "Cut (Ctrl+X)"),
            copy: command(icons::COPY, icons::COPY_IN, "", false, "Copy (Ctrl+C)"),
            paste: command(icons::PASTE, icons::PASTE_IN, "", false, "Paste (Ctrl+V)"),
            rename: command(icons::RENAME, icons::RENAME_IN, "", false, "Rename (F2)"),
            delete: command(icons::TRASH, "", "", false, "Delete (Del)"),
            sort: command(icons::SORT, icons::SORT_IN, "Sort", true, ""),
            view: command(icons::LINES, "", "View", true, ""),
            more: command("", "", "", false, "See more"),
            details: command(icons::PANE, icons::PANE_IN, "Details", false, "Show or hide the details pane"),
        };
        let bar = gtk::Box::builder().css_classes(["commands"]).build();
        let c = &commands;
        c.more.set_child(Some(&Glyph::with_width(icons::MORE, 16, 2.0).area));
        bar.append(&c.new);
        bar.append(&separator());
        for button in [&c.cut, &c.copy, &c.paste, &c.rename, &c.delete] {
            bar.append(button);
        }
        bar.append(&separator());
        bar.append(&c.sort);
        bar.append(&c.view);
        bar.append(&separator());
        bar.append(&c.more);
        c.details.set_hexpand(true);
        c.details.set_halign(gtk::Align::End);
        bar.append(&c.details);

        let places = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["places"]).build();
        let places_scroller = gtk::ScrolledWindow::builder().child(&places).hscrollbar_policy(gtk::PolicyType::Never).css_classes(["places-scroller"]).build();
        let pages = gtk::Stack::builder().hexpand(true).vexpand(true).build();
        let details = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).css_classes(["details"]).build();
        let details_scroller = gtk::ScrolledWindow::builder().child(&details).width_request(290).hscrollbar_policy(gtk::PolicyType::Never).visible(saved.details_pane && picker.is_none()).build();
        let right = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        right.append(&pages);
        right.append(&details_scroller);
        let middle = gtk::Paned::builder().start_child(&places_scroller).end_child(&right).position(159).vexpand(true).build();
        middle.set_resize_start_child(false);
        middle.set_shrink_start_child(false);
        middle.set_shrink_end_child(false);

        let status = gtk::Box::builder().css_classes(["status"]).build();
        let count = gtk::Label::new(None);
        let chosen = gtk::Label::builder().hexpand(true).xalign(0.0).css_classes(["chosen"]).build();
        let small_views = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        status.append(&count);
        status.append(&chosen);
        status.append(&small_views);

        let all = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["explorer"]).build();
        all.append(&toolbar);
        all.append(&bar);
        all.append(&middle);
        all.append(&status);
        let window = gtk::ApplicationWindow::builder().application(app).title("File Explorer").default_width(1125).default_height(640).child(&all).build();
        window.add_css_class("main");
        let title = gtk::Box::builder().css_classes(["title"]).build();
        if let Some(picker) = &picker {
            title.append(&gtk::Label::builder().label(picker.title()).css_classes(["dialog-title"]).ellipsize(pango::EllipsizeMode::End).build());
            window.set_title(Some(picker.title()));
            window.set_default_size(960, 600);
            // What is left: a new folder, the order and the look of the list.
            for button in [&c.cut, &c.copy, &c.paste, &c.rename, &c.delete, &c.more, &c.details] {
                button.set_visible(false);
            }
            let mut child = bar.first_child();
            while let Some(widget) = child {
                child = widget.next_sibling();
                widget.set_visible(widget.get_visible() && !widget.is::<gtk::Separator>());
            }
        } else {
            title.append(&strip);
            title.append(&plus);
        }
        title.append(&gtk::WindowHandle::builder().hexpand(true).build());
        title.append(&snowy_ui::window_buttons(&window));
        // As a title bar and not just another row, so that GTK adds the edges for resizing.
        window.set_titlebar(Some(&title));

        let this = Rc::new(Self {
            window,
            picker,
            volumes: gio::VolumeMonitor::get(),
            tabs: RefCell::default(),
            current: Cell::new(0),
            strip,
            pages,
            back,
            forward,
            up,
            address,
            crumbs,
            path,
            search,
            quiet: Cell::new(false),
            typing: RefCell::default(),
            commands,
            places,
            place_rows: RefCell::default(),
            drives_shown: Cell::new(true),
            details,
            details_scroller,
            detailed: RefCell::default(),
            ticket: RefCell::default(),
            count,
            chosen,
            small_views,
            updating: Cell::new(false),
            signals: RefCell::default(),
        });
        for (mode, picture, tip) in [(Mode::Details, icons::LINES, "Details"), (Mode::Large, icons::GRID, "Large icons")] {
            let button = gtk::Button::builder().child(&Glyph::new(picture, 14).area).tooltip_text(tip).focusable(false).build();
            this.on_click(&button, move |w| w.set_mode(mode));
            this.small_views.append(&button);
        }
        this.on_click(&plus, |w| w.add_tab(Location::Home, true));
        this.on_click(&this.back, |w| w.step(-1));
        this.on_click(&this.forward, |w| w.step(1));
        this.on_click(&this.up, Self::go_up);
        this.on_click(&refresh, Self::refresh);
        this.connect_bars();
        this.connect_commands();
        this.connect_outside();
        this.fill_places();
        WINDOWS.with_borrow_mut(|all| all.push(this.clone()));
        if let Some(picker) = &this.picker {
            status.set_visible(false);
            all.append(&picker.footer(&this));
        }
        for location in locations {
            this.add_tab(location, true);
        }
        this.window.present();
        if let Some(picker) = &this.picker {
            picker.focus();
        }
        this
    }

    /// Calls back with the window, as long as there is one.
    pub fn on_click(self: &Rc<Self>, button: &gtk::Button, action: impl Fn(&Rc<Self>) + 'static) {
        let weak = Rc::downgrade(self);
        button.connect_clicked(move |_| {
            if let Some(window) = weak.upgrade() {
                action(&window);
            }
        });
    }

    /// The window as the parent of dialogs.
    pub fn parent(&self) -> gtk::Window {
        self.window.clone().upcast()
    }

    fn connect_bars(self: &Rc<Self>) {
        // A click beside the names changes them into text.
        let click = gtk::GestureClick::new();
        let weak = Rc::downgrade(self);
        click.connect_released(move |_, _, _, _| {
            if let Some(window) = weak.upgrade() {
                window.edit_address();
            }
        });
        self.crumbs.add_controller(click);
        let weak = Rc::downgrade(self);
        self.path.connect_activate(move |entry| {
            let Some(window) = weak.upgrade() else { return };
            let from = window.tab().and_then(|t| t.location().file().and_then(|f| f.path()));
            let place = places::parse(&entry.text(), from.as_deref());
            window.end_address();
            match place {
                Some(Location::Folder(file)) => window.open_unknown(file),
                Some(place) => window.go(place),
                None => {}
            }
        });
        let focus = gtk::EventControllerFocus::new();
        let weak = Rc::downgrade(self);
        focus.connect_leave(move |_| {
            if let Some(window) = weak.upgrade() {
                window.address.set_visible_child_name("crumbs");
            }
        });
        self.path.add_controller(focus);

        let weak = Rc::downgrade(self);
        self.search.connect_changed(move |_| {
            let Some(window) = weak.upgrade().filter(|w| !w.quiet.get()) else { return };
            if let Some(old) = window.typing.take() {
                old.remove();
            }
            // Waits for a pause in the typing.
            let weak = Rc::downgrade(&window);
            let wait = glib::timeout_add_local_once(Duration::from_millis(300), move || {
                if let Some(window) = weak.upgrade() {
                    window.typing.take();
                    window.search_now();
                }
            });
            window.typing.replace(Some(wait));
        });
        let weak = Rc::downgrade(self);
        self.search.connect_activate(move |_| {
            if let Some(tab) = weak.upgrade().and_then(|w| w.tab()) {
                tab.view.focus();
            }
        });
    }

    /// Things that change without this window: disks, the clipboard, its own size.
    fn connect_outside(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        let refill = move |_: &gio::VolumeMonitor| {
            let Some(window) = weak.upgrade() else { return };
            window.fill_places();
            if let Some(tab) = window.tab().filter(|t| t.location() == Location::ThisPc) {
                window.show(&tab, None);
            }
        };
        let v = &self.volumes;
        let ids = [
            v.connect_mount_added(glib::clone!(#[strong] refill, move |v, _| refill(v))),
            v.connect_mount_removed(glib::clone!(#[strong] refill, move |v, _| refill(v))),
            v.connect_volume_added(glib::clone!(#[strong] refill, move |v, _| refill(v))),
            v.connect_volume_removed(move |v, _| refill(v)),
        ];
        self.signals.borrow_mut().extend(ids.map(|id| (v.clone().upcast(), id)));
        let clipboard = self.window.clipboard();
        let weak = Rc::downgrade(self);
        let id = clipboard.connect_changed(move |clipboard| {
            clip::changed(clipboard);
            if let Some(window) = weak.upgrade() {
                window.show_cut();
                window.queue_update();
            }
        });
        self.signals.borrow_mut().push((clipboard.upcast(), id));

        let weak = Rc::downgrade(self);
        self.window.connect_default_width_notify(move |_| {
            if let Some(window) = weak.upgrade() {
                window.size_tabs();
            }
        });
        let weak = Rc::downgrade(self);
        self.window.connect_close_request(move |_| {
            if let Some(picker) = weak.upgrade().as_ref().and_then(|w| w.picker.as_ref()) {
                picker.give_up();
            }
            glib::Propagation::Proceed
        });
        let weak = Rc::downgrade(self);
        self.window.connect_destroy(move |_| {
            let Some(window) = weak.upgrade() else { return };
            window.tabs.borrow().iter().for_each(|t| t.view.close());
            for (object, id) in window.signals.take() {
                object.disconnect(id);
            }
            WINDOWS.with_borrow_mut(|all| all.retain(|w| !Rc::ptr_eq(w, &window)));
        });
        // The extra buttons of a mouse.
        let click = gtk::GestureClick::builder().button(0).propagation_phase(gtk::PropagationPhase::Capture).build();
        let weak = Rc::downgrade(self);
        click.connect_pressed(move |gesture, _, _, _| {
            let step = match gesture.current_button() {
                8 => -1,
                9 => 1,
                _ => return,
            };
            if let Some(window) = weak.upgrade() {
                window.step(step);
            }
        });
        self.window.add_controller(click);
        let keys = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, state| match weak.upgrade() {
            Some(window) if window.key(key, state) => glib::Propagation::Stop,
            _ => glib::Propagation::Proceed,
        });
        self.window.add_controller(keys);
    }

    /// Does something with the lists of all windows.
    pub fn each_view(&self, action: impl Fn(&Rc<View>)) {
        let tabs: Vec<_> = WINDOWS.with_borrow(|all| all.iter().flat_map(|w| w.tabs.borrow().clone()).collect());
        tabs.iter().for_each(|t| action(&t.view));
    }

    /// Shows the pinned folders anew in all windows.
    pub fn pins_changed() {
        // The menu that was used hangs at a row that goes away with this, so it has to be gone first.
        glib::idle_add_local_once(|| {
            for window in WINDOWS.with_borrow(Clone::clone) {
                window.fill_places();
                let tabs = window.tabs.borrow().clone();
                tabs.iter().filter(|t| t.location() == Location::Home).for_each(|t| window.show(t, None));
            }
        });
    }

    /// The same for this window only.
    pub fn each_own_view(&self, action: impl Fn(&Rc<View>)) {
        let tabs = self.tabs.borrow().clone();
        tabs.iter().for_each(|t| action(&t.view));
    }

    /// Draws the cut files anew.
    pub fn show_cut(&self) {
        self.each_view(|v| v.show_cut());
    }

    // Tabs

    pub fn tab(&self) -> Option<Rc<Tab>> {
        self.tabs.borrow().get(self.current.get()).cloned()
    }

    pub fn add_tab(self: &Rc<Self>, location: Location, front: bool) {
        // A window for choosing has one place only.
        if self.picker.is_some() && self.tab().is_some() {
            return self.go(location);
        }
        let header = gtk::Box::builder().hexpand(false).spacing(10).css_classes(["tab"]).build();
        let icon = gtk::Image::builder().pixel_size(16).build();
        let title = gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(pango::EllipsizeMode::End).build();
        let close = gtk::Button::builder().child(&Glyph::new(glyph::CLOSE, 12).area).valign(gtk::Align::Center).focusable(false).tooltip_text("Close tab (Ctrl+W)").build();
        header.append(&icon);
        header.append(&title);
        header.append(&close);
        let stack = gtk::Stack::new();
        let page = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).build();
        let view = View::new(&Rc::downgrade(self));
        stack.add_named(&view.root, Some("files"));
        stack.add_named(&page, Some("page"));
        self.pages.add_child(&stack);
        self.strip.append(&header);
        let tab = Rc::new(Tab {
            header,
            icon,
            title,
            stack,
            page,
            view,
            history: RefCell::new(vec![location]),
            at: Cell::new(0),
            count: Cell::new(0),
            search: RefCell::default(),
        });
        let ends = (Rc::downgrade(self), Rc::downgrade(&tab));
        let both = move || Some((ends.0.upgrade()?, ends.1.upgrade()?));
        close.connect_clicked(glib::clone!(#[strong] both, move |_| {
            if let Some((window, tab)) = both() {
                window.close_tab(&tab);
            }
        }));
        let click = gtk::GestureClick::builder().button(0).build();
        click.connect_pressed(move |gesture, _, _, _| {
            let Some((window, tab)) = both() else { return };
            match gesture.current_button() {
                gdk::BUTTON_PRIMARY => window.select_tab(&tab),
                gdk::BUTTON_MIDDLE => window.close_tab(&tab),
                _ => {}
            }
        });
        tab.header.add_controller(click);
        self.tabs.borrow_mut().push(tab.clone());
        self.size_tabs();
        if front {
            self.select_tab(&tab);
        }
        self.show(&tab, None);
    }

    fn size_tabs(&self) {
        let tabs = self.tabs.borrow();
        let room = (self.window.default_width().max(self.window.width()) - 220) / (tabs.len() as i32).max(1);
        tabs.iter().for_each(|t| t.header.set_width_request(room.clamp(60, 240)));
    }

    fn select_tab(self: &Rc<Self>, tab: &Rc<Tab>) {
        let tabs = self.tabs.borrow().clone();
        for (index, other) in tabs.iter().enumerate() {
            if Rc::ptr_eq(tab, other) {
                self.current.set(index);
                other.header.add_css_class("active");
            } else {
                other.header.remove_css_class("active");
            }
        }
        self.pages.set_visible_child(&tab.stack);
        self.location_changed();
        tab.view.focus();
    }

    pub fn switch_tab(self: &Rc<Self>, step: isize) {
        let next = {
            let tabs = self.tabs.borrow();
            let count = tabs.len().max(1) as isize;
            tabs.get((self.current.get() as isize + step).rem_euclid(count) as usize).cloned()
        };
        if let Some(tab) = next {
            self.select_tab(&tab);
        }
    }

    pub fn close_tab(self: &Rc<Self>, tab: &Rc<Tab>) {
        let current = self.tab();
        let Some(index) = self.tabs.borrow().iter().position(|t| Rc::ptr_eq(t, tab)) else { return };
        tab.view.close();
        self.tabs.borrow_mut().remove(index);
        self.strip.remove(&tab.header);
        self.pages.remove(&tab.stack);
        let next = {
            let tabs = self.tabs.borrow();
            let same = current.filter(|c| tabs.iter().any(|t| Rc::ptr_eq(t, c)));
            same.or_else(|| tabs.get(index.min(tabs.len().saturating_sub(1))).cloned())
        };
        match next {
            Some(tab) => {
                self.size_tabs();
                self.select_tab(&tab);
            }
            None => self.window.close(),
        }
    }

    // Going places

    pub fn go(self: &Rc<Self>, location: Location) {
        let Some(tab) = self.tab() else { return };
        let from = tab.location();
        if from == location {
            return self.refresh();
        }
        {
            let mut history = tab.history.borrow_mut();
            history.truncate(tab.at.get() + 1);
            history.push(location);
            tab.at.set(history.len() - 1);
        }
        self.show(&tab, Some(from));
        tab.view.focus();
    }

    pub fn step(self: &Rc<Self>, step: isize) {
        let Some(tab) = self.tab() else { return };
        let from = tab.location();
        let Some(at) = tab.at.get().checked_add_signed(step).filter(|at| *at < tab.history.borrow().len()) else { return };
        tab.at.set(at);
        self.show(&tab, Some(from));
        tab.view.focus();
    }

    pub fn go_up(self: &Rc<Self>) {
        if let Some(parent) = self.tab().and_then(|t| t.location().parent()) {
            self.go(parent);
        }
    }

    pub fn refresh(self: &Rc<Self>) {
        let Some(tab) = self.tab() else { return };
        match tab.location() {
            Location::Folder(_) => tab.view.refresh(),
            _ => self.show(&tab, None),
        }
    }

    /// Goes to a folder, or opens a file with its program. It is not known yet which one it is.
    pub fn open_unknown(self: &Rc<Self>, file: gio::File) {
        let window = self.clone();
        glib::spawn_future_local(async move {
            let looked = gio::spawn_blocking(glib::clone!(#[strong] file, move || files::look(&file))).await;
            match looked {
                Ok(Ok(meta)) if meta.is_dir => window.go(Location::Folder(meta.destination())),
                Ok(Ok(meta)) => window.open_files(vec![Rc::new(meta)]),
                // Places in the network may only have to be connected; the list does that.
                _ if !file.is_native() => window.go(Location::Folder(file)),
                Ok(Err(err)) if err.matches(gio::IOErrorEnum::NotFound) => {
                    dialogs::error(Some(&window.parent()), "File Explorer", "This location could not be found. Check the spelling and try again.")
                }
                Ok(Err(err)) => dialogs::error(Some(&window.parent()), "File Explorer", err.message()),
                Err(_) => {}
            }
        });
    }

    /// Brings a tab to its place; `from` is where it was before.
    fn show(self: &Rc<Self>, tab: &Rc<Tab>, from: Option<Location>) {
        let location = tab.location();
        tab.title.set_label(&location.title());
        tab.icon.set_from_gicon(&location.icon());
        tab.header.set_tooltip_text(Some(&location.address()));
        tab.search.take();
        match &location {
            Location::Folder(file) => {
                tab.stack.set_visible_child_name("files");
                tab.page.set_child(gtk::Widget::NONE);
                tab.view.open(file);
                // Coming back from a folder in here selects it.
                if let Some(Location::Folder(before)) = from {
                    let mut at = Some(before);
                    while let Some(child) = at {
                        at = child.parent();
                        if at.as_ref().is_some_and(|p| p.equal(file)) {
                            tab.view.select_files(&[child], false);
                            break;
                        }
                    }
                }
            }
            other => {
                tab.view.close();
                let (page, count) = if *other == Location::Home { pages::home(self) } else { pages::this_pc(self) };
                tab.page.set_child(Some(&page));
                tab.count.set(count);
                tab.stack.set_visible_child_name("page");
            }
        }
        if self.tab().is_some_and(|t| Rc::ptr_eq(&t, tab)) {
            self.location_changed();
        }
    }

    fn location_changed(self: &Rc<Self>) {
        let Some(tab) = self.tab() else { return };
        let location = tab.location();
        if self.picker.is_none() {
            self.window.set_title(Some(&format!("{} - File Explorer", location.title())));
        }
        self.back.set_sensitive(tab.at.get() > 0);
        self.forward.set_sensitive(tab.at.get() + 1 < tab.history.borrow().len());
        self.up.set_sensitive(location.parent().is_some());
        self.address.set_visible_child_name("crumbs");
        self.fill_crumbs(&location);
        self.quiet.set(true);
        self.search.set_text(&tab.search.borrow());
        self.quiet.set(false);
        self.search.set_placeholder_text(Some(&format!("Search {}", location.title())));
        self.mark_place(&location);
        self.queue_update();
    }

    fn fill_crumbs(self: &Rc<Self>, location: &Location) {
        while let Some(child) = self.crumbs.first_child() {
            self.crumbs.remove(&child);
        }
        let (picture, mut steps) = location.crumbs();
        let first = gtk::Button::builder().child(&Glyph::new(picture, 16).area).focusable(false).build();
        self.on_click(&first, |w| w.go(Location::ThisPc));
        self.crumbs.append(&first);
        // The first steps of a long way are in a menu.
        let hidden = steps.len().saturating_sub(5);
        if hidden > 0 {
            let more = gtk::Button::builder().label("…").focusable(false).build();
            let early: Vec<_> = steps.drain(..hidden).collect();
            let weak = Rc::downgrade(self);
            more.connect_clicked(move |button| {
                let rows = early.iter().map(|(name, place)| {
                    let (weak, place) = (weak.clone(), place.clone());
                    menu::entry(glyph::FOLDER, name.as_str(), "", move || {
                        if let Some(window) = weak.upgrade() {
                            window.go(place.clone());
                        }
                    })
                });
                menu::open(button, None, rows.collect());
            });
            self.crumbs.append(&Glyph::new(glyph::CHEVRON_RIGHT, 10).area);
            self.crumbs.append(&more);
        }
        for (name, place) in steps {
            self.crumbs.append(&Glyph::new(glyph::CHEVRON_RIGHT, 10).area);
            let label = gtk::Label::builder().label(&name).ellipsize(pango::EllipsizeMode::End).max_width_chars(26).build();
            let button = gtk::Button::builder().child(&label).focusable(false).build();
            self.on_click(&button, move |w| w.go(place.clone()));
            self.crumbs.append(&button);
        }
    }

    pub fn edit_address(&self) {
        let Some(tab) = self.tab() else { return };
        self.path.set_text(&tab.location().address());
        self.address.set_visible_child_name("path");
        self.path.grab_focus();
    }

    /// True if the address was being edited.
    pub fn end_address(&self) -> bool {
        let editing = self.address.visible_child_name().as_deref() == Some("path");
        self.address.set_visible_child_name("crumbs");
        if let (true, Some(tab)) = (editing, self.tab()) {
            tab.view.focus();
        }
        editing
    }

    fn search_now(self: &Rc<Self>) {
        let Some(tab) = self.tab() else { return };
        let text = self.search.text().to_string();
        if tab.location().file().is_none() {
            if text.trim().is_empty() {
                return;
            }
            // Pages have no files; everything of the user is below the home folder.
            tab.history.borrow_mut().truncate(tab.at.get() + 1);
            tab.history.borrow_mut().push(Location::Folder(gio::File::for_path(glib::home_dir())));
            tab.at.set(tab.at.get() + 1);
            self.show(&tab, None);
            self.quiet.set(true);
            self.search.set_text(&text);
            self.search.set_position(-1);
            self.quiet.set(false);
        }
        tab.search.replace(text.clone());
        tab.view.search(&text);
    }

    // The pane with places

    fn fill_places(self: &Rc<Self>) {
        while let Some(child) = self.places.first_child() {
            self.places.remove(&child);
        }
        self.place_rows.borrow_mut().clear();
        let known = places::known();
        self.place(Location::Home, "Home", false);
        if let Some(pictures) = known.iter().find(|k| k.name == "Pictures") {
            let icon = places::themed(&["folder-image", "image-x-generic", "folder-pictures"]);
            let button = self.place_row(&icon, "Gallery", false, None);
            let folder = Location::Folder(pictures.file.clone());
            self.on_click(&button, move |w| {
                w.go(folder.clone());
                if let Some(tab) = w.tab() {
                    tab.view.set_mode(Mode::Large);
                }
                w.queue_update();
            });
        }
        self.places.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        for file in places::quick() {
            let location = Location::Folder(file);
            self.place(location.clone(), &location.title(), true);
        }
        self.places.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        self.place(Location::ThisPc, "This PC", false);
        if self.drives_shown.get() {
            for drive in places::drives(&self.volumes) {
                self.drive(drive);
            }
        }
        self.place(Location::Folder(places::network()), "Network", false);
        self.place(Location::Folder(places::trash()), "Recycle Bin", false);
        if let Some(tab) = self.tab() {
            self.mark_place(&tab.location());
        }
    }

    fn place_row(self: &Rc<Self>, icon: &gio::Icon, name: &str, pinned: bool, arrow: Option<bool>) -> gtk::Button {
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        let front = gtk::Box::builder().width_request(26).build();
        if let Some(down) = arrow {
            let fold = gtk::Button::builder().child(&Glyph::new(if down { glyph::DOWN } else { glyph::CHEVRON_RIGHT }, 10).area).css_classes(["fold"]).focusable(false).build();
            let weak = Rc::downgrade(self);
            fold.connect_clicked(move |_| {
                let weak = weak.clone();
                // The row goes away with this, so its click has to end first.
                glib::idle_add_local_once(move || {
                    if let Some(window) = weak.upgrade() {
                        window.drives_shown.set(!window.drives_shown.get());
                        window.fill_places();
                    }
                });
            });
            front.append(&fold);
        }
        content.append(&front);
        content.append(&gtk::Image::builder().gicon(icon).pixel_size(16).build());
        content.append(&gtk::Label::builder().label(name).xalign(0.0).hexpand(true).ellipsize(pango::EllipsizeMode::End).build());
        if pinned {
            let pin = Glyph::new(icons::PIN, 12).area;
            pin.add_css_class("pin");
            content.append(&pin);
        }
        let button = gtk::Button::builder().child(&content).css_classes(["place"]).build();
        self.places.append(&button);
        button
    }

    fn place(self: &Rc<Self>, location: Location, name: &str, pinned: bool) {
        let arrow = (location == Location::ThisPc).then(|| self.drives_shown.get());
        let button = self.place_row(&location.icon(), name, pinned, arrow);
        let to = location.clone();
        self.on_click(&button, move |w| w.go(to.clone()));
        self.place_clicks(&button, location.clone(), None);
        self.accept_drops(&button, &location);
        self.place_rows.borrow_mut().push((location, button));
    }

    fn drive(self: &Rc<Self>, drive: Drive) {
        let button = self.place_row(&drive.icon, &drive.name, false, None);
        button.add_css_class("drive");
        button.set_tooltip_text(Some(&drive.name));
        let to = drive.clone();
        self.on_click(&button, move |w| pages::open_drive(w, &to));
        if let Some(root) = drive.root().map(Location::Folder) {
            self.place_clicks(&button, root.clone(), Some(drive));
            self.accept_drops(&button, &root);
            self.place_rows.borrow_mut().push((root, button));
        }
    }

    /// The middle and the right button.
    fn place_clicks(self: &Rc<Self>, button: &gtk::Button, location: Location, drive: Option<Drive>) {
        let click = gtk::GestureClick::builder().button(0).build();
        let weak = Rc::downgrade(self);
        click.connect_pressed(move |gesture, _, x, y| {
            let (Some(window), Some(widget)) = (weak.upgrade(), gesture.widget()) else { return };
            match gesture.current_button() {
                gdk::BUTTON_MIDDLE => window.add_tab(location.clone(), false),
                gdk::BUTTON_SECONDARY => window.place_menu(&widget, (x, y), &location, drive.as_ref()),
                _ => {}
            }
        });
        button.add_controller(click);
    }

    fn accept_drops(self: &Rc<Self>, button: &gtk::Button, location: &Location) {
        let Some(folder) = location.file().filter(|f| !f.has_uri_scheme("network")).cloned() else { return };
        let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY | gdk::DragAction::MOVE);
        drop.connect_motion(|drop, _, _| drop.current_drop().map_or(gdk::DragAction::COPY, |d| crate::view::preferred(&d, d.drag().is_some())));
        let weak = Rc::downgrade(self);
        drop.connect_drop(move |drop, value, _, _| {
            let (Some(window), Ok(files)) = (weak.upgrade(), value.get::<gdk::FileList>()) else { return false };
            window.drop_files(files.files(), folder.clone(), drop.current_drop());
            true
        });
        button.add_controller(drop);
    }

    fn mark_place(&self, location: &Location) {
        for (place, button) in self.place_rows.borrow().iter() {
            if place == location { button.add_css_class("active") } else { button.remove_css_class("active") }
        }
    }

    // What follows the selection

    /// Soon brings the commands, the status bar and the details up to date, once for many changes.
    pub fn queue_update(self: &Rc<Self>) {
        if !self.updating.replace(true) {
            let weak = Rc::downgrade(self);
            glib::idle_add_local_once(move || {
                if let Some(window) = weak.upgrade() {
                    window.updating.set(false);
                    window.update();
                }
            });
        }
    }

    fn update(self: &Rc<Self>) {
        let Some(tab) = self.tab() else { return };
        let location = tab.location();
        let files = tab.view.selected();
        let can = self.can(&location, &files);
        if let Some(picker) = &self.picker {
            picker.follow(&location, &files);
        }
        let c = &self.commands;
        c.new.set_sensitive(can.create);
        c.paste.set_sensitive(can.paste);
        c.cut.set_sensitive(can.change);
        c.copy.set_sensitive(!files.is_empty());
        c.rename.set_sensitive(can.change);
        c.delete.set_sensitive(!files.is_empty());
        let is_folder = location.file().is_some();
        c.sort.set_sensitive(is_folder);
        c.view.set_sensitive(is_folder);
        self.small_views.set_visible(is_folder);
        for (index, mode) in [Mode::Details, Mode::Large].into_iter().enumerate() {
            if let Some(button) = self.small_views.observe_children().item(index as u32).and_downcast::<gtk::Widget>() {
                if tab.view.mode() == mode { button.add_css_class("active") } else { button.remove_css_class("active") }
            }
        }
        let count = if is_folder { tab.view.selection.n_items() } else { tab.count.get() };
        let searching = if tab.view.searching.get() { " (searching…)" } else { "" };
        self.count.set_label(&format!("{}{searching}", files::items(count)));
        let bytes: u64 = files.iter().map(|f| f.size).sum();
        self.chosen.set_label(&match files.len() {
            0 => String::new(),
            n if files.iter().all(|f| f.is_dir) => format!("{} selected", files::items(n as u32)),
            n => format!("{} selected   {}", files::items(n as u32), files::size(bytes)),
        });
        if self.details_scroller.is_visible() {
            self.show_details(&location, files);
        }
    }

    pub fn toggle_details(self: &Rc<Self>) {
        let on = !self.details_scroller.is_visible();
        self.details_scroller.set_visible(on);
        settings::change(|s| s.details_pane = on);
        self.detailed.take();
        self.queue_update();
    }

    fn show_details(&self, location: &Location, files: Vec<Rc<Meta>>) {
        let old = self.detailed.borrow().as_ref().is_some_and(|old| old.len() == files.len() && old.iter().zip(&files).all(|(a, b)| a == b));
        // Without a selection the pane is about the folder, which may be another one.
        if old && !files.is_empty() {
            return;
        }
        while let Some(child) = self.details.first_child() {
            self.details.remove(&child);
        }
        self.ticket.take();
        let image = gtk::Image::builder().pixel_size(128).build();
        self.details.append(&image);
        let title = |text: &str| self.details.append(&dialogs::label(text, "details-name"));
        match files.as_slice() {
            [] => {
                image.set_from_gicon(&location.icon());
                title(&location.title());
                self.details.append(&dialogs::label("Select a single file to get more information.", "below"));
            }
            [file] => {
                self.ticket.replace(thumbs::fill(&image, file, 128));
                title(&file.name);
                let place = file.file.0.parent().map(|p| p.parse_name().to_string()).unwrap_or_default();
                let place = file.origin.as_ref().map_or(place, |o| o.parent().unwrap_or(o).display().to_string());
                let date = if file.origin.is_some() { "Date deleted" } else { "Date modified" };
                let size = if file.is_dir { String::new() } else { files::size(file.size) };
                for (name, value) in [("Type", file.kind.clone()), ("Size", size), ("File location", place), (date, files::date(file.modified))] {
                    if !value.is_empty() {
                        let row = gtk::Box::new(gtk::Orientation::Vertical, 1);
                        row.append(&dialogs::label(name, "below"));
                        let value = dialogs::label(&value, "text");
                        value.set_selectable(true);
                        value.set_focusable(false);
                        row.append(&value);
                        self.details.append(&row);
                    }
                }
            }
            many => {
                image.set_from_gicon(&places::themed(&["edit-copy", "text-x-generic"]));
                title(&format!("{} selected", files::items(many.len() as u32)));
                self.details.append(&dialogs::label(&files::size(many.iter().map(|f| f.size).sum()), "below"));
            }
        }
        self.detailed.replace(Some(files));
    }

    /// Shows files that the work on files has made, in the tab where it began.
    pub fn reveal(self: &Rc<Self>, tab: &Weak<Tab>, folder: &gio::File, created: &[gio::File], rename: bool) {
        // Without a file monitor nothing else would notice the change.
        self.each_view(|v| if v.folder().is_some() { v.refresh() });
        if let Some(tab) = tab.upgrade().filter(|t| t.view.folder().is_some_and(|f| f.equal(folder)) && !t.view.is_search()) {
            tab.view.select_files(created, rename);
        }
    }

    pub fn name_of_selection(files: &[Rc<Meta>]) -> String {
        match files {
            [one] => format!("“{}”", ops::name_of(&one.file.0)),
            many => format!("these {}", files::items(many.len() as u32)),
        }
    }
}
