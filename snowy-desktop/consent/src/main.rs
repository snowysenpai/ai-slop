//! Asks for a yes and the password before a program changes the system, with the rest of the screen dimmed.
//! `snowy-consent --process PID` answers for one process only, for tests.

mod agent;
mod helper;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use snowy_ui::glyph::{Glyph, CHEVRON_RIGHT, CLOSE, PERSON, SHIELD};

use agent::{Event, Request};
use helper::{Helper, Said};

/// The compositor knows the window by this name.
const NAME: &str = "consent";
const TRIES: u32 = 3;

struct User {
    name: String,
    /// What to call them.
    title: String,
}

/// Looks a user up in the text of /etc/passwd.
fn find_user(all: &str, uid: u32) -> Option<User> {
    let line = all.lines().find(|line| line.split(':').nth(2).and_then(|id| id.parse().ok()) == Some(uid))?;
    let mut fields = line.split(':');
    let name = fields.next()?.to_owned();
    let real = fields.nth(3).unwrap_or_default().split(',').next().unwrap_or_default().to_owned();
    Some(User { title: if real.is_empty() { name.clone() } else { real }, name })
}

/// The user at the computer if polkit takes their password, else the first whose it takes.
fn choose_user(uids: &[u32], own: u32) -> Option<User> {
    let uid = if uids.contains(&own) { own } else { *uids.first()? };
    find_user(&std::fs::read_to_string("/etc/passwd").ok()?, uid)
}

fn own_uid() -> u32 {
    std::fs::metadata("/proc/self").map(|m| std::os::unix::fs::MetadataExt::uid(&m)).unwrap_or(u32::MAX)
}

/// What the window says about a request: who asks, and for what.
fn describe(request: &Request) -> (String, String) {
    let detail = |name: &str| request.details.get(name).map(String::as_str).filter(|text| !text.is_empty());
    if let Some(program) = detail("program").filter(|_| request.action == "org.freedesktop.policykit.exec") {
        if detail("command_line").is_some_and(snowy_ui::update::is_update) {
            return ("System update".into(), "Installs all available updates".into());
        }
        return (program.rsplit('/').next().unwrap_or(program).to_owned(), "Wants to run with full rights over this PC".into());
    }
    let pid = detail("polkit.caller-pid").or(detail("polkit.subject-pid")).filter(|pid| pid.bytes().all(|b| b.is_ascii_digit()));
    let name = pid.and_then(|pid| std::fs::read_to_string(format!("/proc/{pid}/comm")).ok());
    (name.map_or_else(|| "A program".into(), |name| name.trim().to_owned()), request.message.clone())
}

struct Consent {
    app: gtk::Application,
    waiting: RefCell<VecDeque<Request>>,
    open: RefCell<Option<Rc<Dialog>>>,
}

struct Dialog {
    request: RefCell<Option<Request>>,
    cookie: String,
    user: String,
    windows: Vec<gtk::Window>,
    entry: gtk::PasswordEntry,
    message: gtk::Label,
    yes: gtk::Button,
    helper: RefCell<Option<Helper>>,
    /// Counts attempts, so that a late word from an old one is not taken for the new one's.
    attempt: Cell<u32>,
    /// The program is ready to hear the password.
    asked: Cell<bool>,
    /// The password was entered before that.
    early: RefCell<Option<String>>,
}

impl Consent {
    fn event(self: &Rc<Self>, event: Event) {
        match event {
            Event::Ask(request) => {
                self.waiting.borrow_mut().push_back(request);
                self.next();
            }
            Event::Withdrawn(cookie) => {
                let mut waiting = self.waiting.borrow_mut();
                if let Some(index) = waiting.iter().position(|r| r.cookie == cookie) {
                    if let Some(request) = waiting.remove(index) {
                        request.refuse();
                    }
                    return;
                }
                drop(waiting);
                let current = self.open.borrow().as_ref().is_some_and(|d| d.cookie == cookie);
                if current {
                    self.finish(false);
                }
            }
        }
    }

