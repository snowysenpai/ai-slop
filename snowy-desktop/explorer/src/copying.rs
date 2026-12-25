//! The window that shows how far the work on files is: percent, speed, and what is left.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{cairo, gio, glib, pango};
use snowy_ui::glyph::{Glyph, CLOSE, DOWN, UP};

use crate::dialogs::{column, window};
use crate::ops::Progress;
use crate::{files, places, settings};

const PAUSE: &str = "M5.5 3 V13 M10.5 3 V13";
const PLAY: &str = "M5 2.8 L12.5 8 L5 13.2 Z";

/// What is being done, for the words in the window.
pub struct Task {
    /// "Copying"
    pub action: &'static str,
    pub count: u32,
    pub from: Option<gio::File>,
    pub to: Option<gio::File>,
    /// The numbers of the progress are bytes, not files.
    pub bytes: bool,
}

impl Task {
    /// For the title of messages.
    pub fn title(&self) -> String {
        let to = self.to.as_ref().map(|to| format!(" to {}", places::folder_title(to))).unwrap_or_default();
        format!("{} {}{to}", self.action, files::items(self.count))
    }

    fn markup(&self, count: u32) -> String {
        let link = |word: &str, file: &Option<gio::File>| {
            let link = |f: &gio::File| format!(" {word} <a href=\"{}\">{}</a>", glib::markup_escape_text(&f.uri()), glib::markup_escape_text(&places::folder_title(f)));
            file.as_ref().map(link).unwrap_or_default()
        };
        format!("{} {}{}{}", self.action, files::items(count), link("from", &self.from), link("to", &self.to))
    }
}

/// Lets the worker wait.
#[derive(Default)]
pub struct Gate {
    closed: Mutex<bool>,
    changed: Condvar,
}

impl Gate {
    pub fn set(&self, closed: bool) {
        *self.closed.lock().unwrap_or_else(PoisonError::into_inner) = closed;
        self.changed.notify_all();
    }

