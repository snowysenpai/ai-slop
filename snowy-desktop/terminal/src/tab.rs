//! One tab: a terminal with the program in it, or the settings.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};
use snowy_ui::glyph::{Glyph, CLOSE, GEAR};
use vte::prelude::*;

use crate::config::{color, Config, Cursor, Profile};
use crate::glyphs;

pub struct Session {
    pub terminal: vte::Terminal,
    pub profile: Profile,
    pub directory: String,
    /// The program is gone, and its last words are still shown.
    pub ended: Cell<bool>,
    /// Waits for the text to settle after its size changed.
    settling: RefCell<Option<glib::SourceId>>,
}

pub struct Tab {
    pub header: gtk::Box,
    pub close: gtk::Button,
    pub label: gtk::Label,
    pub content: gtk::Widget,
    /// `None` for the settings.
    pub session: Option<Rc<Session>>,
}

fn header(icon: &impl IsA<gtk::Widget>, title: &str) -> (gtk::Box, gtk::Label, gtk::Button) {
    let label = gtk::Label::builder().label(title).xalign(0.0).hexpand(true).ellipsize(pango::EllipsizeMode::End).build();
    let close = gtk::Button::builder().child(&Glyph::new(CLOSE, 12).area).focusable(false).valign(gtk::Align::Center).build();
    close.set_tooltip_text(Some("Close Tab"));
    // Not as wide as there is room, although the label fills it.
    let header = gtk::Box::builder().spacing(9).hexpand(false).css_classes(["tab"]).build();
    header.append(icon);
    header.append(&label);
    header.append(&close);
    (header, label, close)
}

impl Tab {
    pub fn settings(content: &impl IsA<gtk::Widget>) -> Rc<Self> {
        let (header, label, close) = header(&Glyph::new(GEAR, 16).area, "Settings");
        Rc::new(Self { header, close, label, content: content.clone().upcast(), session: None })
    }

    pub fn terminal(config: &Config, profile: Profile, directory: Option<String>) -> Rc<Self> {
        let (header, label, close) = header(&glyphs::profile(&profile.command, 16), &profile.name);
        let terminal = vte::Terminal::builder().hexpand(true).vexpand(true).css_classes(["terminal"]).build();
        terminal.set_mouse_autohide(true);
        terminal.set_scroll_on_keystroke(true);
        terminal.set_scroll_on_output(false);
        terminal.set_allow_hyperlink(true);
        terminal.set_audible_bell(false);
        let scrollbar = gtk::Scrollbar::new(gtk::Orientation::Vertical, terminal.vadjustment().as_ref());
        let content = gtk::Box::builder().css_classes(["screen"]).build();
        content.append(&terminal);
        content.append(&scrollbar);

        let home = || glib::home_dir().to_string_lossy().into_owned();
        let chosen = directory.or_else(|| Some(profile.directory.clone())).filter(|d| std::path::Path::new(d).is_dir());
        let session = Rc::new(Session { terminal, profile, directory: chosen.unwrap_or_else(home), ended: Cell::new(false), settling: RefCell::default() });
        session.apply(config);
        session.terminal.set_size(config.columns, config.rows);
        session.connect_zoom();
        Rc::new(Self { header, close, label, content: content.upcast(), session: Some(session) })
    }

    pub fn title(&self) -> String {
        self.label.label().into()
    }
}

impl Session {
    /// Text larger by this many steps, smaller below zero, or as in the settings for none.
    pub fn zoom(self: &Rc<Self>, steps: f64) {
        let scale = if steps == 0.0 { 1.0 } else { self.terminal.font_scale() * 1.1_f64.powf(steps) };
        self.terminal.set_font_scale(scale.clamp(0.3, 5.0));
        // GTK draws only what changed, and leaves the lowest edge of moved letters behind. Another opacity, too close to
        // full to be seen, makes it draw everything, and so does the way back.
        self.terminal.set_opacity(0.99);
        let weak = Rc::downgrade(self);
        let wait = glib::timeout_add_local_once(std::time::Duration::from_millis(250), move || {
            if let Some(session) = weak.upgrade() {
                session.settling.take();
                session.terminal.set_opacity(1.0);
            }
        });
        if let Some(before) = self.settling.replace(Some(wait)) {
            before.remove();
        }
    }

    /// Ctrl and the mouse wheel.
    fn connect_zoom(self: &Rc<Self>) {
        // Before the terminal, which would scroll or tell the program in it.
        let wheel = gtk::EventControllerScroll::builder()
            .flags(gtk::EventControllerScrollFlags::VERTICAL)
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        let turned = Cell::new(0.0);
        let weak = Rc::downgrade(self);
        wheel.connect_scroll(move |wheel, _, dy| {
            if !wheel.current_event_state().contains(gdk::ModifierType::CONTROL_MASK) {
                turned.set(0.0);
                return glib::Propagation::Proceed;
            }
            // Touchpads send many small steps.
            let sum = turned.get() + if wheel.unit() == gdk::ScrollUnit::Surface { dy / 30.0 } else { dy };
            let steps = f64::trunc(sum);
            turned.set(sum - steps);
            if let Some(session) = weak.upgrade().filter(|_| steps != 0.0) {
                session.zoom(-steps);
            }
            glib::Propagation::Stop
        });
        self.terminal.add_controller(wheel);
    }

