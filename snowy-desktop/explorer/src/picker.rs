//! The window in which other programs let the user choose files, or a name to save under: the Explorer with a row for
//! the name and the buttons at its bottom.

use std::cell::{Cell, OnceCell, RefCell};
use std::ffi::c_char;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use futures_channel::oneshot;
use gtk::prelude::*;
use gtk::{gio, glib};

use crate::dialogs;
use crate::files::{self, Meta};
use crate::places::Location;
use crate::window::Window;

#[derive(Clone, Debug, PartialEq)]
pub enum Goal {
    Open { many: bool },
    Folder { many: bool },
    /// With the name that the program suggests.
    Save(String),
    /// Several files whose names are fixed: only the folder is asked for.
    SaveAll(Vec<PathBuf>),
}

/// A question that the program adds: a list to choose from, or a tick box if there is nothing in it.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub id: String,
    pub label: String,
    pub options: Vec<(String, String)>,
    pub initial: String,
}

/// A type of file, as the program sent it and in the form that can be asked.
#[derive(Clone)]
pub struct Kind {
    pub sent: glib::Variant,
    pub name: String,
    /// Made when it is needed first.
    filter: OnceCell<gtk::FileFilter>,
    /// ".pdf", if that is all it stands for.
    ending: Option<String>,
}

impl Kind {
    /// From (sa(us)): the name, and patterns (0) or MIME types (1).
    pub fn new(sent: &glib::Variant) -> Option<Self> {
        let (name, rules) = sent.get::<(String, Vec<(u32, String)>)>()?;
        let ending = match rules.as_slice() {
            [(0, one)] => one.strip_prefix('*').filter(|e| e.starts_with('.') && !e.contains(['*', '?', '['])).map(str::to_owned),
            _ => None,
        };
        Some(Self { name, ending, filter: OnceCell::new(), sent: sent.clone() })
    }

    fn fits(&self, meta: &Meta) -> bool {
        // Patterns mind capital letters, users do not.
        [meta.name.clone(), meta.name.to_lowercase()].iter().any(|name| {
            let info = gio::FileInfo::new();
            info.set_display_name(name);
            info.set_name(name);
            info.set_content_type(&meta.content);
            self.filter.get_or_init(|| gtk::FileFilter::from_gvariant(&self.sent)).match_(&info)
        })
    }
}

pub struct Request {
    pub title: String,
    pub goal: Goal,
    pub accept: Option<String>,
    pub kinds: Vec<Kind>,
    pub kind: usize,
    pub folder: Option<gio::File>,
    pub choices: Vec<Choice>,
    /// The window of the program, as "wayland:" and a name for it.
    pub parent: String,
}

#[derive(Debug)]
pub struct Answer {
    pub uris: Vec<String>,
    pub kind: usize,
    pub choices: Vec<(String, String)>,
}

pub struct Picker {
    pub goal: Goal,
    title: String,
    kinds: Vec<Kind>,
    kind: Cell<usize>,
    name: gtk::Entry,
    accept: gtk::Button,
    accept_text: String,
    choices: Vec<(Choice, gtk::Widget)>,
    /// What was selected when the name was last taken from it.
    seen: RefCell<Vec<String>>,
    answer: RefCell<Option<oneshot::Sender<Answer>>>,
}

/// Shows the window and waits for the user. Nothing if they changed their mind. `closer` gets a way to take it back.
pub async fn ask(app: &gtk::Application, request: Request, closer: impl FnOnce(gtk::Window)) -> Option<Answer> {
    let (sender, answer) = oneshot::channel();
    let start = request.folder.clone().or_else(|| {
        // Programs that do not care get what was used last, or the downloads.
        let last = crate::settings::get().picker_folder.map(|uri| gio::File::for_uri(&uri));
        let downloads = glib::user_special_dir(glib::UserDirectory::Downloads).map(gio::File::for_path);
        last.filter(|f| f.path().is_some_and(|p| p.is_dir())).or(downloads)
    });
    let parent = request.parent.clone();
    let picker = Picker::new(request, sender);
    let window = Window::choose(app, start.map_or(Location::Home, Location::Folder), picker);
    closer(window.parent());
    if let Some(handle) = parent.strip_prefix("wayland:") {
        belong_to(&window.parent(), handle);
    }
    drop(window);
    answer.await.ok()
}