    /// Returns at once unless the work is paused.
    pub fn pass(&self) {
        let mut closed = self.closed.lock().unwrap_or_else(PoisonError::into_inner);
        while *closed {
            closed = self.changed.wait(closed).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// How fast the work goes.
#[derive(Default)]
struct Pace {
    last: Option<(f64, u64)>,
    /// Bytes in a second; follows changes quickly, for the graph.
    speed: f64,
    /// The same but calmer, for the time that is left.
    calm: f64,
    /// How much was done, from 0 to 1, and the speed there.
    points: Vec<(f64, f64)>,
}

impl Pace {
    /// `now` in seconds.
    fn feed(&mut self, now: f64, done: u64, total: u64) {
        let Some((then, before)) = self.last else {
            self.last = Some((now, done));
            return;
        };
        let time = now - then;
        if time < 0.5 {
            return;
        }
        self.last = Some((now, done));
        let speed = done.saturating_sub(before) as f64 / time;
        let first = self.points.is_empty();
        let mix = |old: f64, new: f64| if first { speed } else { old + (speed - old) * new };
        (self.speed, self.calm) = (mix(self.speed, 0.35), mix(self.calm, 0.08));
        if total > 0 {
            self.points.push(((done as f64 / total as f64).min(1.0), self.speed));
        }
    }

    /// The time of a pause does not count.
    fn rest(&mut self) {
        self.last = None;
    }

    fn seconds_left(&self, left: u64) -> Option<u64> {
        // The first moments say little.
        (self.points.len() > 3 && self.calm > 1.0).then(|| (left as f64 / self.calm) as u64)
    }
}

/// "About 2 minutes"
fn time(seconds: u64) -> String {
    let count = |n: u64, word: &str| format!("{n} {word}{}", if n == 1 { "" } else { "s" });
    match seconds {
        0..=4 => "About 5 seconds".into(),
        // Exact numbers would only jump about.
        5..=57 => format!("About {} seconds", seconds.div_ceil(5) * 5),
        58..=3570 => format!("About {}", count((seconds + 30) / 60, "minute")),
        _ => {
            let minutes = (seconds + 30) / 60;
            let (hours, minutes) = (minutes / 60, minutes % 60);
            if hours >= 24 {
                return "More than 1 day".into();
            }
            let rest = if minutes == 0 { String::new() } else { format!(" and {}", count(minutes, "minute")) };
            format!("About {}{rest}", count(hours, "hour"))
        }
    }
}

pub struct Meter {
    pub window: gtk::Window,
    task: Task,
    head: gtk::Label,
    percent: gtk::Label,
    bar: gtk::ProgressBar,
    graph: gtk::DrawingArea,
    name: gtk::Label,
    left_time: gtk::Label,
    left_items: gtk::Label,
    pause: Glyph,
    pace: Rc<RefCell<Pace>>,
    paused: Rc<Cell<bool>>,
    gate: Arc<Gate>,
    started: Instant,
    pub asking: Cell<bool>,
}

impl Meter {
    pub fn new(parent: Option<&gtk::Window>, task: Task, cancel: &gio::Cancellable, gate: &Arc<Gate>) -> Rc<Self> {
        let line = |class: &str| gtk::Label::builder().xalign(0.0).ellipsize(pango::EllipsizeMode::Middle).css_classes([class]).build();
        let body = column(0);
        body.add_css_class("copying");
        body.set_width_request(440);
        let head = line("copying-head");
        body.append(&head);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        let percent = line("copying-percent");
        percent.set_hexpand(true);
        row.append(&percent);
        let pause = Glyph::new(PAUSE, 16);
        let button = |glyph: &Glyph, tip: &str| gtk::Button::builder().child(&glyph.area).tooltip_text(tip).css_classes(["tool"]).valign(gtk::Align::Center).build();
        let pause_button = button(&pause, "Pause");
        let stop = button(&Glyph::new(CLOSE, 16), "Cancel");
        row.append(&pause_button);
        row.append(&stop);
        body.append(&row);

        let bar = gtk::ProgressBar::new();
        body.append(&bar);
        let graph = gtk::DrawingArea::builder().content_height(84).css_classes(["graph"]).build();
        body.append(&graph);
        let more = column(4);
        more.add_css_class("copying-more");
        let (name, left_time, left_items) = (line("text"), line("text"), line("text"));
        more.append(&name);
        if task.bytes {
            more.append(&left_time);
        }
        more.append(&left_items);
        body.append(&more);

        let all = column(0);
        all.append(&body);
        let arrow = Glyph::new(UP, 14);
        let words = gtk::Label::new(None);
        let inner = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        inner.append(&arrow.area);
        inner.append(&words);
        let toggle = gtk::Button::builder().child(&inner).halign(gtk::Align::Start).css_classes(["command"]).build();
        let foot = gtk::Box::builder().css_classes(["copying-foot"]).build();
        foot.append(&toggle);
        all.append(&foot);
        let window = window(parent, &task.title(), &all);

        let has_graph = task.bytes;
        let show = glib::clone!(#[weak] bar, #[weak] graph, #[weak] more, move |full: bool| {
            more.set_visible(full);
            graph.set_visible(full && has_graph);
            bar.set_visible(!(full && has_graph));
            arrow.set(if full { UP } else { DOWN });
            words.set_label(if full { "Fewer details" } else { "More details" });
        });
        show(settings::get().copy_details);
        toggle.connect_clicked(move |_| {
            settings::change(|s| s.copy_details = !s.copy_details);
            show(settings::get().copy_details);
        });

        let (pace, paused) = (Rc::new(RefCell::new(Pace::default())), Rc::new(Cell::new(false)));
        graph.set_draw_func(glib::clone!(#[strong] pace, #[strong] paused, move |_, cr, width, height| {
            // A failed drawing leaves the graph out.
            draw(cr, &pace.borrow(), paused.get(), f64::from(width), f64::from(height)).ok();
        }));

        let end = {
            let (cancel, gate, stop, pause_button) = (cancel.clone(), gate.clone(), stop.downgrade(), pause_button.downgrade());
            move || {
                cancel.cancel();
                // A paused worker has to notice.
                gate.set(false);
                for button in [&stop, &pause_button].into_iter().filter_map(|b| b.upgrade()) {
                    button.set_sensitive(false);
                }
            }
        };
        stop.connect_clicked(glib::clone!(#[strong] end, move |_| end()));
        window.connect_close_request(move |_| {
            end();
            glib::Propagation::Stop
        });
        let meter = Rc::new(Self {
            window, task, head, percent, bar, graph, name, left_time, left_items, pause, pace, paused,
            gate: gate.clone(),
            started: Instant::now(),
            asking: Cell::new(false),
        });
        pause_button.connect_clicked(glib::clone!(#[weak] meter, move |button| {
            let paused = !meter.paused.get();
            meter.paused.set(paused);
            meter.gate.set(paused);
            meter.pause.set(if paused { PLAY } else { PAUSE });
            button.set_tooltip_text(Some(if paused { "Resume" } else { "Pause" }));
            for widget in [meter.bar.upcast_ref::<gtk::Widget>(), meter.graph.upcast_ref()] {
                if paused { widget.add_css_class("paused") } else { widget.remove_css_class("paused") }
            }
            meter.graph.queue_draw();
        }));
        meter
    }

    pub fn update(&self, progress: &Progress) {
        let paused = self.paused.get();
        let mut pace = self.pace.borrow_mut();
        if paused || self.asking.get() {
            pace.rest();
        } else if progress.counted {
            pace.feed(self.started.elapsed().as_secs_f64(), progress.done, progress.total);
        }
        let count = u32::try_from(progress.items).unwrap_or(u32::MAX).max(self.task.count);
        let state = if !progress.counted {
            self.bar.pulse();
            "Calculating…".to_owned()
        } else if progress.total == 0 {
            self.bar.pulse();
            "Working…".to_owned()
        } else {
            let part = (progress.done as f64 / progress.total as f64).min(1.0);
            self.bar.set_fraction(part);
            format!("{:.0}% complete", (part * 100.0).floor())
        };
        let state = if paused { format!("Paused - {state}") } else { state };
        // The label only changes with its text, or a link could not be clicked.
        let markup = self.task.markup(count);
        if self.head.label() != markup {
            self.head.set_markup(&markup);
        }
        self.window.set_title(Some(&state));
        self.percent.set_label(&state);
        self.name.set_label(&format!("Name: {}", progress.name));
        let left = progress.total.saturating_sub(progress.done);
        let time = if paused { "Paused".to_owned() } else { pace.seconds_left(left).map_or_else(|| "Calculating…".to_owned(), time) };
        self.left_time.set_label(&format!("Time remaining: {time}"));
        let items = if self.task.bytes { progress.items.saturating_sub(progress.items_done) } else { left };
        let size = if self.task.bytes { format!(" ({})", files::size(left)) } else { String::new() };
        self.left_items.set_label(&format!("Items remaining: {items}{size}"));
        if !paused {
            self.graph.queue_draw();
        }
        // Most work is done before anyone could read this.
        if !self.window.is_visible() && !self.asking.get() && self.started.elapsed() > Duration::from_millis(500) {
            self.window.present();
        }
    }
}

/// Speed over what is done, like in Windows: green, or yellow while paused.
fn draw(cr: &cairo::Context, pace: &Pace, paused: bool, width: f64, height: f64) -> Result<(), cairo::Error> {
    cr.set_source_rgb(0.17, 0.17, 0.17);
    cr.paint()?;
    let (r, g, b) = if paused { (0.78, 0.62, 0.1) } else { (0.09, 0.62, 0.2) };
    let top = pace.points.iter().map(|p| p.1).fold(1.0, f64::max) * 1.25;
    let y = |speed: f64| height - (speed / top * height);
    if let (Some(first), Some(last)) = (pace.points.first(), pace.points.last()) {
        let end = last.0 * width;
        cr.set_source_rgba(r, g, b, 0.35);
        cr.rectangle(0.0, 0.0, end, height);
        cr.fill()?;
        cr.move_to(0.0, height);
        cr.line_to(0.0, y(first.1));
        for (part, speed) in &pace.points {
            cr.line_to(part * width, y(*speed));
        }
        cr.line_to(end, height);
        cr.close_path();
        cr.set_source_rgb(r, g, b);
        cr.fill()?;
    }
    cr.set_line_width(1.0);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.08);
    for i in 1..10 {
        let x = (width * f64::from(i) / 10.0).round() + 0.5;
        cr.move_to(x, 0.0);
        cr.line_to(x, height);
    }
    for i in 1..4 {
        let y = (height * f64::from(i) / 4.0).round() + 0.5;
        cr.move_to(0.0, y);
        cr.line_to(width, y);
    }
    cr.stroke()?;
    if !pace.points.is_empty() {
        let at = y(pace.speed).round() + 0.5;
        cr.set_source_rgb(1.0, 1.0, 1.0);
        cr.move_to(0.0, at);
        cr.line_to(width, at);
        cr.stroke()?;
        let text = if paused { "Speed: 0 bytes/s".to_owned() } else { format!("Speed: {}/s", files::size(pace.speed as u64)) };
        cr.select_font_face("Inter", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
        cr.set_font_size(12.0);
        let size = cr.text_extents(&text)?;
        // Above the line, unless there is no room.
        let base = if at > 20.0 { at - 6.0 } else { at + 16.0 };
        cr.move_to(width - size.x_advance() - 8.0, base);
        cr.show_text(&text)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_in_words() {
        for (seconds, words) in [
            (0, "About 5 seconds"), (12, "About 15 seconds"), (57, "About 60 seconds"), (61, "About 1 minute"), (150, "About 3 minutes"),
            (3600, "About 1 hour"), (3700, "About 1 hour and 2 minutes"), (7300, "About 2 hours and 2 minutes"), (90_000, "More than 1 day"),
        ] {
            assert_eq!(time(seconds), words, "{seconds}");
        }
    }

    #[test]
    fn speed_ignores_pauses() {
        let mut pace = Pace::default();
        for second in 0..=10 {
            pace.feed(f64::from(second), second as u64 * 100, 10_000);
        }
        assert!((pace.speed - 100.0).abs() < 0.01);
        assert_eq!(pace.seconds_left(9_000), Some(90));
        pace.rest();
        pace.feed(500.0, 1000, 10_000);
        pace.feed(501.0, 1100, 10_000);
        assert!((pace.speed - 100.0).abs() < 0.01);
    }

    #[test]
    fn a_closed_gate_holds() {
        let gate = Arc::new(Gate::default());
        gate.set(true);
        let (sender, passed) = std::sync::mpsc::channel();
        let other = gate.clone();
        std::thread::spawn(move || {
            other.pass();
            sender.send(()).unwrap();
        });
        assert!(passed.recv_timeout(Duration::from_millis(50)).is_err());
        gate.set(false);
        passed.recv_timeout(Duration::from_secs(5)).unwrap();
    }
}
