//! The lock screen: the time at first, then the password. The compositor hides everything before it starts this program
//! and starts it again if it ends without unlocking. Started by greetd, it is the login screen. With --welcome it only
//! shows who signed in, until the compositor ends it because the desktop is there.

mod greet;
mod link;
mod pam;
mod ring;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use gtk4_session_lock::Instance;
use greet::{Desktop, Person};
use snowy_ui::glyph::{Glyph, PERSON, POWER, RIGHT};
use snowy_ui::layouts::{self, Layout};

/// The parts of the lock screen on one monitor that change.
struct Screen {
    time: gtk::Label,
    date: gtk::Label,
    pages: gtk::Stack,
    entry: gtk::PasswordEntry,
    /// The password box, or the ring while it is checked.
    below: gtk::Stack,
    corners: [gtk::Box; 2],
    message: gtk::Label,
    name: gtk::Label,
    avatar: gtk::Box,
    people: gtk::Box,
    language: gtk::Button,
    desktop: gtk::Button,
    sheet: gtk::Box,
}

impl Screen {
    fn wait(&self, on: bool) {
        self.below.set_visible_child_name(if on { "ring" } else { "password" });
        self.sheet.set_visible(false);
        for corner in &self.corners {
            corner.set_visible(!on);
        }
    }
}

/// Who signs in to what. On the lock screen, only the user who locked it.
struct Choice {
    people: Vec<Person>,
    person: Cell<usize>,
    desktops: Vec<Desktop>,
    desktop: Cell<usize>,
}

impl Choice {
    fn new() -> Self {
        if !greet::active() || welcoming() {
            let user = glib::user_name().to_string_lossy().into_owned();
            let real = Some(glib::real_name().to_string_lossy().into_owned()).filter(|n| !n.is_empty() && n != "Unknown");
            let person = Person { picture: picture_of(&user), real: real.unwrap_or_else(|| user.clone()), user };
            return Self { people: vec![person], person: Cell::new(0), desktops: Vec::new(), desktop: Cell::new(0) };
        }
        let (user, desktop) = greet::last();
        let (people, desktops) = (greet::people(), greet::desktops());
        let person = people.iter().position(|p| Some(&p.user) == user.as_ref()).unwrap_or(0);
        let desktop = desktops.iter().position(|d| Some(&d.id) == desktop.as_ref()).unwrap_or(0);
        Self { people, person: Cell::new(person), desktops, desktop: Cell::new(desktop) }
    }

    fn who(&self) -> Option<&Person> {
        self.people.get(self.person.get())
    }
}

fn picture_of(user: &str) -> Option<PathBuf> {
    let path = PathBuf::from("/var/lib/AccountsService/icons").join(user);
    [path, glib::home_dir().join(".face.icon"), glib::home_dir().join(".face")].into_iter().find(|p| p.is_file())
}

fn wallpaper() -> Option<PathBuf> {
    // A picture of its own first, else the one of the desktop.
    ["lock_wallpaper", "wallpaper"].into_iter().find_map(|key| {
        let value = snowy_ui::setting(key)?;
        Some(PathBuf::from(value.as_str()?)).filter(|p| p.is_file())
    })
}

/// Shows the chosen person, everywhere.
fn show_person(screens: &Screens, choice: &Choice) {
    let Some(person) = choice.who() else { return };
    for screen in screens.borrow().iter() {
        while let Some(old) = screen.avatar.first_child() {
            screen.avatar.remove(&old);
        }
        screen.avatar.append(&avatar(person));
        screen.name.set_label(&person.real);
        screen.entry.set_text("");
        screen.message.set_label("");
        let mut index = 0;
        let mut next = screen.people.first_child();
        while let Some(button) = next {
            if index == choice.person.get() { button.add_css_class("on") } else { button.remove_css_class("on") }
            index += 1;
            next = button.next_sibling();
        }
    }
}

