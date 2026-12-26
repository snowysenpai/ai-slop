//! Taskbar, Start menu, quick settings and calendar of the Snowy desktop.

mod apps;
mod calendar;
mod clips;
mod config;
mod desktop;
mod emoji;
mod flyout;
mod glass;
mod link;
mod notify;
mod osd;
mod quick;
mod show;
mod snip;
mod start;
mod status;
mod switcher;
mod thumbs;
mod taskbar;
mod tray;

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use apps::Apps;
use config::Config;
use flyout::Flyout;
use link::Event;

/// What the parts of the shell share.
pub struct Shell {
    pub apps: RefCell<Apps>,
    pub config: RefCell<Config>,
    pub taskbars: taskbar::Taskbars,
    pub start: OnceCell<start::Start>,
    pub quick: OnceCell<Flyout>,
    pub calendar: OnceCell<Flyout>,
    pub tray: OnceCell<Rc<tray::Tray>>,
    pub clips: OnceCell<Rc<clips::Panel>>,
    pub switcher: OnceCell<Rc<switcher::Switcher>>,
    pub thumbs: OnceCell<Rc<thumbs::Thumbs>>,
}

impl Shell {
    fn flyouts(&self) -> impl Iterator<Item = &Flyout> {
        [
            self.start.get().map(|s| &*s.flyout),
            self.quick.get(),
            self.calendar.get(),
            self.tray.get().and_then(|t| t.flyout()),
            self.clips.get().map(|c| &c.flyout),
        ]
        .into_iter().flatten()
    }

    pub fn has_flyout(&self) -> bool {
        self.flyouts().any(Flyout::is_open)
    }

    pub fn close_flyouts(&self) {
        self.flyouts().for_each(Flyout::close);
        if let Some(thumbs) = self.thumbs.get() {
            thumbs.close();
        }
    }

    /// Opens one flyout and closes the others, or closes it if it is open there.
    pub fn toggle(&self, flyout: Option<&Flyout>, screen: Option<&gdk::Monitor>) {
        let Some(flyout) = flyout else { return };
        let open = flyout.is_open() && flyout.is_on(screen);
        self.close_flyouts();
        if !open {
            flyout.open(screen);
        }
    }

    pub fn launch(&self, app: &apps::App) {
        self.close_flyouts();
        app.launch();
    }

    /// Changes the pinned programs, then shows and saves the change.
    pub fn change_config(&self, change: impl FnOnce(&mut Config)) {
        change(&mut self.config.borrow_mut());
        self.config.borrow().save();
        self.refresh();
    }

    /// Gets Start ready, so that it opens at once.
    fn warm(&self) {
        if self.flyouts().any(Flyout::is_open) {
            return;
        }
        if let Some(start) = self.start.get() {
            start.flyout.warm();
        }
    }

    /// Shows the taskbars and panels as see-through as the user wants them.
    pub fn restyle(&self) {
        let glass = self.config.borrow().transparency.unwrap_or(true);
        self.flyouts().for_each(|flyout| flyout.set_glass(glass));
        if let Some(switcher) = self.switcher.get() {
            switcher.set_glass(glass);
        }
        if let Some(thumbs) = self.thumbs.get() {
            thumbs.set_glass(glass);
        }
        self.taskbars.restyle();
    }

    fn refresh(&self) {
        self.taskbars.refresh();
        if let Some(start) = self.start.get() {
            start.refresh();
        }
    }
}

/// Locks the screen when the computer goes to sleep or `loginctl lock-session` asks for it.
fn lock_on_sleep() {
    glib::spawn_future_local(async {
        let bus = match gio::bus_get_future(gio::BusType::System).await {
            Ok(bus) => bus,
            Err(err) => return eprintln!("the screen will not lock before sleep: {err}"),
        };
        for (interface, member) in [("org.freedesktop.login1.Manager", "PrepareForSleep"), ("org.freedesktop.login1.Session", "Lock")] {
            // Follows for as long as the shell runs.
            bus.signal_subscribe(
                Some("org.freedesktop.login1"),
                Some(interface),
                Some(member),
                None,
                None,
                gio::DBusSignalFlags::NONE,
                |_, _, _, _, _, args| {
                    // The first signal comes again with "false" after waking up.
                    if args.n_children() == 0 || args.child_value(0).get::<bool>() == Some(true) {
                        link::send(&link::Request::Lock);
                    }
                },
            );
        }
        // Dropping the connection would end the subscriptions.
        std::mem::forget(bus);
    });
}

