//! The window: title bar with search, navigation, one page per topic, and the actions behind the buttons.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gio, glib};

use crate::history::{self, History};
use crate::icons;
use crate::lists::{self, Lists, View};
use crate::performance::{cpu_menu, Performance};
use crate::procs::{start_time, Sampler, Snapshot};
use crate::sensors::Sensors;
use crate::services::{self, Service};
use crate::settings::Settings;
use crate::startup;
use crate::system::Hardware;
use crate::table::{filter, Pid, Spec, Table};
use crate::{fmt, gpu, APP_ID};

/// (name, title, icon)
const PAGES: [(&str, &str, &str); 9] = [
    ("processes", "Processes", icons::PROCESSES),
    ("performance", "Performance", icons::PERFORMANCE),
    ("history", "App history", icons::HISTORY),
    ("startup", "Startup apps", icons::STARTUP),
    ("users", "Users", icons::USERS),
    ("details", "Details", icons::DETAILS),
    ("services", "Services", icons::SERVICES),
    ("sensors", "Sensors", icons::SENSORS),
    ("settings", "Settings", icons::SETTINGS),
];

/// CPU weight of an application in efficiency mode; the normal weight is 100.
const EFFICIENT_WEIGHT: u32 = 20;

struct Ui {
    window: adw::ApplicationWindow,
    toasts: adw::ToastOverlay,
    settings: Settings,
    stack: gtk::Stack,
    search: gtk::SearchEntry,
    nav: Vec<gtk::ToggleButton>,

    processes: Table,
    history: Table,
    startup: Table,
    users: Table,
    details: Table,
    services: Table,
    performance: Rc<Performance>,
    sensors: Sensors,
    history_note: gtk::Label,

    lists: RefCell<Lists>,
    record: RefCell<History>,
    saved_at: Cell<Instant>,
    sampler: RefCell<Option<Sampler>>,
    snapshot: RefCell<Option<Snapshot>>,
    service_list: RefCell<Vec<Service>>,
    /// What `services::installed` said, once it has been asked.
    installed_services: RefCell<Option<String>>,
    services_at: Cell<Option<Instant>>,
    view: Cell<View>,
    /// Seconds between samples; 0 while paused.
    interval: Cell<u32>,
    timer: RefCell<Option<glib::SourceId>>,
    ticks_per_second: u64,
}

fn button(icon: &'static str, label: &str, action: &str) -> gtk::Button {
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    content.append(&icons::icon(icon));
    content.append(&gtk::Label::new(Some(label)));
    gtk::Button::builder().child(&content).action_name(action).valign(gtk::Align::Center).build()
}

fn separator() -> gtk::Separator {
    gtk::Separator::new(gtk::Orientation::Vertical)
}

/// A page: its title, buttons and "…" menu on one line, the content below.
fn page(title: &str, buttons: &[gtk::Widget], menu: Option<&gio::Menu>, content: &[&gtk::Widget]) -> gtk::Box {
    let bar = gtk::Box::builder().css_classes(["tm-pagebar"]).build();
    bar.append(&gtk::Label::builder().label(title).xalign(0.0).hexpand(true).css_classes(["tm-pagetitle"]).build());
    buttons.iter().for_each(|b| bar.append(b));
    if let Some(menu) = menu {
        bar.append(&separator());
        let more = gtk::MenuButton::builder()
            .child(&icons::icon(icons::MORE))
            .menu_model(menu)
            .tooltip_text("See more")
            .valign(gtk::Align::Center)
            .build();
        bar.append(&more);
    }
    let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
    page.append(&bar);
    content.iter().for_each(|c| page.append(*c));
    page
}

fn choices(menu: &gio::Menu, title: &str, action: &str, entries: &[(&str, &str)]) {
    let section = gio::Menu::new();
    for (label, target) in entries {
        let item = gio::MenuItem::new(Some(label), None);
        item.set_action_and_target_value(Some(action), Some(&target.to_variant()));
        section.append_item(&item);
    }
    menu.append_section(Some(title), &section);
}

const SPEEDS: [(&str, &str); 4] = [("High", "1"), ("Normal", "2"), ("Low", "5"), ("Paused", "0")];
const VIEWS: [(&str, &str); 3] = [("Apps and background", "groups"), ("Process tree", "tree"), ("All processes", "flat")];

fn process_menu(with_details: bool) -> gio::Menu {
    let menu = gio::Menu::new();
    let section = |entries: &[(&str, &str)]| {
        let s = gio::Menu::new();
        entries.iter().for_each(|(label, action)| s.append(Some(label), Some(action)));
        menu.append_section(None, &s);
    };
    section(&[("End task", "win.end"), ("Force kill", "win.kill"), ("Pause", "win.pause"), ("Resume", "win.resume")]);
    let priority = gio::Menu::new();
    for (label, nice) in [("High (−5)", -5), ("Normal (0)", 0), ("Low (+10)", 10)] {
        let item = gio::MenuItem::new(Some(label), None);
        item.set_action_and_target_value(Some("win.priority"), Some(&nice.to_variant()));
        priority.append_item(&item);
    }
    let s = gio::Menu::new();
    if with_details {
        s.append(Some("Efficiency mode"), Some("win.efficiency"));
    }
    s.append_submenu(Some("Set priority"), &priority);
    menu.append_section(None, &s);
    if with_details {
        section(&[("Go to details", "win.go-to-details"), ("Open file location", "win.open-location")]);
    } else {
        section(&[("Open file location", "win.open-location")]);
    }
    menu
}