fn avatar(person: &Person) -> gtk::Widget {
    let avatar = match &person.picture {
        Some(path) => {
            let picture = gtk::Picture::for_filename(path);
            picture.set_content_fit(gtk::ContentFit::Cover);
            picture.upcast::<gtk::Widget>()
        }
        None => {
            let person = gtk::CenterBox::new();
            person.set_center_widget(Some(&Glyph::with_width(PERSON, 90, 0.7).area));
            person.upcast()
        }
    };
    avatar.set_size_request(180, 180);
    avatar.set_hexpand(false);
    avatar
}

/// Opens a list above the buttons at the bottom, or closes it. It is part of the window, as a lock screen cannot count
/// on menus of its own.
fn show_list(sheet: &gtk::Box, name: &str, entries: Vec<(String, Box<dyn Fn()>)>) {
    let again = sheet.is_visible() && sheet.widget_name() == name;
    sheet.set_visible(!again);
    sheet.set_widget_name(name);
    while let Some(old) = sheet.first_child() {
        sheet.remove(&old);
    }
    for (text, action) in entries {
        let entry = gtk::Button::builder().child(&gtk::Label::builder().label(text).xalign(0.0).build()).css_classes(["person"]).build();
        entry.connect_clicked(glib::clone!(#[weak] sheet, move |_| {
            sheet.set_visible(false);
            action();
        }));
        sheet.append(&entry);
    }
}