fn build(app: &gtk::Application) {
    snowy_ui::init(include_str!("style.css"));

    let apps = Apps::load();
    let config = Config::load(&apps);
    let shell = Rc::new(Shell {
        apps: RefCell::new(apps),
        config: RefCell::new(config),
        taskbars: taskbar::Taskbars::default(),
        start: OnceCell::new(),
        quick: OnceCell::new(),
        calendar: OnceCell::new(),
        tray: OnceCell::new(),
        clips: OnceCell::new(),
        switcher: OnceCell::new(),
        thumbs: OnceCell::new(),
    });
    let osd = osd::Osd::start(app, shell.config.borrow().touchpad == Some(false));
    let status = status::Status::watch();
    let notes = notify::Notifications::start(app);
    configure(&notes, &shell.config.borrow());
    let weak = Rc::downgrade(&shell);
    notes.on_quiet.set(Box::new(move |quiet| {
        if let Some(shell) = weak.upgrade() {
            shell.change_config(|config| config.do_not_disturb = Some(quiet));
        }
    })).ok();
    let walls = Rc::new(RefCell::new(desktop::Desktops::default()));
    walls.borrow_mut().show(app, &shell);
    show::serve();
    shell.tray.set(tray::Tray::start(app)).ok();
    shell.taskbars.arrange(app, &shell, &status);
    shell.switcher.set(switcher::Switcher::new(app)).ok();
    shell.thumbs.set(thumbs::Thumbs::new(app)).ok();
    shell.start.set(start::Start::new(app, &shell)).ok();
    shell.clips.set(clips::Panel::new(app)).ok();
    shell.quick.set(quick::build(app, &shell, &status)).ok();
    shell.calendar.set(calendar::build(app, &notes)).ok();
    if let Some(start) = shell.start.get() {
        let weak = Rc::downgrade(&shell);
        start.flyout.on_change(move || {
            if let Some(shell) = weak.upgrade() {
                shell.taskbars.restyle();
            }
        });
    }
    shell.restyle();
    let weak = Rc::downgrade(&shell);
    glib::timeout_add_seconds_local_once(2, move || {
        if let Some(shell) = weak.upgrade() {
            shell.warm();
        }
    });
    lock_on_sleep();

    let monitor = gio::AppInfoMonitor::get();
    let weak = Rc::downgrade(&shell);
    let waiting = Rc::new(Cell::new(false));
    monitor.connect_changed(move |_| {
        // A system update changes hundreds of programs in a row.
        if waiting.replace(true) {
            return;
        }
        let (weak, waiting) = (weak.clone(), waiting.clone());
        glib::timeout_add_seconds_local_once(3, move || {
            waiting.set(false);
            if let Some(shell) = weak.upgrade() {
                shell.apps.replace(Apps::load());
                shell.refresh();
                shell.warm();
            }
        });
    });
    if let Some(display) = gdk::Display::default() {
        let (app, weak, walls, status) = (app.clone(), Rc::downgrade(&shell), walls.clone(), status.clone());
        display.monitors().connect_items_changed(move |_, _, _, _| {
            if let Some(shell) = weak.upgrade() {
                // They may be on a screen that is gone.
                shell.close_flyouts();
                shell.taskbars.arrange(&app, &shell, &status);
                walls.borrow_mut().show(&app, &shell);
            }
        });
    }
    let watched = watch_config(app, &shell, walls.clone(), &notes, &status, &osd);

    let numbers: RefCell<Vec<String>> = RefCell::default();
    let arranged = Rc::new(Cell::new(false));
    tell_ready(app, arranged.clone());
    let app = app.clone();
    link::listen(move |event| {
        // Hold the monitors as well, which stop reporting when dropped.
        let _ = (&monitor, &watched);
        match event {
            Event::Windows(windows) => {
                shell.taskbars.set_windows(windows);
                if let Some(thumbs) = shell.thumbs.get() {
                    thumbs.update();
                }
            }
            Event::Sizes(sizes) => {
                if let Some(thumbs) = shell.thumbs.get() {
                    thumbs.set_sizes(&sizes, &shell.apps.borrow());
                }
            }
            Event::Maximized(screens) => shell.taskbars.set_maximized(screens),
            Event::Switching(now) => {
                if now.is_some() {
                    shell.close_flyouts();
                }
                if let Some(switcher) = shell.switcher.get() {
                    switcher.set(now, &shell.taskbars.windows(), &shell.apps.borrow());
                }
            }
            Event::Elsewhere => shell.close_flyouts(),
            Event::Screens { screens, main } => {
                *numbers.borrow_mut() = screens.into_iter().map(|s| s.name).collect();
                if desktop::set_main(main) {
                    shell.taskbars.arrange(&app, &shell, &status);
                    walls.borrow_mut().show(&app, &shell);
                }
                arranged.set(true);
            }
            Event::Identify => osd::identify(&app, &numbers.borrow()),
            Event::Touchpad(wish) => {
                let on = wish.unwrap_or(!shell.config.borrow().touchpad.unwrap_or(true));
                shell.change_config(|config| config.touchpad = Some(on));
                link::send(&link::Request::ReloadInput);
                osd.show_touchpad(on);
            }
            Event::Brightness(step) => quick::change_brightness(step),
            Event::Captured { front, cut, others } => {
                shell.close_flyouts();
                snip::captured(&app, &notes, front, cut, others);
            }
            Event::Clips { open, clips, caret } => {
                if let Some(panel) = shell.clips.get() {
                    panel.fill(clips);
                    if let Some(page) = open {
                        panel.shortcut(&shell, &page, caret);
                    }
                }
            }
            Event::Night { night } => quick::show_night(night),
            Event::Layouts(layouts) => {
                // Not at the start, only when the user switched.
                let old = shell.taskbars.set_layouts(layouts.clone());
                if old.names == layouts.names && old.active != layouts.active {
                    osd.show_layout(&shell.taskbars.layout_name(layouts.active));
                }
            }
            Event::Start => shell.toggle(shell.start.get().map(|s| &*s.flyout), None),
        }
    });
}