/// Ties a window to that of another program, so that it opens over it and shares its button on the taskbar.
fn belong_to(window: &gtk::Window, handle: &str) {
    extern "C" {
        // Part of libgtk-4 on Wayland.
        fn gdk_wayland_toplevel_set_transient_for_exported(toplevel: *mut gtk::gdk::ffi::GdkToplevel, handle: *const c_char) -> glib::ffi::gboolean;
    }
    let Some(surface) = window.surface().filter(|s| s.type_().name() == "GdkWaylandToplevel") else { return };
    let Ok(handle) = std::ffi::CString::new(handle) else { return };
    let toplevel: *mut gtk::gdk::ffi::GdkSurface = surface.as_ptr();
    // SAFETY: the surface is alive and of the type that the function wants, and the text ends with a zero.
    let done = unsafe { gdk_wayland_toplevel_set_transient_for_exported(toplevel.cast(), handle.as_ptr()) };
    if done == glib::ffi::GFALSE {
        eprintln!("the window could not be tied to that of the program");
    }
}

impl Picker {
    fn new(request: Request, answer: oneshot::Sender<Answer>) -> Self {
        let accept_text = request.accept.map(|text| text.replace('_', "")).unwrap_or_else(|| {
            match request.goal {
                Goal::Open { .. } => "Open",
                Goal::Folder { .. } | Goal::SaveAll(_) => "Select Folder",
                Goal::Save(_) => "Save",
            }
            .into()
        });
        let title = Some(request.title).filter(|t| !t.is_empty()).unwrap_or_else(|| {
            match request.goal {
                Goal::Open { .. } => "Open",
                Goal::Folder { .. } | Goal::SaveAll(_) => "Select Folder",
                Goal::Save(_) => "Save As",
            }
            .into()
        });
        let choices = request.choices.into_iter().map(|choice| {
            let widget = if choice.options.is_empty() {
                gtk::CheckButton::builder().label(&choice.label).active(choice.initial == "true").build().upcast::<gtk::Widget>()
            } else {
                let names: Vec<&str> = choice.options.iter().map(|(_, name)| name.as_str()).collect();
                let list = gtk::DropDown::from_strings(&names);
                list.set_selected(choice.options.iter().position(|(id, _)| *id == choice.initial).unwrap_or(0) as u32);
                list.upcast()
            };
            (choice, widget)
        });
        Self {
            choices: choices.collect(),
            title,
            kind: Cell::new(request.kind.min(request.kinds.len().saturating_sub(1))),
            kinds: request.kinds,
            name: gtk::Entry::builder().hexpand(true).build(),
            accept: gtk::Button::builder().label(&accept_text).css_classes(["push", "blue"]).build(),
            accept_text,
            goal: request.goal,
            seen: RefCell::default(),
            answer: RefCell::new(Some(answer)),
        }
    }

    /// Tells the program that there will be no answer, unless it has one.
    pub fn give_up(&self) {
        self.answer.take();
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    /// Whether the list shows a file.
    pub fn shows(&self, meta: &Meta) -> bool {
        match self.goal {
            _ if meta.is_dir => true,
            Goal::Folder { .. } | Goal::SaveAll(_) => false,
            _ => self.kinds.get(self.kind.get()).is_none_or(|kind| kind.fits(meta)),
        }
    }

    /// The rows at the bottom of the window.
    pub fn footer(&self, window: &Rc<Window>) -> gtk::Box {
        let all = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).css_classes(["picker"]).build();
        let row = |text: &str, widget: &gtk::Widget| {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            row.append(&gtk::Label::builder().label(text).xalign(1.0).width_request(110).build());
            row.append(widget);
            all.append(&row);
        };
        let saves = matches!(self.goal, Goal::Save(_));
        if !matches!(self.goal, Goal::SaveAll(_)) {
            row(if matches!(self.goal, Goal::Folder { .. }) { "Folder:" } else { "File name:" }, self.name.upcast_ref());
        }
        if let Goal::Save(name) = &self.goal {
            self.name.set_text(name);
        }
        if !self.kinds.is_empty() {
            let names: Vec<&str> = self.kinds.iter().map(|k| k.name.as_str()).collect();
            let list = gtk::DropDown::from_strings(&names);
            list.set_hexpand(true);
            list.set_selected(self.kind.get() as u32);
            let weak = Rc::downgrade(window);
            list.connect_selected_notify(move |list| {
                let Some(window) = weak.upgrade() else { return };
                if let Some(picker) = &window.picker {
                    picker.kind.set(list.selected() as usize);
                }
                window.each_own_view(|v| v.show_hidden_changed());
            });
            row(if saves { "Save as type:" } else { "File type:" }, list.upcast_ref());
        }
        for (choice, widget) in &self.choices {
            widget.set_hexpand(true);
            row(if choice.options.is_empty() { "" } else { &choice.label }, widget);
        }
        let buttons = gtk::Box::builder().spacing(8).homogeneous(true).halign(gtk::Align::End).margin_top(4).build();
        let cancel = gtk::Button::builder().label("Cancel").css_classes(["push"]).build();
        buttons.append(&self.accept);
        buttons.append(&cancel);
        all.append(&buttons);
        window.on_click(&self.accept, |w| w.accept(false));
        window.on_click(&cancel, |w| w.window.close());
        let weak = Rc::downgrade(window);
        self.name.connect_activate(move |_| {
            if let Some(window) = weak.upgrade() {
                window.accept(true);
            }
        });
        all
    }