fn build_screen(window: &gtk::Window, all: &Screens, choice: &Rc<Choice>, submit: impl Fn(String) + 'static) -> Screen {
    let vertical = |class: &str| {
        gtk::Box::builder().orientation(gtk::Orientation::Vertical).halign(gtk::Align::Center).css_classes([class]).build()
    };

    let clock = vertical("clock");
    clock.set_valign(gtk::Align::Start);
    let time = gtk::Label::builder().css_classes(["time"]).build();
    let date = gtk::Label::builder().css_classes(["date"]).build();
    clock.append(&time);
    clock.append(&date);

    let login = vertical("login");
    login.set_valign(gtk::Align::Center);
    let round = gtk::Box::builder().css_classes(["avatar"]).halign(gtk::Align::Center).overflow(gtk::Overflow::Hidden).build();
    login.append(&round);
    let name = gtk::Label::builder().css_classes(["name"]).build();
    login.append(&name);
    let entry = gtk::PasswordEntry::builder().placeholder_text("Password").show_peek_icon(true).hexpand(true).build();
    let go = gtk::Button::builder().child(&Glyph::with_width(RIGHT, 16, 1.3).area).css_classes(["go"]).build();
    let row = gtk::Box::builder().css_classes(["password"]).build();
    row.append(&entry);
    row.append(&go);
    let ask = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
    ask.append(&row);
    let message = gtk::Label::builder().css_classes(["message"]).wrap(true).max_width_chars(44).justify(gtk::Justification::Center).build();
    ask.append(&message);
    let wait = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["wait"]).build();
    wait.append(&ring::ring(46));
    wait.append(&gtk::Label::new(Some("Welcome")));
    // Both take the same room, so that the picture and the name stay where they are.
    let below = gtk::Stack::new();
    below.add_named(&ask, Some("password"));
    below.add_named(&wait, Some("ring"));
    login.append(&below);

    let submit = Rc::new(submit);
    let pressed = submit.clone();
    entry.connect_activate(move |entry| pressed(entry.text().into()));
    go.connect_clicked(glib::clone!(#[weak] entry, move |_| submit(entry.text().into())));

    let pages = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).transition_duration(180).build();
    pages.add_named(&clock, Some("clock"));
    let corners = gtk::Overlay::builder().child(&login).build();
    let people = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["corner"]).halign(gtk::Align::Start).valign(gtk::Align::End).build();
    if choice.people.len() > 1 {
        for (index, person) in choice.people.iter().enumerate() {
            let button = gtk::Button::builder().child(&gtk::Label::builder().label(&person.real).xalign(0.0).build()).css_classes(["person"]).build();
            button.connect_clicked(glib::clone!(#[weak] all, #[weak] choice, #[weak] entry, move |_| {
                choice.person.set(index);
                show_person(&all, &choice);
                entry.grab_focus();
            }));
            people.append(&button);
        }
    }
    corners.add_overlay(&people);
    let tools = gtk::Box::builder().spacing(4).css_classes(["corner"]).halign(gtk::Align::End).valign(gtk::Align::End).build();
    let desktop = gtk::Button::builder().css_classes(["tool"]).visible(choice.desktops.len() > 1).build();
    if let Some(chosen) = choice.desktops.get(choice.desktop.get()) {
        desktop.set_label(&chosen.name);
    }
    let sheet = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["sheet"]).halign(gtk::Align::End).valign(gtk::Align::End).visible(false).build();
    desktop.connect_clicked(glib::clone!(#[weak] all, #[weak] choice, #[weak] sheet, move |_| {
        let entry = |(index, desktop): (usize, &Desktop)| {
            let action = glib::clone!(#[weak] all, #[weak] choice, move || {
                choice.desktop.set(index);
                all.borrow().iter().for_each(|screen| screen.desktop.set_label(&choice.desktops[index].name));
            });
            (desktop.name.clone(), Box::new(action) as Box<dyn Fn()>)
        };
        show_list(&sheet, "desktops", choice.desktops.iter().enumerate().map(entry).collect());
    }));
    let language = gtk::Button::builder().css_classes(["tool"]).visible(false).build();
    tools.append(&desktop);
    tools.append(&language);
    if greet::active() {
        let power = gtk::Button::builder().child(&Glyph::new(POWER, 18).area).css_classes(["tool"]).build();
        power.connect_clicked(glib::clone!(#[weak] sheet, move |_| {
            let entry = |text: &str, verb: &'static str| {
                (text.to_owned(), Box::new(move || snowy_ui::run(&["systemctl", verb])) as Box<dyn Fn()>)
            };
            show_list(&sheet, "power", vec![entry("Sleep", "suspend"), entry("Shut down", "poweroff"), entry("Restart", "reboot")]);
        }));
        tools.append(&power);
    }
    corners.add_overlay(&tools);
    corners.add_overlay(&sheet);
    // A click beside the list closes it.
    let beside = gtk::GestureClick::new();
    beside.connect_pressed(glib::clone!(#[weak] sheet, move |_, _, _, _| sheet.set_visible(false)));
    login.add_controller(beside);
    pages.add_named(&corners, Some("login"));
    let back = gtk::Overlay::new();
    if let Some(path) = wallpaper() {
        let picture = gtk::Picture::for_filename(path);
        picture.set_content_fit(gtk::ContentFit::Cover);
        back.set_child(Some(&picture));
        back.add_overlay(&gtk::Box::builder().css_classes(["dim"]).build());
    } else {
        let theme = snowy_ui::setting("theme");
        let class = snowy_ui::theme::class(theme.as_ref().and_then(|t| t.as_str()));
        back.set_child(Some(&gtk::Box::builder().hexpand(true).vexpand(true).css_classes([class]).build()));
    }
    back.add_overlay(&pages);
    window.set_child(Some(&back));

    // Any key or click shows the password box, and the key that did it is already part of the password.
    let shown = sheet.clone();
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(glib::clone!(#[weak] pages, #[weak] entry, #[weak(rename_to = sheet)] shown, #[upgrade_or] glib::Propagation::Proceed, move |_, key, _, mods| {
        if key == gdk::Key::Escape {
            if sheet.is_visible() {
                sheet.set_visible(false);
                return glib::Propagation::Stop;
            }
            entry.set_text("");
            pages.set_visible_child_name("clock");
            return glib::Propagation::Stop;
        }
        if pages.visible_child_name().as_deref() == Some("login") {
            return glib::Propagation::Proceed;
        }
        pages.set_visible_child_name("login");
        entry.grab_focus();
        let plain = !mods.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK);
        if let Some(letter) = key.to_unicode().filter(|c| plain && !c.is_control() && *c != ' ') {
            entry.set_text(&letter.to_string());
            entry.set_position(-1);
        }
        glib::Propagation::Stop
    }));
    window.add_controller(keys);
    let click = gtk::GestureClick::new();
    click.connect_pressed(glib::clone!(#[weak] pages, #[weak] entry, move |_, _, _, _| {
        if pages.visible_child_name().as_deref() != Some("login") {
            pages.set_visible_child_name("login");
            entry.grab_focus();
        }
    }));
    window.add_controller(click);
    Screen { time, date, pages, entry, below, corners: [people.clone(), tools], message, name, avatar: round, people, language, desktop, sheet }
}

