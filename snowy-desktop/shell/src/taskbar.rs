//! The bar at the bottom: Start, pinned and open programs, status and clock.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::{Rc, Weak};

use gtk::prelude::*;
use gtk::{gdk, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::config::{toggle, Config};
use crate::desktop::start;
use crate::flyout::{menu, menu_over, on_right_click, on_right_click_at};
use snowy_ui::glyph::{Battery, Glyph, GEAR, PULSE, SNOWFLAKE, UP};
use snowy_ui::look::{Look, Material};
use crate::glass::Glass;
use crate::link::{send, Layouts, Request, WindowInfo};
use snowy_ui::layouts::{self, Layout};
use crate::status::Status;
use crate::Shell;

/// One program on the bar, with all its windows.
struct Item {
    key: String,
    button: gtk::Button,
    windows: Rc<RefCell<Vec<WindowInfo>>>,
}

/// A bar on every screen, or only on the main one if the user wants that.
#[derive(Default)]
pub struct Taskbars {
    all: RefCell<Vec<Taskbar>>,
    windows: RefCell<Vec<WindowInfo>>,
    /// The screens with a maximized window.
    maximized: RefCell<Vec<String>>,
    layouts: RefCell<Layouts>,
    known: OnceCell<Vec<Layout>>,
    style: OnceCell<gtk::CssProvider>,
    css: RefCell<String>,
}

/// The states with a look of their own, as classes.
const STATES: [&str; 3] = ["usual", "maximized", "start-open"];

impl Taskbars {
    pub fn set_maximized(&self, screens: Vec<String>) {
        self.maximized.replace(screens);
        self.restyle();
    }

    pub fn restyle(&self) {
        let all = self.all.borrow();
        let Some(shell) = all.first().and_then(|bar| bar.shell.upgrade()) else { return };
        let config = shell.config.borrow();
        let see_through = config.transparency.unwrap_or(true);
        let read = |value: &Option<serde_json::Value>| value.as_ref().and_then(Look::read);
        let usual = read(&config.taskbar_look).unwrap_or_else(|| Look::new(Material::Normal));
        let looks = [usual.clone(), read(&config.taskbar_look_maximized).unwrap_or(usual.clone()), read(&config.taskbar_look_start).unwrap_or(usual)]
            .map(|look| if see_through || look.material != Material::Normal { look } else { Look::new(Material::Opaque) });

        let css: String = STATES
            .iter()
            .zip(&looks)
            .map(|(state, look)| {
                let line = if look.material == Material::Clear { "transparent" } else { "alpha(#ffffff, .09)" };
                format!("window.taskbar.{state} {{ background: {}; border-top-color: {line}; }}\n", look.css())
            })
            .collect();
        let style = self.style.get_or_init(|| {
            let provider = gtk::CssProvider::new();
            if let Some(display) = gdk::Display::default() {
                gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_USER + 3);
            }
            provider
        });
        if *self.css.borrow() != css {
            style.load_from_string(&css);
            self.css.replace(css);
        }

        let start = shell.start.get().map(|s| &*s.flyout).filter(|f| f.is_open());
        for bar in all.iter() {
            let maximized = bar.screen.connector().is_some_and(|c| self.maximized.borrow().iter().any(|m| *m == c));
            let state = if start.is_some_and(|f| f.is_on(Some(&bar.screen))) { 2 } else { usize::from(maximized) };
            for (index, class) in STATES.iter().enumerate() {
                if index == state {
                    bar.window.add_css_class(class);
                } else {
                    bar.window.remove_css_class(class);
                }
            }
            let look = &looks[state];
            bar.glass.set(look.is_blurred().then_some(look.material != Material::Blur));
        }
    }

    /// Adds bars to new screens and takes those away whose screen is gone.
    pub fn arrange(&self, app: &gtk::Application, shell: &Rc<Shell>, status: &Rc<Status>) {
        let everywhere = shell.config.borrow().taskbar_everywhere.unwrap_or(true);
        let screens: Vec<(gdk::Monitor, bool)> = crate::desktop::screens().into_iter().filter(|(_, main)| everywhere || *main).collect();
        self.all.borrow_mut().retain(|bar| {
            let stays = screens.iter().any(|(screen, _)| *screen == bar.screen);
            if !stays {
                bar.window.destroy();
            }
            stays
        });
        for (screen, main) in screens {
            if self.all.borrow().iter().all(|bar| bar.screen != screen) {
                self.all.borrow_mut().push(Taskbar::new(app, shell, status, &screen));
            }
            for bar in self.all.borrow().iter().filter(|bar| bar.screen == screen) {
                bar.main.set(main);
                bar.set_windows(self.windows.borrow().clone());
                self.show_layout(bar);
            }
        }
        self.restyle();
    }

    fn layout(&self, index: usize) -> Layout {
        let id = self.layouts.borrow().names.get(index).cloned().unwrap_or_default();
        layouts::find(self.known.get_or_init(layouts::all), &id)
    }

    pub fn layout_name(&self, index: usize) -> String {
        self.layout(index).name
    }

    /// Shows the language of the keyboard next to the clock if there are several. Returns those from before.
    pub fn set_layouts(&self, new: Layouts) -> Layouts {
        let old = self.layouts.replace(new);
        self.all.borrow().iter().for_each(|bar| self.show_layout(bar));
        old
    }

    fn show_layout(&self, bar: &Taskbar) {
        let (count, active) = (self.layouts.borrow().names.len(), self.layouts.borrow().active);
        bar.language.set_visible(count > 1);
        if count > 1 {
            let layout = self.layout(active);
            bar.language.set_label(&layout.code);
            bar.language.set_tooltip_text(Some(&format!("{}\n\nTo switch, press Windows + Space.", layout.name)));
        }
    }

    pub fn windows(&self) -> std::cell::Ref<'_, Vec<WindowInfo>> {
        self.windows.borrow()
    }

    pub fn set_windows(&self, windows: Vec<WindowInfo>) {
        self.all.borrow().iter().for_each(|bar| bar.set_windows(windows.clone()));
        self.windows.replace(windows);
    }

    pub fn refresh(&self) {
        self.all.borrow().iter().for_each(Taskbar::refresh);
    }
}