/// Whether the PID still means the process that was on screen; it may have ended while a menu or dialog was open.
fn alive((pid, start): Pid) -> bool {
    start_time(pid) == Some(start)
}

fn signal(pid: Pid, signal: libc::c_int) -> Result<(), String> {
    if !alive(pid) {
        return Ok(());
    }
    // SAFETY: kill(2) takes plain integers and has no memory-safety requirements.
    let send = |signal| unsafe { libc::kill(pid.0 as libc::pid_t, signal) };
    if send(signal) != 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    if signal == libc::SIGTERM {
        // A paused process would only see the request once it is resumed.
        send(libc::SIGCONT);
    }
    Ok(())
}

fn set_nice(pid: Pid, nice: libc::c_int) -> Result<(), String> {
    // SAFETY: setpriority(2) takes plain integers and has no memory-safety requirements.
    if !alive(pid) || unsafe { libc::setpriority(libc::PRIO_PROCESS, pid.0 as libc::id_t, nice) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error().to_string())
    }
}

pub fn build(app: &adw::Application) {
    let settings = Settings::load();
    let record = History::load();

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("Task Manager")
        .icon_name(APP_ID)
        .default_width(settings.get("width").unwrap_or(1240).max(640))
        .default_height(settings.get("height").unwrap_or(780).max(400))
        .maximized(settings.get("maximized").unwrap_or(false))
        .build();
    window.add_css_class("tm");

    // Title bar
    let search = gtk::SearchEntry::builder()
        .placeholder_text("Type a name, command, or PID to search")
        .css_classes(["tm-search"])
        .valign(gtk::Align::Center)
        .hexpand(true)
        .build();
    let clamp = adw::Clamp::builder().maximum_size(600).child(&search).hexpand(true).margin_start(24).margin_end(24).build();
    let brand = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    brand.set_margin_start(15);
    brand.append(&gtk::Image::builder().icon_name(APP_ID).pixel_size(16).build());
    brand.append(&gtk::Label::builder().label("Task Manager").css_classes(["tm-title"]).build());
    let controls = gtk::WindowControls::builder()
        .side(gtk::PackType::End)
        .decoration_layout(":minimize,maximize,close")
        .valign(gtk::Align::Start)
        .css_classes(["tm-controls"])
        .build();
    let bar = gtk::CenterBox::builder().css_classes(["tm-titlebar"]).build();
    bar.set_start_widget(Some(&brand));
    bar.set_center_widget(Some(&clamp));
    bar.set_end_widget(Some(&controls));
    let handle = gtk::WindowHandle::builder().child(&bar).build();

    // Navigation
    let sidebar = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["tm-sidebar"]).build();
    let toggle = gtk::Button::builder().tooltip_text("Show or hide the names").halign(gtk::Align::Start).build();
    let toggle_icon = icons::icon(icons::MENU);
    toggle_icon.set_margin_start(12);
    toggle_icon.set_margin_end(12);
    toggle.set_child(Some(&toggle_icon));
    sidebar.append(&toggle);
    let mut nav: Vec<gtk::ToggleButton> = Vec::new();
    let mut names = Vec::new();
    for (name, title, icon) in PAGES {
        if name == "settings" {
            sidebar.append(&gtk::Box::builder().vexpand(true).build());
        }
        let label = gtk::Label::builder().label(title).xalign(0.0).margin_start(8).build();
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 9);
        content.append(&gtk::Box::builder().css_classes(["tm-mark"]).build());
        content.append(&icons::icon(icon));
        content.append(&label);
        let button = gtk::ToggleButton::builder().child(&content).tooltip_text(title).build();
        button.set_group(nav.first());
        sidebar.append(&button);
        nav.push(button);
        names.push(label);
    }
    sidebar.set_margin_bottom(6);
    let collapse = Rc::new({
        let (sidebar, settings) = (sidebar.clone(), settings.clone());
        move |collapsed: bool| {
            names.iter().for_each(|n| n.set_visible(!collapsed));
            sidebar.set_width_request(if collapsed { 48 } else { 240 });
            settings.set("sidebar-collapsed", collapsed);
        }
    });
    let collapsed = Rc::new(Cell::new(settings.get("sidebar-collapsed").unwrap_or(false)));
    collapse(collapsed.get());
    toggle.connect_clicked(move |_| {
        collapsed.set(!collapsed.get());
        collapse(collapsed.get());
    });

    // Tables
    let processes = Table::new("processes", lists::PROCESS_COLUMNS, ("cpu", true), &settings);
    processes.set_menu(&process_menu(true));
    let users = Table::new("users", lists::USER_COLUMNS, ("name", false), &settings);
    users.set_menu(&process_menu(true));
    let details = Table::new("details", lists::DETAIL_COLUMNS, ("name", false), &settings);
    details.set_menu(&process_menu(false));
    let history = Table::new("history", history::COLUMNS, ("time", true), &settings);
    let startup = Table::new("startup", startup::COLUMNS, ("name", false), &settings);
    let startup_menu = gio::Menu::new();
    startup_menu.append(Some("Enable"), Some("win.startup-enable"));
    startup_menu.append(Some("Disable"), Some("win.startup-disable"));
    startup.set_menu(&startup_menu);
    let services = Table::new("services", services::COLUMNS, ("name", false), &settings);
    let service_menu = gio::Menu::new();
    for (label, action) in [("Start", "start"), ("Stop", "stop"), ("Restart", "restart"), ("Go to details", "go-to-details")] {
        service_menu.append(Some(label), Some(&format!("win.{action}")));
    }
    services.set_menu(&service_menu);

    let hardware = Hardware::detect();
    let performance = Rc::new(Performance::new(&hardware, gpu::detect()));
    let sensors = Sensors::new();

    // Pages
    let run = || button(icons::RUN, "Run new task", "win.run").upcast::<gtk::Widget>();
    let end = || button(icons::END, "End task", "win.end").upcast::<gtk::Widget>();
    let line = || separator().upcast::<gtk::Widget>();
    let speed_menu = gio::Menu::new();
    choices(&speed_menu, "Update speed", "win.interval", &SPEEDS);
    let process_more = gio::Menu::new();
    choices(&process_more, "View", "win.view", &VIEWS);
    choices(&process_more, "Update speed", "win.interval", &SPEEDS);
    let performance_more = cpu_menu();
    choices(&performance_more, "Update speed", "win.interval", &SPEEDS);

    let note = |text: &str| {
        let label = gtk::Label::builder().label(text).xalign(0.0).wrap(true).build();
        let line = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["tm-note"]).build();
        line.append(&label);
        (line, label)
    };
    let (history_top, history_note) = note("");
    let clear = gtk::Button::builder().label("Delete usage history").action_name("win.clear-history").halign(gtk::Align::Start).build();
    history_top.append(&clear);
    let (startup_top, startup_note) = note("");
    startup_note.set_xalign(1.0);

    let stack = gtk::Stack::builder().hexpand(true).vexpand(true).css_classes(["tm-content"]).build();
    stack.set_overflow(gtk::Overflow::Hidden);
    let settings_page = settings_page(&settings);
    let efficiency = button(icons::LEAF, "Efficiency mode", "win.efficiency").upcast::<gtk::Widget>();
    let pages: [gtk::Box; 9] = [
        page("Processes", &[run(), line(), end(), efficiency], Some(&process_more), &[processes.root.upcast_ref()]),
        page("Performance", &[run()], Some(&performance_more), &[performance.root.upcast_ref()]),
        page("App history", &[run()], Some(&speed_menu), &[history_top.upcast_ref(), history.root.upcast_ref()]),
        page(
            "Startup apps",
            &[
                run(),
                line(),
                button(icons::CHECK, "Enable", "win.startup-enable").upcast(),
                button(icons::END, "Disable", "win.startup-disable").upcast(),
            ],
            None,
            &[startup_top.upcast_ref(), startup.root.upcast_ref()],
        ),
        page(
            "Users",
            &[
                run(),
                line(),
                button(icons::SIGN_OUT, "Sign out", "win.sign-out").upcast(),
                button(icons::USERS, "Manage user accounts", "win.manage-users").upcast(),
            ],
            Some(&speed_menu),
            &[users.root.upcast_ref()],
        ),
        page("Details", &[run(), line(), end()], Some(&speed_menu), &[details.root.upcast_ref()]),
        page(
            "Services",
            &[
                run(),
                line(),
                button(icons::PLAY, "Start", "win.start").upcast(),
                button(icons::STOP, "Stop", "win.stop").upcast(),
                button(icons::RESTART, "Restart", "win.restart").upcast(),
            ],
            None,
            &[services.root.upcast_ref()],
        ),
        page("Sensors", &[run()], Some(&speed_menu), &[sensors.widget().upcast_ref()]),
        page("Settings", &[], None, &[settings_page.upcast_ref()]),
    ];
    for ((name, ..), page) in PAGES.iter().zip(&pages) {
        stack.add_named(page, Some(name));
    }

    let body = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    body.append(&sidebar);
    body.append(&stack);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&handle);
    content.append(&body);
    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&content));
    window.set_content(Some(&toasts));

    let ui = Rc::new(Ui {
        window: window.clone(),
        toasts,
        stack,
        search,
        nav,
        processes,
        history,
        startup,
        users,
        details,
        services,
        performance,
        sensors,
        history_note,
        lists: RefCell::new(Lists::new()),
        record: RefCell::new(record),
        saved_at: Cell::new(Instant::now()),
        sampler: RefCell::new(Some(Sampler::default())),
        snapshot: RefCell::default(),
        service_list: RefCell::default(),
        installed_services: RefCell::default(),
        services_at: Cell::default(),
        view: Cell::new(View::parse(&settings.get::<String>("view").unwrap_or_default())),
        interval: Cell::new(settings.get("interval").filter(|s| [0, 1, 2, 5].contains(s)).unwrap_or(1)),
        timer: RefCell::default(),
        // SAFETY: sysconf has no preconditions.
        ticks_per_second: unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as u64,
        settings,
    });
    ui.connect();
    ui.add_actions();

    services::run(vec!["systemd-analyze".into(), "time".into()], move |out| {
        // "Startup finished in 3.350s (firmware) + …"; machines without UEFI timing leave it out.
        let time = out.ok().and_then(|t| Some(t.split(" (firmware)").next()?.rsplit(' ').next()?.to_owned()));
        if let Some(time) = time.filter(|t| t.ends_with('s') && t.starts_with(|c: char| c.is_ascii_digit())) {
            startup_note.set_text(&format!("Last BIOS time:  {time}"));
        }
    });

    let first: String = ui.settings.get("start-page").unwrap_or_default();
    let at = PAGES.iter().position(|(name, ..)| *name == first).unwrap_or(0);
    ui.nav[at].set_active(true);
    ui.schedule();
    ui.sample();
    window.present();
    // Typing should not go to the search box until it is asked for.
    gtk::prelude::GtkWindowExt::set_focus(&window, None::<&gtk::Widget>);
}