type Screens = Rc<RefCell<Vec<Screen>>>;

fn tick(screens: &Screens) {
    if let Ok(now) = glib::DateTime::now_local() {
        let text = |format| now.format(format).map(|t| t.to_string()).unwrap_or_default();
        for screen in screens.borrow().iter() {
            screen.time.set_label(&text("%H:%M"));
            screen.date.set_label(&text("%-d %B %A"));
        }
    }
    let screens = screens.clone();
    glib::timeout_add_seconds_local_once(1, move || tick(&screens));
}

fn check(user: &str, password: &str) -> Result<(), String> {
    // Lets a test unlock without a real password. Never part of what is installed.
    #[cfg(debug_assertions)]
    if std::env::var("SNOWY_LOCK_TEST").is_ok_and(|word| word == password) {
        return Ok(());
    }
    pam::check(user, password)
}

fn submit(app: &gtk::Application, lock: &Instance, screens: &Screens, choice: &Choice, password: String) {
    let Some(person) = choice.who().filter(|_| !password.is_empty()) else { return };
    let say = |text: &str, busy: bool| {
        for screen in screens.borrow().iter() {
            screen.message.set_label(text);
            screen.entry.set_sensitive(!busy);
            screen.wait(busy);
            if busy {
                screen.entry.set_text("");
            } else if screen.pages.visible_child_name().as_deref() == Some("login") {
                screen.entry.grab_focus();
            }
        }
    };
    say("", true);
    let (app, lock, screens) = (app.clone(), lock.clone(), screens.clone());
    let user = person.user.clone();
    let desktop = choice.desktops.get(choice.desktop.get()).cloned();
    glib::spawn_future_local(async move {
        let checked = gio::spawn_blocking(move || match desktop {
            Some(desktop) => greet::sign_in(&user, &password, &desktop),
            None if greet::active() => Err("No desktop is installed.".into()),
            None => check(&user, &password),
        });
        let checked = checked.await;
        match checked.unwrap_or_else(|_| Err("The password could not be checked.".into())) {
            // Stays locked: the desktop starts once this program and its compositor have ended. This one stays until then,
            // as its picture would go with it.
            Ok(()) if greet::active() => {
                let wait = if link::leave() { 3 } else { 0 };
                glib::timeout_add_seconds_local_once(wait, move || app.quit());
            }
            Ok(()) => {
                lock.unlock();
                // The compositor has to hear about it before this program ends, or it would stay locked.
                if let Some(display) = gdk::Display::default() {
                    display.sync();
                }
                app.quit();
            }
            Err(reason) => {
                for screen in screens.borrow().iter() {
                    screen.wait(false);
                    screen.message.set_label(&reason);
                    screen.entry.set_sensitive(true);
                }
                if let Some(screen) = screens.borrow().iter().find(|s| s.entry.root().and_downcast::<gtk::Window>().is_some_and(|w| w.is_active())) {
                    screen.entry.grab_focus();
                }
            }
        }
    });
}

type Keyboards = (Vec<Layout>, usize);

/// The language that the password is written in, if there are several.
fn show_language(screens: &Screens, (all, active): &Keyboards) {
    for screen in screens.borrow().iter() {
        screen.language.set_visible(all.len() > 1);
        if let Some(layout) = all.get(*active) {
            screen.language.set_label(&layout.code);
        }
    }
}

fn watch_language(screens: &Screens, keyboards: &Rc<RefCell<Keyboards>>) -> Rc<Option<std::os::unix::net::UnixStream>> {
    let (screens, keyboards) = (screens.clone(), keyboards.clone());
    let known = std::cell::OnceCell::new();
    Rc::new(link::watch(move |names, active| {
        let all = if names.len() > 1 {
            let known = known.get_or_init(layouts::all);
            names.iter().map(|id| layouts::find(known, id)).collect()
        } else {
            Vec::new()
        };
        keyboards.replace((all, active));
        show_language(&screens, &keyboards.borrow());
    }))
}