pub struct Taskbar {
    window: gtk::Window,
    glass: Rc<Glass>,
    screen: gdk::Monitor,
    /// On the main screen.
    main: Cell<bool>,
    shell: Weak<Shell>,
    items_box: gtk::Box,
    items: RefCell<Vec<Item>>,
    windows: RefCell<Vec<WindowInfo>>,
    bar: gtk::CenterBox,
    middle: gtk::Box,
    clock: gtk::Label,
    language: gtk::Button,
}

impl Taskbar {
    pub fn new(app: &gtk::Application, shell: &Rc<Shell>, status: &Rc<Status>, screen: &gdk::Monitor) -> Self {
        let window = gtk::Window::builder().application(app).css_classes(["taskbar"]).height_request(48).build();
        window.init_layer_shell();
        window.set_namespace(Some("taskbar"));
        window.set_layer(Layer::Top);
        window.set_monitor(Some(screen));
        window.set_keyboard_mode(KeyboardMode::None);
        for edge in [Edge::Bottom, Edge::Left, Edge::Right] {
            window.set_anchor(edge, true);
        }
        window.auto_exclusive_zone_enable();

        let snowflake = gtk::Button::builder()
            .child(&Glyph::with_width(SNOWFLAKE, 24, 1.3).area)
            .css_classes(["item", "start"])
            .tooltip_text("Start")
            .build();
        snowflake.connect_clicked(with(shell, screen, |shell, screen| shell.toggle(shell.start.get().map(|s| &*s.flyout), Some(screen))));
        let items_box = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        let middle = gtk::Box::builder().spacing(4).valign(gtk::Align::Center).build();
        middle.append(&snowflake);
        middle.append(&items_box);

        let bar = gtk::CenterBox::new();
        let clock = gtk::Label::builder().justify(gtk::Justification::Right).build();
        let arrow =
            gtk::Button::builder().child(&Glyph::new(UP, 14).area).css_classes(["status"]).tooltip_text("Show hidden icons").build();
        arrow.connect_clicked(with(shell, screen, |shell, screen| {
            shell.toggle(shell.tray.get().and_then(|t| t.flyout()), Some(screen));
        }));
        let language = gtk::Button::builder().css_classes(["status"]).visible(false).build();
        let weak = Rc::downgrade(shell);
        language.connect_clicked(move |button| {
            let Some(shell) = weak.upgrade() else { return };
            shell.close_flyouts();
            let count = shell.taskbars.layouts.borrow().names.len();
            let mut entries: Vec<(String, Box<dyn Fn()>)> = Vec::new();
            for index in 0..count {
                entries.push((shell.taskbars.layout_name(index), Box::new(move || send(&Request::UseLayout(index)))));
            }
            entries.push((String::new(), Box::new(|| {})));
            entries.push(("Keyboard settings".into(), Box::new(|| start("snowy-settings", &["typing"]))));
            menu(button, entries);
        });
        if let Some(tray) = shell.tray.get() {
            tray.add_arrow(&arrow);
        }
        bar.set_end_widget(Some(&status_area(shell, status, screen, &arrow, &language, &clock)));
        window.set_child(Some(&bar));
        // The buttons of programs have menus of their own.
        let weak = Rc::downgrade(shell);
        on_right_click_at(&bar, glib::clone!(
            #[weak]
            bar,
            move |x| {
                if let Some(shell) = weak.upgrade() {
                    shell.close_flyouts();
                }
                menu_over(&bar, x, vec![
                    (PULSE, "Task Manager", Box::new(|| snowy_ui::run(&["sh", "-c", "exec $(command -v task-manager-ubuntu || command -v plasma-systemmonitor || echo gnome-system-monitor)"]))),
                    (GEAR, "Taskbar settings", Box::new(|| start("snowy-settings", &["taskbar"]))),
                ]);
            }
        ));
        let glass = Glass::new("taskbar", &window, vec![(window.clone().upcast(), 0.0)]);
        window.present();

        let taskbar = Self {
            glass,
            window,
            screen: screen.clone(),
            main: Cell::new(false),
            shell: Rc::downgrade(shell),
            items_box,
            items: RefCell::default(),
            windows: RefCell::default(),
            bar,
            middle,
            clock,
            language,
        };
        taskbar.apply(&shell.config.borrow());
        tick(&taskbar.clock, &Rc::downgrade(shell));
        taskbar.rebuild(shell);
        taskbar
    }