    /// Shows the next question, one at a time.
    fn next(self: &Rc<Self>) {
        if self.open.borrow().is_some() {
            return;
        }
        let Some(request) = self.waiting.borrow_mut().pop_front() else { return };
        let own = own_uid();
        let Some(user) = choose_user(&request.users, own) else {
            eprintln!("polkit named nobody whose password it would take");
            request.refuse();
            return self.next();
        };
        let dialog = self.build(request, &user);
        self.open.replace(Some(dialog.clone()));
        self.attempt(&dialog);
    }

    fn finish(self: &Rc<Self>, allowed: bool) {
        let Some(dialog) = self.open.take() else { return };
        dialog.helper.take();
        dialog.windows.iter().for_each(|window| window.destroy());
        if let Some(request) = dialog.request.take() {
            if allowed {
                request.done();
            } else {
                request.refuse();
            }
        }
        self.next();
    }

    /// Starts the program that checks the password.
    fn attempt(self: &Rc<Self>, dialog: &Rc<Dialog>) {
        let number = dialog.attempt.get() + 1;
        dialog.attempt.set(number);
        dialog.asked.set(false);
        dialog.helper.take();
        let (sender, heard) = async_channel();
        match helper::start(&dialog.user, &dialog.cookie, sender) {
            Ok(helper) => drop(dialog.helper.replace(Some(helper))),
            Err(err) => return dialog.say(&err, true),
        }
        let (consent, weak) = (Rc::downgrade(self), Rc::downgrade(dialog));
        heard(Box::new(move |said| {
            let (Some(consent), Some(dialog)) = (consent.upgrade(), weak.upgrade()) else { return };
            if dialog.attempt.get() == number {
                consent.heard(&dialog, said);
            }
        }));
    }

    fn heard(self: &Rc<Self>, dialog: &Rc<Dialog>, said: Said) {
        match said {
            Said::Prompt(prompt, visible) => {
                dialog.asked.set(true);
                if visible || !prompt.to_lowercase().starts_with("password") {
                    // Something else than the usual password, a code for example.
                    dialog.say(&prompt, false);
                }
                if let Some(password) = dialog.early.take() {
                    dialog.send(password);
                }
            }
            Said::Info(text) => dialog.say(&text, false),
            Said::Error(text) => dialog.say(&text, true),
            Said::Ended(true) => self.finish(true),
            Said::Ended(false) if dialog.attempt.get() >= TRIES => self.finish(false),
            Said::Ended(false) => {
                dialog.say("The password is incorrect. Try again.", true);
                dialog.listen(true);
                self.attempt(dialog);
            }
        }
    }

    fn build(self: &Rc<Self>, request: Request, user: &User) -> Rc<Dialog> {
        let cover = |screen: Option<&gdk::Monitor>, class: &str| {
            let window = gtk::Window::builder().application(&self.app).css_classes([class]).build();
            window.init_layer_shell();
            window.set_namespace(Some(NAME));
            window.set_layer(Layer::Overlay);
            window.set_monitor(screen);
            // Over the taskbar as well.
            window.set_exclusive_zone(-1);
            for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
                window.set_anchor(edge, true);
            }
            window
        };
        let mut windows: Vec<gtk::Window> = Vec::new();
        if let Some(display) = gdk::Display::default() {
            for screen in display.monitors().iter::<gdk::Monitor>().flatten() {
                let dim = cover(Some(&screen), "dim");
                dim.set_keyboard_mode(KeyboardMode::None);
                dim.present();
                windows.push(dim);
            }
        }
        // Without a screen, the compositor takes the one with the pointer.
        let window = cover(None, "consent");
        window.set_keyboard_mode(KeyboardMode::Exclusive);