fn welcoming() -> bool {
    std::env::args().nth(1).as_deref() == Some("--welcome")
}

/// Covers every screen with what the login screen showed last.
fn welcome(app: &gtk::Application) {
    let choice = Rc::new(Choice::new());
    let screens: Screens = Rc::default();
    let monitors = gdk::Display::default().map(|display| display.monitors());
    for monitor in monitors.iter().flat_map(|all| all.iter::<gdk::Monitor>()).flatten() {
        let window = gtk::Window::builder().application(app).css_classes(["lock"]).build();
        window.init_layer_shell();
        window.set_namespace(Some("welcome"));
        window.set_layer(Layer::Overlay);
        window.set_monitor(Some(&monitor));
        // What is typed too early goes nowhere.
        window.set_keyboard_mode(KeyboardMode::Exclusive);
        window.set_exclusive_zone(-1);
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            window.set_anchor(edge, true);
        }
        let screen = build_screen(&window, &screens, &choice, |_| {});
        screen.pages.set_transition_type(gtk::StackTransitionType::None);
        screen.pages.set_visible_child_name("login");
        screen.wait(true);
        screens.borrow_mut().push(screen);
        window.present();
    }
    show_person(&screens, &choice);
    // The windows only know it weakly.
    std::mem::forget((choice, screens));
}

fn build(app: &gtk::Application) {
    snowy_ui::init(include_str!("style.css"));
    if welcoming() {
        return welcome(app);
    }
    let lock = Instance::new();
    let screens: Screens = Rc::default();
    let choice = Rc::new(Choice::new());
    let keyboards = Rc::new(RefCell::new((Vec::<Layout>::new(), 0)));
    // Without a window of its own GTK would end the program at once.
    std::mem::forget(app.hold());
    lock.connect_failed(|_| {
        eprintln!("the screen could not be locked");
        std::process::exit(1);
    });
    let connection = watch_language(&screens, &keyboards);
    let (parts, app) = (screens.clone(), app.clone());
    // For every monitor there is now, and for those plugged in later.
    lock.connect_local("monitor", false, move |values| {
        let (lock, monitor) = (values[0].get::<Instance>().ok()?, values[1].get::<gdk::Monitor>().ok()?);
        let window = gtk::Window::builder().application(&app).css_classes(["lock"]).build();
        let (weak, app, all) = (lock.downgrade(), app.clone(), parts.clone());
        let chosen = choice.clone();
        let screen = build_screen(&window, &parts, &choice, move |password| {
            if let Some(lock) = weak.upgrade() {
                submit(&app, &lock, &all, &chosen, password);
            }
        });
        let (connection, layouts) = (connection.clone(), keyboards.clone());
        let sheet = screen.sheet.clone();
        screen.language.connect_clicked(move |_| {
            let entry = |(index, layout): (usize, &Layout)| {
                let connection = connection.clone();
                let action = move || {
                    if let Some(connection) = &*connection {
                        link::use_layout(connection, index);
                    }
                };
                (layout.name.clone(), Box::new(action) as Box<dyn Fn()>)
            };
            show_list(&sheet, "languages", layouts.borrow().0.iter().enumerate().map(entry).collect());
        });
        parts.borrow_mut().push(screen);
        show_person(&parts, &choice);
        show_language(&parts, &keyboards.borrow());
        lock.assign_window_to_monitor(&window, &monitor);
        None
    });
    if !lock.lock() {
        eprintln!("this desktop cannot lock the screen");
        std::process::exit(1);
    }
    tick(&screens);
    // Belongs to the whole life of the program.
    std::mem::forget(lock);
}

fn main() -> glib::ExitCode {
    let app = gtk::Application::builder().application_id("org.snowytr.SnowyLock").flags(gio::ApplicationFlags::NON_UNIQUE).build();
    app.connect_activate(build);
    // GTK does not know our arguments.
    app.run_with_args::<&str>(&[])
}