    fn apply(&self, config: &Config) {
        let left = config.taskbar_align.as_deref() == Some("left");
        self.bar.set_start_widget(gtk::Widget::NONE);
        self.bar.set_center_widget(gtk::Widget::NONE);
        if left {
            self.bar.set_start_widget(Some(&self.middle));
        } else {
            self.bar.set_center_widget(Some(&self.middle));
        }
        show_time(&self.clock, config);
    }

    pub fn set_windows(&self, windows: Vec<WindowInfo>) {
        self.windows.replace(windows);
        if let Some(shell) = self.shell.upgrade() {
            self.rebuild(&shell);
        }
    }

    /// Reads the programs again, for changed icons and pins.
    pub fn refresh(&self) {
        for item in self.items.take() {
            self.items_box.remove(&item.button);
            item.windows.take();
        }
        if let Some(shell) = self.shell.upgrade() {
            self.apply(&shell.config.borrow());
            self.rebuild(&shell);
        }
    }

    /// Keeps the buttons that stay, so that hovering and open menus survive a changed title.
    fn rebuild(&self, shell: &Rc<Shell>) {
        let apps = shell.apps.borrow();
        let pinned = shell.config.borrow().taskbar.clone();
        let windows = self.windows.borrow();
        let mut wanted: Vec<(String, Vec<WindowInfo>)> =
            pinned.into_iter().filter(|id| apps.get(id).is_some()).map(|id| (id, Vec::new())).collect();
        let config = shell.config.borrow();
        let everything = match config.taskbar_apps.as_deref() {
            Some("own") => false,
            Some("main") => self.main.get(),
            _ => true,
        };
        // The only taskbar has to show them all.
        let everything = everything || !config.taskbar_everywhere.unwrap_or(true);
        let screen = self.screen.connector().unwrap_or_default();
        for window in windows.iter().filter(|w| everything || w.output.is_empty() || w.output == screen.as_str()) {
            let key = apps.of_window(&window.app_id).map_or_else(|| window.app_id.clone(), |a| a.id.clone());
            match wanted.iter_mut().find(|(k, _)| *k == key) {
                Some((_, list)) => list.push(window.clone()),
                None => wanted.push((key, vec![window.clone()])),
            }
        }

        let mut items = self.items.borrow_mut();
        items.retain(|item| {
            let stays = wanted.iter().any(|(key, _)| *key == item.key);
            if !stays {
                self.items_box.remove(&item.button);
                item.windows.take();
            }
            stays
        });
        let mut before: Option<gtk::Button> = None;
        for (key, list) in wanted {
            let index = items.iter().position(|i| i.key == key).unwrap_or_else(|| {
                let item = self.create(shell, &key);
                self.items_box.append(&item.button);
                items.push(item);
                items.len() - 1
            });
            let item = &items[index];
            self.items_box.reorder_child_after(&item.button, before.as_ref());
            before = Some(item.button.clone());

            set_class(&item.button, "running", !list.is_empty());
            set_class(&item.button, "active", list.iter().any(|w| w.active));
            // Open ones show their windows instead.
            let tip = list.is_empty().then(|| apps.get(&key).map_or_else(|| key.clone(), |a| a.name.clone()));
            if item.button.tooltip_text().as_deref() != tip.as_deref() {
                item.button.set_tooltip_text(tip.as_deref());
            }
            item.windows.replace(list);
        }
    }