/// Tells the compositor when every screen has its picture and its taskbar, so that it takes the welcome screen away.
/// `arranged` turns true once the compositor told about the screens, as the windows are made anew for that.
fn tell_ready(app: &gtk::Application, arranged: Rc<Cell<bool>>) {
    let app = app.clone();
    let mut known: Vec<(gtk::Window, Rc<Cell<u32>>)> = Vec::new();
    glib::timeout_add_local(Duration::from_millis(30), move || {
        if !arranged.get() {
            return glib::ControlFlow::Continue;
        }
        let windows: Vec<gtk::Window> = app.windows().into_iter().filter(|w| w.is_visible()).collect();
        known.retain(|(window, _)| windows.contains(window));
        for window in windows {
            if known.iter().any(|(w, _)| *w == window) {
                continue;
            }
            let frames = Rc::new(Cell::new(0));
            known.push((window.clone(), frames.clone()));
            window.add_tick_callback(move |_, _| {
                frames.set(frames.get() + 1);
                if frames.get() < 3 { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
            });
        }
        // The third frame begins after the first two were drawn.
        if known.is_empty() || known.iter().any(|(_, frames)| frames.get() < 3) {
            return glib::ControlFlow::Continue;
        }
        // For what is asked of other programs, such as the network.
        glib::timeout_add_local_once(Duration::from_millis(200), || link::send(&link::Request::Ready));
        glib::ControlFlow::Break
    });
}

fn configure(notes: &notify::Notifications, config: &Config) {
    notes.configure(config.do_not_disturb.unwrap_or(false), config.notification_seconds.unwrap_or(5));
}

/// Follows changes that the Settings program makes.
fn watch_config(
    app: &gtk::Application, shell: &Rc<Shell>, walls: Rc<RefCell<desktop::Desktops>>, notes: &Rc<notify::Notifications>,
    status: &Rc<status::Status>, osd: &Rc<osd::Osd>,
) -> Option<gio::FileMonitor> {
    let path = config::path();
    path.parent().map(std::fs::create_dir_all);
    let file = gio::File::for_path(&path);
    let monitor = match file.monitor_file(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE) {
        Ok(monitor) => monitor,
        Err(err) => {
            eprintln!("changed settings show after the next login: {err}");
            return None;
        }
    };
    let (app, weak, notes, status, osd) = (app.clone(), Rc::downgrade(shell), notes.clone(), status.clone(), osd.clone());
    monitor.connect_changed(move |_, _, _, _| {
        let Some(shell) = weak.upgrade() else { return };
        // In the middle of being replaced it does not exist, which is not a wish for the defaults.
        if !config::path().exists() {
            return;
        }
        let new = Config::load(&shell.apps.borrow());
        let old = shell.config.replace(new.clone());
        if old == new {
            return;
        }
        shell.restyle();
        // The slider for the taskbar writes often, and the rest need not flicker for it.
        if old.without_looks() == new.without_looks() {
            return;
        }
        let desktop = |c: &Config| (c.wallpaper.clone(), c.theme.clone(), c.desktop_icons);
        if desktop(&old) != desktop(&new) {
            walls.borrow_mut().show(&app, &shell);
        }
        configure(&notes, &new);
        snowy_ui::set_animations(new.animations.unwrap_or(true));
        // Most changes are not about these, but reading them again does no harm.
        link::send(&link::Request::ReloadInput);
        if old.touchpad != new.touchpad {
            osd.tell_touchpad(new.touchpad.unwrap_or(true));
        }
        if old.accent != new.accent {
            snowy_ui::set_accent(new.accent.as_deref());
        }
        if old.taskbar_everywhere != new.taskbar_everywhere {
            shell.taskbars.arrange(&app, &shell, &status);
        }
        shell.refresh();
    });
    Some(monitor)
}

fn main() -> glib::ExitCode {
    let app =
        gtk::Application::builder().application_id("org.snowytr.SnowyShell").flags(gio::ApplicationFlags::NON_UNIQUE).build();
    app.connect_activate(build);
    app.run()
}