fn settings_page(settings: &Settings) -> gtk::ScrolledWindow {
    let group = adw::PreferencesGroup::new();
    let combo = |title: &str, subtitle: &str, entries: Vec<(&'static str, &'static str)>, key: &'static str, default: &'static str, f: Box<dyn Fn(&str, &gtk::Widget)>| {
        let names: Vec<&str> = entries.iter().map(|(label, _)| *label).collect();
        let row = adw::ComboRow::builder().title(title).subtitle(subtitle).model(&gtk::StringList::new(&names)).build();
        // The menus change the same settings, so look again whenever the page is opened.
        let (store, values) = (settings.clone(), entries.clone());
        row.connect_map(move |row| {
            let current = store.get::<String>(key).unwrap_or_else(|| default.to_owned());
            row.set_selected(values.iter().position(|(_, v)| *v == current).unwrap_or(0) as u32);
        });
        row.connect_selected_notify(move |row| {
            if let Some((_, value)) = entries.get(row.selected() as usize) {
                f(value, row.upcast_ref());
            }
        });
        group.add(&row);
    };
    let action = |name: &'static str| -> Box<dyn Fn(&str, &gtk::Widget)> {
        Box::new(move |value, widget| {
            let _ = widget.activate_action(name, Some(&value.to_variant()));
        })
    };
    let store = settings.clone();
    combo(
        "Default start page",
        "Shown when Task Manager opens",
        PAGES[..8].iter().map(|(name, title, _)| (*title, *name)).collect(),
        "start-page",
        "processes",
        Box::new(move |value, _| store.set("start-page", value)),
    );
    combo("Real time update speed", "Also decides how much time the graphs cover", SPEEDS.to_vec(), "interval", "1", action("win.interval"));
    combo("Process list", "How the Processes page is arranged", VIEWS.to_vec(), "view", "groups", action("win.view"));
    let clamp = adw::Clamp::builder().maximum_size(720).child(&group).css_classes(["tm-settings"]).build();
    gtk::ScrolledWindow::builder().child(&clamp).vexpand(true).build()
}