    fn create(&self, shell: &Rc<Shell>, key: &str) -> Item {
        let app = shell.apps.borrow().get(key).cloned();
        let icon = app.as_ref().map_or_else(
            || gtk::Image::builder().icon_name("application-x-executable").pixel_size(24).build(),
            |a| a.icon(24),
        );
        let mark = gtk::Box::builder().css_classes(["mark"]).halign(gtk::Align::Center).valign(gtk::Align::End).build();
        let content = gtk::Overlay::builder().child(&icon).build();
        content.add_overlay(&mark);
        let button = gtk::Button::builder().child(&content).css_classes(["item"]).build();
        let windows: Rc<RefCell<Vec<WindowInfo>>> = Rc::default();

        let motion = gtk::EventControllerMotion::new();
        let (list, weak, screen) = (windows.clone(), self.shell.clone(), self.screen.clone());
        motion.connect_enter(glib::clone!(
            #[weak]
            button,
            move |_, _, _| {
                let Some(shell) = weak.upgrade().filter(|s| !s.has_flyout()) else { return };
                if let Some(thumbs) = shell.thumbs.get() {
                    thumbs.enter(&button, &screen, &list);
                }
            }
        ));
        let weak = self.shell.clone();
        motion.connect_leave(move |_| {
            if let Some(thumbs) = weak.upgrade().and_then(|s| s.thumbs.get().cloned()) {
                thumbs.leave();
            }
        });
        button.add_controller(motion);

        let (list, clicked, screen) = (windows.clone(), app.clone(), self.screen.clone());
        let weak = self.shell.clone();
        button.connect_clicked(move |button| {
            let Some(shell) = weak.upgrade() else { return };
            let several = list.borrow().len() > 1;
            if let Some(thumbs) = shell.thumbs.get().filter(|_| several) {
                if !thumbs.shows(button) {
                    shell.close_flyouts();
                }
                return thumbs.open(button, &screen, &list);
            }
            shell.close_flyouts();
            let list = list.borrow();
            match list.as_slice() {
                [] => {
                    if let Some(app) = &clicked {
                        shell.launch(app);
                    }
                }
                [first, ..] => send(&Request::Toggle(first.id)),
            }
        });

        let (list, weak, id) = (windows.clone(), self.shell.clone(), key.to_owned());
        on_right_click(&button, glib::clone!(
            #[weak]
            button,
            move || {
                let Some(shell) = weak.upgrade() else { return };
                shell.close_flyouts();
                let mut entries: Vec<(String, Box<dyn Fn()>)> = Vec::new();
                if let Some(app) = app.clone() {
                    entries.push((app.name.clone(), Box::new(move || app.launch())));
                    let pinned = shell.config.borrow().taskbar.contains(&id);
                    let (weak, id) = (weak.clone(), id.clone());
                    let label = if pinned { "Unpin from taskbar" } else { "Pin to taskbar" };
                    entries.push((
                        label.into(),
                        Box::new(move || {
                            // The button may go away with this change, so its click has to end first.
                            let (weak, id) = (weak.clone(), id.clone());
                            glib::idle_add_local_once(move || {
                                if let Some(shell) = weak.upgrade() {
                                    shell.change_config(|c| toggle(&mut c.taskbar, &id));
                                }
                            });
                        }),
                    ));
                }
                let ids: Vec<u32> = list.borrow().iter().map(|w| w.id).collect();
                if !ids.is_empty() {
                    let label = if ids.len() == 1 { "Close window" } else { "Close all windows" };
                    entries.push((label.into(), Box::new(move || ids.iter().for_each(|id| send(&Request::Close(*id))))));
                }
                menu(&button, entries);
            }
        ));
        Item { key: key.to_owned(), button, windows }
    }
}