        let column = |class: &str| gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes([class]).build();
        let text = |text: &str, class: &str| {
            gtk::Label::builder().label(text).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).max_width_chars(48).css_classes([class]).build()
        };
        let panel = column("window");
        panel.set_halign(gtk::Align::Center);
        panel.set_valign(gtk::Align::Center);
        panel.set_size_request(456, -1);
        panel.set_overflow(gtk::Overflow::Hidden);

        let head = column("head");
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let title = text("User permission", "bar-title");
        title.set_hexpand(true);
        let close = gtk::Button::builder().child(&Glyph::new(CLOSE, 12).area).css_classes(["window-button", "close"]).build();
        bar.append(&title);
        bar.append(&close);
        head.append(&bar);
        head.append(&text("Do you want to allow this app to make changes to your device?", "question"));
        panel.append(&head);

        let body = column("body");
        let (name, about) = describe(&request);
        let who = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        let shield = Glyph::with_width(SHIELD, 32, 1.1).area;
        shield.add_css_class("shield");
        shield.set_valign(gtk::Align::Center);
        who.append(&shield);
        let lines = gtk::Box::new(gtk::Orientation::Vertical, 2);
        lines.append(&text(&name, "name"));
        lines.append(&text(&about, "about"));
        who.append(&lines);
        body.append(&who);

        let details = column("details");
        let detail = |name: &str| request.details.get(name).map(String::as_str).unwrap_or_default();
        for (title, value) in [("Command", detail("command_line")), ("Action", request.action.as_str()), ("Message", request.message.as_str())] {
            if !value.is_empty() {
                let value = text(&format!("{title}: {value}"), "detail");
                value.set_lines(6);
                value.set_ellipsize(gtk::pango::EllipsizeMode::End);
                details.append(&value);
            }
        }
        let more = gtk::Revealer::builder().child(&details).build();
        let show = gtk::Label::builder().label("Show more details").css_classes(["link"]).build();
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        line.append(&show);
        line.append(&Glyph::new(CHEVRON_RIGHT, 10).area);
        let toggle = gtk::Button::builder().child(&line).css_classes(["more"]).halign(gtk::Align::Start).build();
        toggle.connect_clicked(glib::clone!(#[weak] more, move |_| {
            let open = !more.reveals_child();
            more.set_reveal_child(open);
            show.set_label(if open { "Hide details" } else { "Show more details" });
        }));
        body.append(&toggle);
        body.append(&more);

        let person = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        person.add_css_class("person");
        person.append(&Glyph::new(PERSON, 20).area);
        person.append(&text(&user.title, "user"));
        body.append(&person);
        let entry = gtk::PasswordEntry::builder().placeholder_text("Password").show_peek_icon(true).build();
        body.append(&entry);
        let message = text("", "message");
        message.set_visible(false);
        body.append(&message);

        let buttons = gtk::Box::builder().spacing(8).homogeneous(true).css_classes(["buttons"]).build();
        let yes = gtk::Button::builder().label("Yes").css_classes(["yes"]).sensitive(false).build();
        let no = gtk::Button::builder().label("No").css_classes(["no"]).build();
        buttons.append(&yes);
        buttons.append(&no);
        body.append(&buttons);
        panel.append(&body);
        window.set_child(Some(&panel));

        windows.push(window.clone());
        let dialog = Rc::new(Dialog {
            cookie: request.cookie.clone(),
            request: RefCell::new(Some(request)),
            user: user.name.clone(),
            windows,
            entry: entry.clone(),
            message,
            yes: yes.clone(),
            helper: RefCell::default(),
            attempt: Cell::new(0),
            asked: Cell::new(false),
            early: RefCell::default(),
        });

        entry.connect_changed(glib::clone!(#[weak] yes, move |entry| yes.set_sensitive(!entry.text().is_empty())));
        let submit = {
            let dialog = Rc::downgrade(&dialog);
            Rc::new(move || {
                if let Some(dialog) = dialog.upgrade() {
                    dialog.submit();
                }
            })
        };
        let pressed = submit.clone();
        entry.connect_activate(move |_| pressed());
        yes.connect_clicked(move |_| submit());
        for button in [&no, &close] {
            let consent = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(consent) = consent.upgrade() {
                    consent.finish(false);
                }
            });
        }
        let keys = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        let consent = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, _| {
            if key != gdk::Key::Escape {
                return glib::Propagation::Proceed;
            }
            // The window goes away with this, so not while its key is being handled.
            let consent = consent.clone();
            glib::idle_add_local_once(move || {
                if let Some(consent) = consent.upgrade() {
                    consent.finish(false);
                }
            });
            glib::Propagation::Stop
        });
        window.add_controller(keys);
        window.present();
        entry.grab_focus();
        dialog
    }
}