impl Ui {
    fn page(&self) -> String {
        self.stack.visible_child_name().map(|n| n.to_string()).unwrap_or_default()
    }

    /// The table on the current page.
    fn table(&self) -> Option<&Table> {
        match self.page().as_str() {
            "processes" => Some(&self.processes),
            "history" => Some(&self.history),
            "startup" => Some(&self.startup),
            "users" => Some(&self.users),
            "details" => Some(&self.details),
            "services" => Some(&self.services),
            _ => None,
        }
    }

    fn tables(&self) -> [&Table; 6] {
        [&self.processes, &self.history, &self.startup, &self.users, &self.details, &self.services]
    }

    fn selected(&self) -> Option<Spec> {
        self.table()?.selected().map(|row| row.spec().clone())
    }

    fn toast(&self, text: &str) {
        self.toasts.add_toast(adw::Toast::builder().title(glib::markup_escape_text(text)).build());
    }

    fn connect(self: &Rc<Self>) {
        for (button, (name, ..)) in self.nav.iter().zip(PAGES) {
            let ui = Rc::downgrade(self);
            button.connect_toggled(move |button| {
                if let Some(ui) = ui.upgrade().filter(|_| button.is_active()) {
                    ui.stack.set_visible_child_name(name);
                    ui.opened();
                }
            });
        }
        for table in self.tables() {
            let ui = Rc::downgrade(self);
            table.connect_selected(move || {
                if let Some(ui) = ui.upgrade() {
                    ui.update_actions();
                }
            });
        }
        let ui = Rc::downgrade(self);
        self.search.connect_search_changed(move |_| {
            if let Some(ui) = ui.upgrade() {
                ui.render();
            }
        });
        // The window owns the user interface: it lives until the window is gone.
        let ui = RefCell::new(Some(self.clone()));
        self.window.connect_close_request(move |window| {
            if let Some(ui) = ui.take() {
                if let Some(timer) = ui.timer.take() {
                    timer.remove();
                }
                ui.record.borrow().save();
                let (width, height) = window.default_size();
                ui.settings.set("width", width);
                ui.settings.set("height", height);
                ui.settings.set("maximized", window.is_maximized());
                ui.tables().iter().for_each(|t| t.drop_menu());
                ui.performance.drop_menu();
            }
            glib::Propagation::Proceed
        });
    }