fn set_class(widget: &gtk::Button, class: &str, on: bool) {
    if on {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

/// A click handler that has the shell and the screen at hand, without keeping the shell alive.
fn with(
    shell: &Rc<Shell>, screen: &gdk::Monitor, action: impl Fn(&Rc<Shell>, &gdk::Monitor) + 'static,
) -> impl Fn(&gtk::Button) + 'static {
    let (weak, screen) = (Rc::downgrade(shell), screen.clone());
    move |_| {
        if let Some(shell) = weak.upgrade() {
            action(&shell, &screen);
        }
    }
}

fn status_area(
    shell: &Rc<Shell>, status: &Rc<Status>, screen: &gdk::Monitor, arrow: &gtk::Button, language: &gtk::Button, clock: &gtk::Label,
) -> gtk::Box {
    let network = Glyph::new(snowy_ui::glyph::OFFLINE, 16);
    let speaker = Glyph::new(snowy_ui::glyph::MUTED, 16);
    let battery = Battery::new();
    let icons = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    icons.append(&network.area);
    icons.append(&speaker.area);
    icons.append(&battery.area);
    let quick = gtk::Button::builder().child(&icons).css_classes(["status"]).build();
    quick.connect_clicked(with(shell, screen, |shell, screen| shell.toggle(shell.quick.get(), Some(screen))));
    let weak = quick.downgrade();
    status.listen(move |state| {
        let Some(quick) = weak.upgrade() else { return };
        network.set(state.network_glyph());
        speaker.set(state.speaker());
        battery.area.set_visible(state.battery.is_some());
        let mut tip = vec![if state.connection.is_empty() { "Not connected".to_owned() } else { state.connection.clone() }];
        if let Some(volume) = state.volume {
            tip.push(format!("Volume: {:.0}%{}", volume * 100.0, if state.muted { " (muted)" } else { "" }));
        }
        if let Some((percent, charging)) = state.battery {
            battery.set(percent, charging);
            tip.push(format!("Battery: {percent:.0}%{}", if charging { " (plugged in)" } else { "" }));
        }
        quick.set_tooltip_text(Some(&tip.join("\n")));
    });

    let time = gtk::Button::builder().child(clock).css_classes(["status"]).build();
    time.connect_clicked(with(shell, screen, |shell, screen| shell.toggle(shell.calendar.get(), Some(screen))));

    let desktop = gtk::Button::builder().css_classes(["desktop"]).tooltip_text("Show desktop").build();
    desktop.connect_clicked(with(shell, screen, |shell, _| {
        shell.close_flyouts();
        send(&Request::ShowDesktop);
    }));

    let area = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    area.append(arrow);
    area.append(language);
    area.append(&quick);
    area.append(&time);
    area.append(&desktop);
    area
}

fn show_time(clock: &gtk::Label, config: &Config) {
    let time = match (config.clock_24h.unwrap_or(true), config.clock_seconds.unwrap_or(false)) {
        (true, false) => "%H:%M",
        (true, true) => "%H:%M:%S",
        (false, false) => "%-I:%M %p",
        (false, true) => "%-I:%M:%S %p",
    };
    if let Ok(text) = glib::DateTime::now_local().and_then(|now| now.format(&format!("{time}\n%d.%m.%Y"))) {
        clock.set_label(&text);
    }
}

/// Shows the time and comes back when it changes next.
fn tick(clock: &gtk::Label, shell: &Weak<Shell>) {
    let Some(running) = shell.upgrade() else { return };
    let config = running.config.borrow();
    show_time(clock, &config);
    let left = glib::DateTime::now_local().map_or(10, |now| 60 - now.second().clamp(0, 59) as u32);
    // Waking up at least every ten seconds keeps it right after sleep or a changed clock.
    let wait = if config.clock_seconds.unwrap_or(false) { 1 } else { left.min(10) };
    let (weak, shell) = (clock.downgrade(), shell.clone());
    glib::timeout_add_seconds_local_once(wait, move || {
        if let Some(clock) = weak.upgrade() {
            tick(&clock, &shell);
        }
    });
}