    /// Puts the keyboard where the user will most likely want it.
    pub fn focus(&self) {
        if let Goal::Save(name) = &self.goal {
            self.name.grab_focus();
            self.name.select_region(0, stem(name).chars().count() as i32);
        }
    }

    /// Takes the name of what was selected.
    pub fn follow(&self, location: &Location, files: &[Rc<Meta>]) {
        let folder = matches!(files, [one] if one.is_dir);
        let wants_folder = matches!(self.goal, Goal::Folder { .. } | Goal::SaveAll(_));
        self.accept.set_label(if folder && !wants_folder { "Open" } else { &self.accept_text });
        self.accept.set_sensitive(location.file().is_some() || !files.is_empty());
        let now: Vec<String> = files.iter().map(|f| f.uri()).collect();
        if *self.seen.borrow() == now {
            return;
        }
        self.seen.replace(now);
        let names: Vec<&str> = files.iter().filter(|f| f.is_dir == wants_folder).map(|f| f.name.as_str()).collect();
        match (&self.goal, names.as_slice()) {
            // A name to save under stays until another one is chosen.
            (Goal::Save(_), []) => {}
            (_, [one]) => self.name.set_text(one),
            (_, many) => self.name.set_text(&quoted(many)),
        }
    }

    fn many(&self) -> bool {
        matches!(self.goal, Goal::Open { many: true } | Goal::Folder { many: true })
    }
}

/// The part of a name before its ending.
fn stem(name: &str) -> &str {
    // The first dot may belong to a hidden file.
    let end = name.rfind('.').filter(|at| *at > 0).unwrap_or(name.len());
    let stem = &name[..end];
    stem.strip_suffix(".tar").filter(|s| !s.is_empty()).unwrap_or(stem)
}

/// Several names in one line, as in Windows: "a" "b".
fn quoted(names: &[&str]) -> String {
    names.iter().map(|name| format!("\"{name}\"")).collect::<Vec<_>>().join(" ")
}

fn unquoted(text: &str) -> Vec<String> {
    let text = text.trim();
    if text.len() > 1 && text.starts_with('"') && text.ends_with('"') {
        return text[1..text.len() - 1].split("\" \"").map(str::to_owned).collect();
    }
    if text.is_empty() { Vec::new() } else { vec![text.to_owned()] }
}

/// The file that a typed name means: a whole path, one below the home folder, or one in the folder that is shown.
fn resolve(text: &str, folder: Option<&Path>) -> Option<PathBuf> {
    match text.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => Some(glib::home_dir().join(rest.trim_start_matches('/'))),
        _ if text.starts_with('/') => Some(text.into()),
        _ => Some(folder?.join(text)),
    }
}

/// Adds the ending of the chosen type to a name without one.
fn with_ending(name: &str, ending: Option<&str>) -> String {
    let has_one = Path::new(name).extension().is_some_and(|e| !e.is_empty());
    format!("{name}{}", ending.filter(|_| !has_one).unwrap_or_default())
}

/// A name that is still free in a folder: "a (1).txt".
fn free(folder: &Path, name: &Path) -> PathBuf {
    let first = folder.join(name);
    let whole = name.to_string_lossy();
    let front = stem(&whole);
    let end = &whole[front.len()..];
    let others = (1..).map(|n| folder.join(format!("{front} ({n}){end}")));
    std::iter::once(first).chain(others).find(|p| p.symlink_metadata().is_err()).unwrap_or_default()
}