    fn opened(self: &Rc<Self>) {
        self.search.set_visible(self.table().is_some());
        match self.page().as_str() {
            "services" => self.load_services(),
            "sensors" => self.sensors.update(),
            _ => {}
        }
        self.render();
        self.update_actions();
    }

    fn schedule(self: &Rc<Self>) {
        if let Some(timer) = self.timer.take() {
            timer.remove();
        }
        let secs = self.interval.get();
        if secs == 0 {
            return;
        }
        self.performance.set_interval(secs);
        let ui = Rc::downgrade(self);
        let timer = glib::timeout_add_local(Duration::from_secs(secs as u64), move || match ui.upgrade() {
            Some(ui) => {
                ui.sample();
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
        self.timer.replace(Some(timer));
    }

    /// Takes a sample on a worker thread; skipped while the previous one is still being taken.
    fn sample(self: &Rc<Self>) {
        let Some(mut sampler) = self.sampler.take() else { return };
        let ui = Rc::downgrade(self);
        let task = gio::spawn_blocking(move || {
            let snapshot = sampler.sample();
            (sampler, snapshot)
        });
        glib::spawn_future_local(async move {
            let result = task.await;
            let Some(ui) = ui.upgrade() else { return };
            match result {
                Ok((sampler, snapshot)) => {
                    ui.sampler.replace(Some(sampler));
                    ui.receive(snapshot);
                }
                // Start over rather than stop updating for good.
                Err(_) => {
                    ui.sampler.replace(Some(Sampler::default()));
                }
            }
        });
        self.performance.poll_gpu(self.page() == "performance");
    }

    fn receive(self: &Rc<Self>, snapshot: Snapshot) {
        // The first sample has nothing to be compared with, so it carries no rates.
        if self.snapshot.borrow().is_some() {
            self.performance.update(&snapshot.system, snapshot.procs.len());
        }
        {
            let mut record = self.record.borrow_mut();
            record.add(&snapshot.procs);
            if self.saved_at.get().elapsed().as_secs() >= 60 {
                self.saved_at.set(Instant::now());
                record.save();
            }
        }
        self.snapshot.replace(Some(snapshot));
        match self.page().as_str() {
            "sensors" => self.sensors.update(),
            "services" if self.services_at.get().is_some_and(|t| t.elapsed().as_secs() >= 5) => self.load_services(),
            _ => {}
        }
        self.render();
    }

    fn load_services(self: &Rc<Self>) {
        self.services_at.set(Some(Instant::now()));
        let ui = Rc::downgrade(self);
        services::load(self.installed_services.borrow().clone().unwrap_or_default(), move |result| {
            let Some(ui) = ui.upgrade() else { return };
            match result {
                Ok(list) => {
                    ui.service_list.replace(list);
                    if ui.page() == "services" {
                        ui.render();
                        ui.update_actions();
                    }
                    ui.load_installed_services();
                }
                Err(e) => ui.toast(&format!("Could not read services: {e}")),
            }
        });
    }

    /// Adds the services that are installed but not loaded, after the running ones are on screen.
    fn load_installed_services(self: &Rc<Self>) {
        if self.installed_services.borrow().is_some() {
            return;
        }
        self.installed_services.replace(Some(String::new()));
        let ui = Rc::downgrade(self);
        services::installed(move |names| {
            if let Some(ui) = ui.upgrade() {
                ui.installed_services.replace(Some(names.unwrap_or_default()));
                ui.load_services();
            }
        });
    }

    /// Fills the visible page; the others catch up when they are opened.
    fn render(&self) {
        let snapshot = self.snapshot.borrow();
        let Some(snapshot) = snapshot.as_ref() else { return };
        let query = self.search.text().trim().to_lowercase();
        let mut lists = self.lists.borrow_mut();
        let page = self.page();
        match page.as_str() {
            "processes" => {
                let view = self.view.get();
                self.processes.set_autoexpand(view == View::Tree);
                self.processes.update(filter(lists.processes(snapshot, view), &query));
            }
            "users" => self.users.update(filter(lists.users(snapshot), &query)),
            "details" => self.details.update(filter(lists.details(snapshot, self.ticks_per_second), &query)),
            "history" => {
                let record = self.record.borrow();
                self.history_note.set_text(&format!(
                    "Resource usage since {}, recorded by this app. Network counts TCP traffic of your own apps while Task Manager is open.",
                    record.since()
                ));
                self.history.update(filter(record.rows(&mut lists, self.ticks_per_second), &query));
            }
            "startup" => self.startup.update(filter(startup::rows(&startup::list()), &query)),
            "services" => self.services.update(filter(services::rows(&self.service_list.borrow()), &query)),
            _ => {}
        }
        if let Some(table) = [("processes", &self.processes), ("users", &self.users)].into_iter().find(|t| t.0 == page).map(|t| t.1) {
            let s = &snapshot.system;
            table.set_total("cpu", &format!("{:.0}%", s.cpu.total));
            table.set_total("memory", &format!("{:.0}%", s.memory.percent()));
            let busiest = s.disks.iter().map(|d| d.active).fold(0.0, f64::max);
            table.set_total("disk", &format!("{busiest:.0}%"));
            // A share needs the link speed, which Wi-Fi drivers do not report.
            let up: Vec<_> = s.nets.iter().filter(|n| n.up).collect();
            let traffic: f64 = up.iter().map(|n| n.send + n.receive).sum();
            let share = up.iter().map(|n| n.speed.map(|v| n.send.max(n.receive) * 100.0 / v)).try_fold(0.0, |a: f64, v| Some(a.max(v?)));
            table.set_total("network", &match share {
                Some(share) => format!("{share:.0}%"),
                None => fmt::net_rate(traffic),
            });
        }
    }

    fn enable(&self, name: &str, enabled: bool) {
        if let Some(action) = self.window.lookup_action(name).and_downcast::<gio::SimpleAction>() {
            action.set_enabled(enabled);
        }
    }

    fn update_actions(&self) {
        let page = self.page();
        let spec = self.selected().unwrap_or_default();
        let on_processes = ["processes", "users", "details"].contains(&page.as_str()) && !spec.pids.is_empty();
        for name in ["end", "kill", "pause", "resume", "priority"] {
            self.enable(name, on_processes);
        }
        self.enable("open-location", on_processes);
        self.enable("go-to-details", !spec.pids.is_empty());
        self.enable("efficiency", on_processes && !spec.units.is_empty());
        let status = |column: usize| spec.cells.get(column).map(|c| c.text.as_str()).unwrap_or_default();
        self.enable("startup-enable", page == "startup" && status(2) == "Disabled");
        self.enable("startup-disable", page == "startup" && status(2) == "Enabled");
        let service = page == "services" && !spec.key.is_empty();
        let runs = ["Running", "Completed", "Starting"].contains(&status(3));
        self.enable("start", service && !runs);
        self.enable("stop", service && runs);
        self.enable("restart", service && runs);
        self.enable("sign-out", page == "users" && self.selected_person().is_some());
    }

    /// The person whose row is selected on the Users page; system accounts have nobody to sign out.
    fn selected_person(&self) -> Option<String> {
        let spec = self.selected()?;
        let name = spec.key.strip_prefix('u')?;
        let snapshot = self.snapshot.borrow();
        let known = snapshot.as_ref()?.procs.iter().any(|p| p.id.user == name && lists::is_person(p.id.uid));
        known.then(|| name.to_owned())
    }

    fn confirm(self: &Rc<Self>, heading: &str, body: &str, verb: &str, f: impl FnOnce(&Rc<Self>) + 'static) {
        let dialog = adw::AlertDialog::new(Some(heading), Some(body));
        dialog.add_responses(&[("cancel", "Cancel"), ("ok", verb)]);
        dialog.set_response_appearance("ok", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        let ui = self.clone();
        dialog.choose(&self.window, None::<&gio::Cancellable>, move |response| {
            if response == "ok" {
                f(&ui);
            }
        });
    }

    /// Does something to every process of the selected row and reports the first failure.
    fn each(&self, pids: &[Pid], what: &str, f: impl Fn(Pid) -> Result<(), String>) {
        let errors: Vec<String> = pids.iter().filter_map(|&p| f(p).err()).collect();
        if let Some(first) = errors.first() {
            self.toast(&format!("Could not {what} {} of {} processes: {first}", errors.len(), pids.len()));
        }
    }

    fn end(self: &Rc<Self>, sig: libc::c_int, verb: &'static str) {
        let Some(spec) = self.selected().filter(|s| !s.pids.is_empty()) else { return };
        let what = match spec.pids.as_slice() {
            [(pid, _)] => format!("PID {pid}."),
            pids => format!("{} processes will be affected.", pids.len()),
        };
        let name = spec.cells.first().map(|c| c.text.clone()).unwrap_or_default();
        self.confirm(&format!("{verb} “{name}”?"), &format!("{what} Unsaved work may be lost."), verb, move |ui| {
            ui.each(&spec.pids, "end", |p| signal(p, sig));
        });
    }

    /// Runs a command and reports only failures; a dismissed password prompt is one of them.
    fn command(self: &Rc<Self>, args: &[&str], then: impl FnOnce(&Rc<Self>) + 'static) {
        let ui = self.clone();
        services::run(args.iter().map(|a| a.to_string()).collect(), move |result| {
            if let Err(e) = result {
                ui.toast(&e);
            }
            then(&ui);
        });
    }

    fn toggle_efficiency(self: &Rc<Self>) {
        let Some(spec) = self.selected() else { return };
        // An empty value returns the unit to its default weight.
        let weight = if spec.efficient { "CPUWeight=".to_owned() } else { format!("CPUWeight={EFFICIENT_WEIGHT}") };
        for unit in &spec.units {
            self.command(&["systemctl", "--user", "set-property", "--runtime", unit, &weight], |ui| ui.sample());
        }
    }

    fn change_startup(self: &Rc<Self>, enable: bool) {
        let Some(spec) = self.selected() else { return };
        if let Err(e) = startup::set_enabled(&spec.key, enable) {
            self.toast(&format!("Could not change “{}”: {e}", spec.cells[0].text));
        }
        self.render();
        self.update_actions();
    }

    fn change_service(self: &Rc<Self>, verb: &'static str) {
        let Some(spec) = self.selected() else { return };
        let unit = format!("{}.service", spec.key);
        let go = move |ui: &Rc<Self>| ui.command(&["systemctl", verb, "--", &unit], |ui| ui.load_services());
        if verb == "start" {
            go(self);
        } else {
            let title = if verb == "stop" { "Stop" } else { "Restart" };
            self.confirm(
                &format!("{title} “{}”?", spec.key),
                "Programs that depend on this service may stop working.",
                title,
                go,
            );
        }
    }

    fn go_to_details(self: &Rc<Self>) {
        let Some((pid, _)) = self.selected().and_then(|s| s.pids.first().copied()) else { return };
        self.search.set_text("");
        if let Some(at) = PAGES.iter().position(|(name, ..)| *name == "details") {
            self.nav[at].set_active(true);
        }
        self.details.select_pid(pid);
    }

    fn open_location(self: &Rc<Self>) {
        let Some((pid, _)) = self.selected().and_then(|s| s.pids.first().copied()) else { return };
        let exe = self.snapshot.borrow().as_ref().and_then(|s| s.procs.iter().find(|p| p.pid == pid)?.id.exe.clone());
        match exe.filter(|e| e.exists()) {
            Some(exe) => {
                let ui = self.clone();
                gtk::FileLauncher::new(Some(&gio::File::for_path(exe))).open_containing_folder(
                    Some(&self.window),
                    None::<&gio::Cancellable>,
                    move |result| {
                        if let Err(e) = result {
                            ui.toast(&format!("Could not open the folder: {e}"));
                        }
                    },
                );
            }
            None => self.toast("The program file of this process is not visible to you"),
        }
    }

    fn run_dialog(self: &Rc<Self>) {
        let entry = gtk::Entry::builder().placeholder_text("Command, file or address").activates_default(true).build();
        let admin = gtk::CheckButton::with_label("Create this task with administrative privileges");
        let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        content.append(&entry);
        content.append(&admin);
        let dialog = adw::AlertDialog::new(Some("Create new task"), None);
        dialog.set_extra_child(Some(&content));
        dialog.add_responses(&[("cancel", "Cancel"), ("ok", "OK")]);
        dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("ok"));
        dialog.set_close_response("cancel");
        let ui = self.clone();
        dialog.connect_response(Some("ok"), move |_, _| {
            let text = entry.text().trim().to_owned();
            if !text.is_empty() {
                if let Err(e) = launch(&text, admin.is_active()) {
                    ui.toast(&format!("Could not start “{text}”: {e}"));
                }
            }
        });
        dialog.present(Some(&self.window));
    }

    fn action(self: &Rc<Self>, name: &str, f: impl Fn(&Rc<Self>) + 'static) {
        let action = gio::SimpleAction::new(name, None);
        let ui = Rc::downgrade(self);
        action.connect_activate(move |_, _| {
            if let Some(ui) = ui.upgrade() {
                f(&ui);
            }
        });
        self.window.add_action(&action);
    }

    /// An action that picks one of several values and remembers it in the settings.
    fn choice(self: &Rc<Self>, name: &'static str, key: &'static str, initial: &str, f: impl Fn(&Rc<Self>, &str) + 'static) {
        let action = gio::SimpleAction::new_stateful(name, Some(glib::VariantTy::STRING), &initial.to_variant());
        let ui = Rc::downgrade(self);
        action.connect_activate(move |action, value| {
            if let (Some(ui), Some(value)) = (ui.upgrade(), value.and_then(|v| v.str())) {
                action.set_state(&value.to_variant());
                ui.settings.set(key, value);
                f(&ui, value);
            }
        });
        self.window.add_action(&action);
    }

    fn add_actions(self: &Rc<Self>) {
        self.action("run", |ui| ui.run_dialog());
        self.action("end", |ui| ui.end(libc::SIGTERM, "End"));
        self.action("kill", |ui| ui.end(libc::SIGKILL, "Force kill"));
        for (name, sig, what) in [("pause", libc::SIGSTOP, "pause"), ("resume", libc::SIGCONT, "resume")] {
            self.action(name, move |ui| {
                if let Some(spec) = ui.selected() {
                    ui.each(&spec.pids, what, |p| signal(p, sig));
                    ui.sample();
                }
            });
        }
        let priority = gio::SimpleAction::new("priority", Some(glib::VariantTy::INT32));
        let ui = Rc::downgrade(self);
        priority.connect_activate(move |_, nice| {
            let Some((ui, nice)) = ui.upgrade().zip(nice.and_then(|n| n.get::<i32>())) else { return };
            if let Some(spec) = ui.selected() {
                ui.each(&spec.pids, "change the priority of", |p| set_nice(p, nice));
            }
        });
        self.window.add_action(&priority);
        self.action("efficiency", |ui| ui.toggle_efficiency());
        self.action("go-to-details", |ui| ui.go_to_details());
        self.action("open-location", |ui| ui.open_location());
        self.action("startup-enable", |ui| ui.change_startup(true));
        self.action("startup-disable", |ui| ui.change_startup(false));
        for verb in ["start", "stop", "restart"] {
            self.action(verb, move |ui| ui.change_service(verb));
        }
        self.action("clear-history", |ui| {
            ui.confirm("Delete usage history?", "The recorded CPU times and network traffic will be lost.", "Delete", |ui| {
                ui.record.borrow_mut().clear();
                ui.render();
            });
        });
        self.action("sign-out", |ui| {
            let Some(name) = ui.selected_person() else { return };
            ui.confirm(
                &format!("Sign out “{name}”?"),
                "Every program of this user will be closed and unsaved work will be lost.",
                "Sign out",
                move |ui| ui.command(&["loginctl", "terminate-user", &name], |_| {}),
            );
        });
        self.action("manage-users", |ui| {
            let tools: [&[&str]; 3] =
                [&["systemsettings", "kcm_users"], &["gnome-control-center", "system", "users"], &["users-admin"]];
            match tools.iter().find(|t| glib::find_program_in_path(t[0]).is_some()) {
                Some(tool) => {
                    if let Err(e) = launch(&tool.join(" "), false) {
                        ui.toast(&format!("Could not open user settings: {e}"));
                    }
                }
                None => ui.toast("No user settings program was found"),
            }
        });

        let get = |key: &str, default: &str| self.settings.get::<String>(key).unwrap_or_else(|| default.to_owned());
        self.choice("interval", "interval", &self.interval.get().to_string(), |ui, value| {
            ui.interval.set(value.parse().unwrap_or(1));
            ui.schedule();
        });
        self.choice("view", "view", &get("view", "groups"), |ui, value| {
            ui.view.set(View::parse(value));
            ui.render();
        });
        let mode = get("cpu-graph", "overall");
        self.performance.set_cpu_graph(&mode);
        self.choice("cpu-graph", "cpu-graph", &mode, |ui, value| ui.performance.set_cpu_graph(value));
        let kernel = self.settings.get("kernel-times").unwrap_or(false);
        self.performance.show_kernel_times(kernel);
        let action = gio::SimpleAction::new_stateful("kernel-times", None, &kernel.to_variant());
        let ui = Rc::downgrade(self);
        action.connect_activate(move |action, _| {
            let show = !action.state().and_then(|s| s.get::<bool>()).unwrap_or(false);
            action.set_state(&show.to_variant());
            if let Some(ui) = ui.upgrade() {
                ui.settings.set("kernel-times", show);
                ui.performance.show_kernel_times(show);
            }
        });
        self.window.add_action(&action);

        let keys = gtk::ShortcutController::new();
        keys.set_scope(gtk::ShortcutScope::Managed);
        keys.add_shortcut(gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string("Delete"),
            Some(gtk::NamedAction::new("win.end")),
        ));
        keys.add_shortcut(gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string("<Control>n"),
            Some(gtk::NamedAction::new("win.run")),
        ));
        let ui = Rc::downgrade(self);
        keys.add_shortcut(gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string("<Control>f"),
            Some(gtk::CallbackAction::new(move |_, _| {
                if let Some(ui) = ui.upgrade() {
                    ui.search.grab_focus();
                }
                glib::Propagation::Stop
            })),
        ));
        self.window.add_controller(keys);
        self.update_actions();
    }
}

/// Opens files and addresses with their program and runs everything else as a command.
fn launch(text: &str, admin: bool) -> Result<(), String> {
    let context = gtk::gdk::Display::default().map(|d| d.app_launch_context());
    let error = |e: glib::Error| e.to_string();
    if !admin {
        if text.contains("://") {
            return gio::AppInfo::launch_default_for_uri(text, context.as_ref()).map_err(error);
        }
        let path = std::path::Path::new(text);
        let is_program = std::fs::metadata(path).is_ok_and(|m| m.is_file() && std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o111 != 0);
        if path.is_absolute() && path.exists() && !is_program {
            return gio::AppInfo::launch_default_for_uri(&gio::File::for_path(path).uri(), context.as_ref()).map_err(error);
        }
    }
    let command = if admin { format!("pkexec {text}") } else { text.to_owned() };
    // `%` would otherwise be taken for a desktop-file placeholder.
    let app = gio::AppInfo::create_from_commandline(command.replace('%', "%%"), None, gio::AppInfoCreateFlags::NONE)
        .map_err(error)?;
    app.launch(&[], context.as_ref()).map_err(error)
}
