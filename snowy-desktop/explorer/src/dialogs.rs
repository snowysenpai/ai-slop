//! Questions, messages, and the window that shows how far the work on files is.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{mpsc, Arc, Mutex, PoisonError};
use std::time::Duration;

use futures_channel::{mpsc as channel, oneshot};
use futures_util::StreamExt;
use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};
use snowy_ui::glyph::{Glyph, CLOSE};

use crate::copying::{Gate, Meter, Task};
use crate::files;
use crate::ops::{name_of, Answer, Conflict, Engine, Progress, Stopped, Watcher};

pub fn label(text: &str, class: &str) -> gtk::Label {
    let label = gtk::Label::builder().label(text).xalign(0.0).wrap(true).wrap_mode(pango::WrapMode::WordChar).max_width_chars(60).build();
    label.add_css_class(class);
    label
}

/// A small window with a title bar like the big one. Escape closes it.
pub fn window(parent: Option<&gtk::Window>, title: &str, content: &impl IsA<gtk::Widget>) -> gtk::Window {
    let window = gtk::Window::builder().title(title).child(content).resizable(false).css_classes(["dialog"]).build();
    window.set_transient_for(parent);
    let close = gtk::Button::builder().child(&Glyph::with_width(CLOSE, 16, 1.0).area).css_classes(["window-button", "close"]).build();
    close.set_focusable(false);
    let bar = gtk::CenterBox::new();
    let name = gtk::Label::builder().label(title).css_classes(["dialog-title"]).ellipsize(pango::EllipsizeMode::End).max_width_chars(50);
    let name = name.build();
    window.bind_property("title", &name, "label").build();
    bar.set_start_widget(Some(&name));
    bar.set_end_widget(Some(&close));
    window.set_titlebar(Some(&gtk::WindowHandle::builder().child(&bar).build()));
    close.connect_clicked(glib::clone!(#[weak] window, move |_| window.close()));
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(glib::clone!(
        #[weak]
        window,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, key, _, _| {
            if key == gdk::Key::Escape {
                window.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        }
    ));
    window.add_controller(keys);
    window
}

pub fn column(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, spacing)
}

/// Asks a question. Returns the number of the button, or nothing if the window was closed, and the state of the tick
/// box if there is one. The first button is the blue one; the keyboard starts at the last, which should do no harm.
pub async fn ask(parent: Option<&gtk::Window>, title: &str, content: &impl IsA<gtk::Widget>, buttons: &[&str], check: Option<&str>) -> (Option<usize>, bool) {
    let all = column(0);
    let body = column(12);
    body.add_css_class("dialog-body");
    body.append(content);
    let tick = check.map(|text| gtk::CheckButton::with_label(text));
    if let Some(tick) = &tick {
        body.append(tick);
    }
    all.append(&body);
    let line = gtk::Box::builder().css_classes(["dialog-buttons"]).spacing(8).homogeneous(true).build();
    all.append(&line);
    let window = window(parent, title, &all);
    window.set_modal(true);
    let (sender, answer) = oneshot::channel();
    let sender = Rc::new(RefCell::new(Some(sender)));
    let mut last = None;
    for (index, text) in buttons.iter().enumerate() {
        let button = gtk::Button::builder().label(*text).hexpand(true).css_classes(["push"]).build();
        if index == 0 {
            button.add_css_class("blue");
        }
        button.connect_clicked(glib::clone!(
            #[weak]
            window,
            #[strong]
            sender,
            move |_| {
                if let Some(sender) = sender.take() {
                    // The one who asked is always waiting.
                    sender.send(index).ok();
                }
                window.close();
            }
        ));
        line.append(&button);
        last = Some(button);
    }
    window.connect_close_request(move |_| {
        sender.take();
        glib::Propagation::Proceed
    });
    window.present();
    if let Some(button) = last {
        button.grab_focus();
    }
    let answer = answer.await.ok();
    (answer, tick.is_some_and(|t| t.is_active()))
}

pub async fn message(parent: Option<&gtk::Window>, title: &str, text: &str) {
    ask(parent, title, &label(text, "text"), &["OK"], None).await;
}

/// Shows an error without waiting for the answer.
pub fn error(parent: Option<&gtk::Window>, title: &str, text: &str) {
    let (parent, title, text) = (parent.cloned(), title.to_owned(), text.to_owned());
    glib::spawn_future_local(async move { message(parent.as_ref(), &title, &text).await });
}

/// What the worker tells the window.
enum Event {
    Ask(Conflict, mpsc::Sender<(Answer, bool)>),
    End { errors: Vec<String>, broken: Option<String>, created: Vec<gio::File>, whole: bool },
}

struct Remote {
    progress: Arc<Mutex<Progress>>,
    events: channel::UnboundedSender<Event>,
    gate: Arc<Gate>,
}

impl Watcher for Remote {
    fn progress(&self, progress: &Progress) {
        self.progress.lock().unwrap_or_else(PoisonError::into_inner).clone_from(progress);
        self.gate.pass();
    }

    fn ask(&self, conflict: &Conflict) -> (Answer, bool) {
        let (sender, answer) = mpsc::channel();
        // Without a window nobody can agree to anything.
        if self.events.unbounded_send(Event::Ask(conflict.clone(), sender)).is_err() {
            return (Answer::Cancel, false);
        }
        answer.recv().unwrap_or((Answer::Cancel, false))
    }
}

/// How the work went.
pub struct Outcome {
    pub created: Vec<gio::File>,
    /// Neither errors nor cancelled.
    pub whole: bool,
}

/// Works on files in another thread, with a progress window if it takes long, and shows what went wrong.
pub async fn work(
    parent: Option<gtk::Window>, task: Task, job: impl FnOnce(&mut Engine) -> Result<(), Stopped> + Send + 'static,
) -> Outcome {
    // The program stays until the work is done, even if its window is closed.
    let _hold = gio::Application::default().map(|a| a.hold());
    let progress = Arc::new(Mutex::new(Progress::default()));
    let cancel = gio::Cancellable::new();
    let (sender, mut events) = channel::unbounded();
    let gate = Arc::new(Gate::default());
    let remote = Remote { progress: progress.clone(), events: sender, gate: gate.clone() };
    let stop = cancel.clone();
    std::thread::spawn(move || {
        let mut engine = Engine::new(&remote, &stop);
        let done = job(&mut engine).is_ok();
        let (errors, created) = (std::mem::take(&mut engine.errors), std::mem::take(&mut engine.created));
        let whole = done && errors.is_empty();
        // The receiver lives until this arrives.
        remote.events.unbounded_send(Event::End { errors, broken: engine.broken.take(), created, whole }).ok();
    });

    let title = task.title();
    let shown = Meter::new(parent.as_ref(), task, &cancel, &gate);
    let ticking = glib::timeout_add_local(Duration::from_millis(100), glib::clone!(
        #[strong]
        shown,
        move || {
            shown.update(&progress.lock().unwrap_or_else(PoisonError::into_inner));
            glib::ControlFlow::Continue
        }
    ));
    let mut outcome = Outcome { created: Vec::new(), whole: false };
    let mut problems = vec!["The work stopped because of an error in the program.".to_owned()];
    let mut stopped = None;
    while let Some(event) = events.next().await {
        match event {
            Event::Ask(conflict, sender) => {
                shown.asking.set(true);
                let answer = conflict_question(parent.as_ref(), &conflict).await;
                shown.asking.set(false);
                // The worker waits for exactly this.
                sender.send(answer).ok();
            }
            Event::End { errors, broken, created, whole } => {
                (problems, stopped) = (errors, broken);
                outcome = Outcome { created, whole };
                break;
            }
        }
    }
    ticking.remove();
    shown.window.destroy();
    if let Some(why) = stopped {
        error(parent.as_ref(), "Disk Disconnected", &why);
    } else if !problems.is_empty() {
        let more = problems.len().saturating_sub(10);
        problems.truncate(10);
        if more > 0 {
            problems.push(format!("… and {more} more."));
        }
        error(parent.as_ref(), &title, &format!("Not everything could be done.\n\n{}", problems.join("\n")));
    }
    outcome
}

async fn conflict_question(parent: Option<&gtk::Window>, conflict: &Conflict) -> (Answer, bool) {
    let body = column(12);
    let place = conflict.target.parent().map(|p| crate::places::folder_title(&p)).unwrap_or_default();
    let name = name_of(&conflict.target);
    let text = match (conflict.folders, conflict.replaceable) {
        (true, _) => format!("“{place}” already has a folder named “{name}”. Merge the two folders? You will be asked about files with the same name."),
        (_, true) => format!("“{place}” already has a file named “{name}”."),
        _ => format!("“{place}” already has something else named “{name}”. A file and a folder cannot replace each other."),
    };
    body.append(&label(&text, "text"));
    if conflict.replaceable && !conflict.folders {
        for (title, file) in [("New file", &conflict.source), ("File that is there", &conflict.target)] {
            let looked = gio::spawn_blocking(glib::clone!(#[strong] file, move || files::look(&file))).await;
            if let Ok(Ok(meta)) = looked {
                body.append(&label(&format!("{title}: {}, {}", files::size(meta.size), files::date(meta.modified)), "below"));
            }
        }
    }
    let replace = if conflict.folders { "Merge" } else { "Replace" };
    let mut choices = vec![(Answer::Replace, replace), (Answer::KeepBoth, "Keep both"), (Answer::Skip, "Skip")];
    if !conflict.replaceable {
        choices.remove(0);
    }
    let buttons: Vec<_> = choices.iter().map(|(_, text)| *text).collect();
    let (chosen, always) = ask(parent, "Replace or Skip Files", &body, &buttons, Some("Do this for all others")).await;
    (chosen.map_or(Answer::Cancel, |i| choices[i].0), always)
}