impl Window {
    /// The user pressed Enter in the name or the button, or opened a file.
    pub fn accept(self: &Rc<Self>, typed: bool) {
        let Some(picker) = &self.picker else { return };
        let location = self.tab().map_or(Location::Home, |t| t.location());
        let here = location.file().and_then(|f| f.path());
        let files = self.selected();
        let text = picker.name.text().to_string();
        match &picker.goal {
            Goal::Folder { .. } | Goal::SaveAll(_) => {
                let chosen: Vec<PathBuf> = if typed || files.is_empty() {
                    unquoted(&text).iter().filter_map(|name| resolve(name, here.as_deref())).collect()
                } else {
                    files.iter().filter_map(|f| f.destination().path()).collect()
                };
                let chosen = if chosen.is_empty() { here.into_iter().collect() } else { chosen };
                self.check(chosen);
            }
            _ if !typed && matches!(files.as_slice(), [one] if one.is_dir) => self.go(Location::Folder(files[0].destination())),
            Goal::Open { .. } => {
                let selected: Vec<_> = files.iter().filter(|f| !f.is_dir).collect();
                let names: Vec<&str> = selected.iter().map(|f| f.name.as_str()).collect();
                // The results of a search are from other folders, so their names alone do not lead to them.
                let same = text == quoted(&names) || names.first().is_some_and(|n| names.len() == 1 && *n == text);
                let chosen: Vec<PathBuf> = if same && !names.is_empty() {
                    selected.iter().filter_map(|f| f.file.0.path()).collect()
                } else {
                    unquoted(&text).iter().filter_map(|name| resolve(name, here.as_deref())).collect()
                };
                if chosen.is_empty() && !names.is_empty() {
                    self.complain("This file is not on a disk, so the program cannot open it.");
                }
                self.check(chosen);
            }
            Goal::Save(_) => {
                let kind = picker.kinds.get(picker.kind.get());
                let name = text.trim();
                if name.is_empty() {
                    return;
                }
                match resolve(name, here.as_deref()) {
                    // The name of a folder that exists leads into it, so it must not get an ending.
                    Some(path) if path.is_dir() => self.go(Location::Folder(gio::File::for_path(path))),
                    Some(path) => {
                        let whole = path.file_name().map(|n| with_ending(&n.to_string_lossy(), kind.and_then(|k| k.ending.as_deref())));
                        self.save(whole.map_or(path.clone(), |name| path.with_file_name(name)));
                    }
                    None => self.complain("Choose a folder on this PC first."),
                }
            }
        }
    }

    fn complain(self: &Rc<Self>, text: &str) {
        let title = self.picker.as_ref().map_or("", |p| p.title());
        dialogs::error(Some(&self.parent()), title, text);
    }

    /// Hands existing files or folders to the program.
    fn check(self: &Rc<Self>, paths: Vec<PathBuf>) {
        let Some(picker) = self.picker.as_ref().filter(|_| !paths.is_empty()) else { return };
        let wants_folder = !matches!(picker.goal, Goal::Open { .. });
        if paths.len() > 1 && !picker.many() {
            return self.complain("Only one can be chosen here.");
        }
        let window = self.clone();
        glib::spawn_future_local(async move {
            let looked = gio::spawn_blocking(move || {
                paths.into_iter().map(|p| (files::look(&gio::File::for_path(&p)).map(|m| m.is_dir).ok(), p)).collect::<Vec<_>>()
            });
            let Ok(looked) = looked.await else { return };
            if let Some((_, path)) = looked.iter().find(|(is_dir, _)| is_dir.is_none()) {
                let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
                return window.complain(&format!("“{name}” was not found. Check the name and try again."));
            }
            if let ([(Some(true), path)], false) = (looked.as_slice(), wants_folder) {
                return window.go(Location::Folder(gio::File::for_path(path)));
            }
            if looked.iter().any(|(is_dir, _)| *is_dir != Some(wants_folder)) {
                return window.complain(if wants_folder { "Choose a folder, not a file." } else { "Choose files, not folders." });
            }
            let mut paths: Vec<PathBuf> = looked.into_iter().map(|(_, path)| path).collect();
            if let Some(Picker { goal: Goal::SaveAll(names), .. }) = &window.picker {
                paths = names.iter().map(|name| free(&paths[0], name)).collect();
            }
            window.finish(paths);
        });
    }

    /// Hands over the name to save under, after asking about a file that would be lost.
    fn save(self: &Rc<Self>, path: PathBuf) {
        let window = self.clone();
        glib::spawn_future_local(async move {
            let (folder, target) = (path.parent().map(Path::to_owned), path.clone());
            let looked = gio::spawn_blocking(move || {
                let writable = folder.filter(|f| f.is_dir()).map(|f| rustix::fs::access(&f, rustix::fs::Access::WRITE_OK).is_ok());
                (writable, target.symlink_metadata().is_ok())
            });
            let Ok((writable, exists)) = looked.await else { return };
            match writable {
                None => return window.complain("This folder does not exist. Check the path and try again."),
                Some(false) => return window.complain("You don't have permission to save in this location. Choose another folder."),
                Some(true) => {}
            }
            if exists {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let text = dialogs::label(&format!("{name} already exists.\nDo you want to replace it?"), "text");
                if dialogs::ask(Some(&window.parent()), "Confirm Save As", &text, &["Yes", "No"], None).await.0 != Some(0) {
                    return;
                }
            }
            window.finish(vec![path]);
        });
    }