    pub fn apply(&self, config: &Config) {
        let terminal = &self.terminal;
        let mut font = pango::FontDescription::new();
        // The second name is for computers without the first.
        font.set_family(&format!("{}, monospace", config.font));
        font.set_size(config.font_size * pango::SCALE);
        terminal.set_font(Some(&font));
        let scheme = config.scheme_of(&self.profile);
        let palette = scheme.palette.map(color);
        let palette: Vec<&gdk::RGBA> = palette.iter().collect();
        terminal.set_colors(Some(&color(scheme.text)), Some(&color(scheme.back)), &palette);
        terminal.set_color_cursor(Some(&color(scheme.cursor)));
        terminal.set_color_highlight(Some(&color(0xffffff)));
        terminal.set_color_highlight_foreground(Some(&color(0x0c0c0c)));
        terminal.set_cursor_shape(match config.cursor {
            Cursor::Bar => vte::CursorShape::Ibeam,
            Cursor::Underscore => vte::CursorShape::Underline,
            Cursor::Box => vte::CursorShape::Block,
        });
        terminal.set_cursor_blink_mode(if config.cursor_blinks { vte::CursorBlinkMode::On } else { vte::CursorBlinkMode::Off });
        terminal.set_scrollback_lines(config.scrollback);
        terminal.set_cjk_ambiguous_width(if config.wide_ambiguous { 2 } else { 1 });
    }

    /// Starts the profile's program, or says in the terminal why that did not work.
    pub fn start(self: &Rc<Self>) {
        self.ended.set(false);
        let words = match glib::shell_parse_argv(&self.profile.command) {
            Ok(words) => words,
            Err(err) => return self.failed(err.message()),
        };
        let words: Vec<String> = words.iter().map(|w| w.to_string_lossy().into_owned()).collect();
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        let weak = Rc::downgrade(self);
        self.terminal.spawn_async(
            vte::PtyFlags::DEFAULT,
            Some(&self.directory),
            &words,
            &[],
            glib::SpawnFlags::SEARCH_PATH,
            || {},
            -1,
            gio::Cancellable::NONE,
            move |started| {
                if let (Err(err), Some(session)) = (started, weak.upgrade()) {
                    session.failed(err.message());
                }
            },
        );
    }

    fn failed(&self, why: &str) {
        self.say(&format!("Could not start \"{}\": {why}", self.profile.command));
        self.finish();
    }

    /// `status` is what the system reports: the exit code, or the signal that ended the program.
    pub fn ended_with(&self, status: i32) {
        let code = if status & 0x7f == 0 { (status >> 8) & 0xff } else { 128 + (status & 0x7f) };
        self.say(&format!("[process exited with code {code}]"));
        self.finish();
    }

    fn finish(&self) {
        self.ended.set(true);
        self.say("You can now close this terminal with Ctrl+D, or press Enter to restart.");
    }

    fn say(&self, text: &str) {
        self.terminal.feed(format!("\r\n{text}").as_bytes());
    }

    pub fn restart(self: &Rc<Self>) {
        self.terminal.feed(b"\r\n");
        self.start();
    }
}

/// A question with two answers. Runs the action if the user agrees.
pub fn confirm(parent: &gtk::Window, title: &str, text: &str, yes: &str, action: impl FnOnce() + 'static) {
    let buttons = gtk::Box::builder().css_classes(["dialog-buttons"]).homogeneous(true).spacing(8).build();
    let accept = gtk::Button::builder().label(yes).css_classes(["push", "blue"]).build();
    let cancel = gtk::Button::builder().label("Cancel").css_classes(["push"]).build();
    buttons.append(&accept);
    buttons.append(&cancel);
    let window = dialog(parent, title, text, &buttons);
    let action = RefCell::new(Some(action));
    accept.connect_clicked(glib::clone!(#[weak] window, move |_| {
        window.destroy();
        if let Some(action) = action.take() {
            action();
        }
    }));
    cancel.connect_clicked(glib::clone!(#[weak] window, move |_| window.destroy()));
    window.present();
    accept.grab_focus();
}

pub fn dialog(parent: &gtk::Window, title: &str, text: &str, buttons: &gtk::Box) -> gtk::Window {
    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["dialog-body"]).build();
    body.append(&gtk::Label::builder().label(title).xalign(0.0).css_classes(["dialog-title"]).build());
    body.append(&gtk::Label::builder().label(text).xalign(0.0).wrap(true).max_width_chars(56).build());
    let all = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
    all.append(&body);
    all.append(buttons);
    let window = gtk::Window::builder()
        .transient_for(parent)
        .modal(true)
        .decorated(false)
        .resizable(false)
        .title(title)
        .css_classes(["dialog"])
        .child(&all)
        .build();
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(glib::clone!(#[weak] window, #[upgrade_or] glib::Propagation::Proceed, move |_, key, _, _| {
        if key == gdk::Key::Escape {
            window.destroy();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    }));
    window.add_controller(keys);
    window
}