impl Dialog {
    fn say(&self, text: &str, bad: bool) {
        self.message.set_label(text);
        self.message.set_visible(!text.is_empty());
        self.message.set_css_classes(if bad { &["message", "bad"] } else { &["message"] });
    }

    /// Whether the user can type.
    fn listen(&self, on: bool) {
        self.entry.set_sensitive(on);
        if on {
            self.entry.grab_focus();
        } else {
            self.yes.set_sensitive(false);
        }
    }

    fn submit(&self) {
        let password: String = self.entry.text().into();
        if password.is_empty() || !self.entry.is_sensitive() {
            return;
        }
        self.entry.set_text("");
        self.listen(false);
        self.say("Checking…", false);
        if self.asked.get() {
            self.send(password);
        } else {
            self.early.replace(Some(password));
        }
    }

    fn send(&self, password: String) {
        self.asked.set(false);
        if let Some(helper) = &*self.helper.borrow() {
            // An attempt that ended says so itself.
            helper.answer.send(password).ok();
        }
    }
}

type Listener = Box<dyn Fn(Said)>;

/// Carries what another thread says to this one.
fn async_channel() -> (impl Fn(Said) + Send + 'static, impl FnOnce(Listener)) {
    let (sender, receiver) = std::sync::mpsc::channel::<Said>();
    let listen = move |listener: Listener| {
        glib::timeout_add_local(std::time::Duration::from_millis(30), move || loop {
            match receiver.try_recv() {
                Ok(said) => listener(said),
                Err(std::sync::mpsc::TryRecvError::Empty) => return glib::ControlFlow::Continue,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return glib::ControlFlow::Break,
            }
        });
    };
    (move |said| drop(sender.send(said)), listen)
}

fn main() -> glib::ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let process = args.iter().position(|a| a == "--process").and_then(|i| args.get(i + 1)?.parse().ok());
    #[cfg(debug_assertions)]
    let demo = args.iter().any(|a| a == "--demo");
    let app = gtk::Application::builder().application_id("org.snowytr.SnowyConsent").flags(gio::ApplicationFlags::NON_UNIQUE).build();
    app.connect_activate(move |app| {
        snowy_ui::init(include_str!("style.css"));
        // Without a window GTK would end the program at once.
        std::mem::forget(app.hold());
        let consent = Rc::new(Consent { app: app.clone(), waiting: RefCell::default(), open: RefCell::default() });
        #[cfg(debug_assertions)]
        if demo {
            // Without the stand-in the real password would be checked.
            assert!(std::env::var_os("SNOWY_CONSENT_HELPER").is_some(), "set SNOWY_CONSENT_HELPER");
            consent.event(Event::Ask(Request::demo(own_uid(), "/usr/bin/gparted", "/usr/bin/gparted /dev/sda")));
            consent.event(Event::Ask(Request::demo(own_uid(), snowy_ui::update::COMMAND[0], &snowy_ui::update::COMMAND.join(" "))));
            std::mem::forget(consent);
            return;
        }
        let give_up = |reason: &str| {
            eprintln!("cannot ask for permissions: {reason}");
            // Tells the compositor to leave the job to KDE's program.
            std::process::exit(3);
        };
        if let Err(reason) = agent::offer(process, move |event| consent.event(event), give_up) {
            give_up(&reason);
        }
    });
    app.run_with_args::<&str>(&[])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn users_from_passwd() {
        let all = "root:x:0:0:Super User:/root:/bin/bash\nada:x:1000:1000:Ada L,,,:/home/ada:/bin/bash\nbob:x:1001:1001::/home/bob:/bin/sh\n";
        let user = find_user(all, 1000).unwrap();
        assert_eq!((user.name.as_str(), user.title.as_str()), ("ada", "Ada L"));
        assert_eq!(find_user(all, 1001).unwrap().title, "bob");
        assert!(find_user(all, 5).is_none());
    }
}