    fn finish(self: &Rc<Self>, paths: Vec<PathBuf>) {
        let Some(picker) = &self.picker else { return };
        if let Some(folder) = paths.first().and_then(|p| p.parent()) {
            let uri = gio::File::for_path(folder).uri().to_string();
            crate::settings::change(|s| s.picker_folder = Some(uri));
        }
        let choices = picker.choices.iter().map(|(choice, widget)| {
            let value = match (widget.downcast_ref::<gtk::CheckButton>(), widget.downcast_ref::<gtk::DropDown>()) {
                (Some(tick), _) => tick.is_active().to_string(),
                (_, Some(list)) => choice.options.get(list.selected() as usize).map(|(id, _)| id.clone()).unwrap_or_default(),
                _ => String::new(),
            };
            (choice.id.clone(), value)
        });
        let answer = Answer {
            uris: paths.iter().map(|p| gio::File::for_path(p).uri().into()).collect(),
            kind: picker.kind.get(),
            choices: choices.collect(),
        };
        if let Some(sender) = picker.answer.take() {
            // The program may have given up meanwhile.
            sender.send(answer).ok();
        }
        self.window.close();
    }

    /// A double click or Enter on files.
    pub fn picked(self: &Rc<Self>, files: Vec<Rc<Meta>>) {
        match files.as_slice() {
            [one] if one.is_dir => self.go(Location::Folder(one.destination())),
            [] => {}
            _ => {
                let Some(picker) = &self.picker else { return };
                if files.iter().any(|f| f.is_dir) {
                    return self.accept(false);
                }
                let names: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
                match (&picker.goal, files[0].file.0.path()) {
                    (Goal::Open { .. }, _) => {
                        let paths: Vec<PathBuf> = files.iter().filter_map(|f| f.file.0.path()).collect();
                        if paths.len() < files.len() {
                            return self.complain("This file is not on a disk, so the program cannot open it.");
                        }
                        self.check(paths);
                    }
                    (Goal::Save(_), Some(path)) => {
                        picker.name.set_text(names[0]);
                        self.save(path);
                    }
                    _ => self.complain("Choose a folder, not a file."),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_in_the_box() {
        assert_eq!(quoted(&["a b", "c"]), r#""a b" "c""#);
        assert_eq!(unquoted(r#""a b" "c""#), ["a b", "c"]);
        assert_eq!(unquoted(" one.txt "), ["one.txt"]);
        assert!(unquoted("  ").is_empty());
        assert_eq!(unquoted("\""), ["\""]);
    }

    #[test]
    fn what_a_typed_name_means() {
        let here = Some(Path::new("/tmp/x"));
        assert_eq!(resolve("a.txt", here), Some("/tmp/x/a.txt".into()));
        assert_eq!(resolve("/etc/a", here), Some("/etc/a".into()));
        assert_eq!(resolve("~/a", None), Some(glib::home_dir().join("a")));
        assert_eq!(resolve("~a", here), Some("/tmp/x/~a".into()));
        assert_eq!(resolve("a", None), None);
    }

    #[test]
    fn endings() {
        assert_eq!(with_ending("tablo", Some(".sql")), "tablo.sql");
        assert_eq!(with_ending("tablo.txt", Some(".sql")), "tablo.txt");
        assert_eq!(with_ending("tablo", None), "tablo");
        assert_eq!((stem("a.b.sql"), stem(".gizli"), stem("x.tar.gz"), stem("ad")), ("a.b", ".gizli", "x", "ad"));
    }

    #[test]
    fn nothing_is_replaced_when_saving_many() {
        let folder = std::env::temp_dir().join(format!("snowy-picker-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("a.txt"), "").unwrap();
        std::fs::write(folder.join("a (1).txt"), "").unwrap();
        assert_eq!(free(&folder, Path::new("a.txt")), folder.join("a (2).txt"));
        assert_eq!(free(&folder, Path::new("b.txt")), folder.join("b.txt"));
        std::fs::remove_dir_all(folder).unwrap();
    }
}
