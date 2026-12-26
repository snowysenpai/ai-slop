//! What the user can do with files: the commands, their menus and their keys.

use std::path::Path;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use snowy_ui::glyph;

use crate::files::{self, Meta, Sort};
use crate::glyphs as icons;
use crate::menu::{self, choice, entry, Row};
use crate::copying::Task;
use crate::ops::{self, Verb};
use crate::places::{self, in_trash, Drive, Location};
use crate::view::Mode;
use crate::window::Window;
use crate::{clip, dialogs, pages, props, settings};

/// Which commands make sense now.
pub struct Can {
    /// New files can be made here.
    pub create: bool,
    pub paste: bool,
    /// The selected files can be renamed or moved away.
    pub change: bool,
}

impl Window {
    pub fn can(&self, location: &Location, files: &[Rc<Meta>]) -> Can {
        let searching = self.tab().is_some_and(|t| t.view.is_search());
        let create = location.file().is_some_and(|f| !in_trash(f) && !f.has_uri_scheme("network")) && !searching;
        let change = !files.is_empty() && files.iter().all(|f| !in_trash(&f.file.0) && f.target.is_none());
        Can { create, paste: create && clip::has_files(&self.window.clipboard()), change }
    }

    fn can_now(&self) -> Can {
        self.can(&self.tab().map_or(Location::Home, |t| t.location()), &self.selected())
    }

    pub fn selected(&self) -> Vec<Rc<Meta>> {
        self.tab().map(|t| t.view.selected()).unwrap_or_default()
    }

    pub fn connect_commands(self: &Rc<Self>) {
        let c = &self.commands;
        self.on_click(&c.cut, |w| w.copy(true));
        self.on_click(&c.copy, |w| w.copy(false));
        self.on_click(&c.paste, Self::paste);
        self.on_click(&c.rename, |w| w.rename_selected());
        self.on_click(&c.delete, |w| w.delete(false));
        self.on_click(&c.details, Self::toggle_details);
        self.on_click(&c.new, |w| {
            let rows = vec![
                w.act(glyph::FOLDER, "Folder", "Ctrl+Shift+N", |w| w.create("New folder", true)),
                w.act(icons::FILE, "Text Document", "", |w| w.create("New Text Document.txt", false)),
            ];
            menu::open(&w.commands.new, None, rows);
        });
        self.on_click(&c.sort, |w| menu::open(&w.commands.sort, None, w.sort_rows()));
        self.on_click(&c.view, |w| menu::open(&w.commands.view, None, w.view_rows()));
        self.on_click(&c.more, |w| menu::open(&w.commands.more, None, w.more_rows()));
    }

    /// A menu entry that acts on this window.
    fn act(self: &Rc<Self>, icon: &'static str, label: &str, keys: &'static str, action: impl Fn(&Rc<Self>) + 'static) -> Row {
        let weak = Rc::downgrade(self);
        entry(icon, label, keys, move || {
            if let Some(window) = weak.upgrade() {
                action(&window);
            }
        })
    }

    fn pick(self: &Rc<Self>, label: &str, chosen: bool, action: impl Fn(&Rc<Self>) + 'static) -> Row {
        let weak = Rc::downgrade(self);
        choice(label, chosen, move || {
            if let Some(window) = weak.upgrade() {
                action(&window);
            }
        })
    }

    /// Pins folders to Quick access, or takes them out if all of them are there.
    fn pin_row(self: &Rc<Self>, folders: Vec<gio::File>) -> Row {
        let pinned = places::quick();
        let on = !folders.iter().all(|f| pinned.iter().any(|p| p.equal(f)));
        let able = !folders.is_empty() && folders.iter().all(places::can_pin);
        let row = self.act(icons::PIN, if on || !able { "Pin to Quick access" } else { "Unpin from Quick access" }, "", move |_| {
            places::pin(&folders, on);
            Self::pins_changed();
        });
        row.enable(able)
    }

    fn sort_rows(self: &Rc<Self>) -> Vec<Row> {
        let Some(tab) = self.tab() else { return Vec::new() };
        let (now, descending) = tab.view.order();
        let sort = |w: &Rc<Self>, sort, descending| {
            if let Some(tab) = w.tab() {
                tab.view.sort_by(sort, descending);
            }
        };
        let mut rows: Vec<_> = [("Name", Sort::Name), ("Date modified", Sort::Date), ("Type", Sort::Type), ("Size", Sort::Size)]
            .into_iter()
            .map(|(name, by)| self.pick(name, now == by, move |w| sort(w, by, descending)))
            .collect();
        rows.push(Row::Line);
        rows.push(self.pick("Ascending", !descending, move |w| sort(w, now, false)));
        rows.push(self.pick("Descending", descending, move |w| sort(w, now, true)));
        rows
    }

    fn view_rows(self: &Rc<Self>) -> Vec<Row> {
        let now = self.tab().map(|t| t.view.mode());
        let mut rows: Vec<_> = Mode::ALL.into_iter().map(|(mode, name)| self.pick(name, now == Some(mode), move |w| w.set_mode(mode))).collect();
        rows.push(Row::Line);
        rows.push(self.pick("Show hidden files", settings::get().hidden_files, Self::toggle_hidden));
        rows
    }

    fn more_rows(self: &Rc<Self>) -> Vec<Row> {
        let location = self.tab().map_or(Location::Home, |t| t.location());
        let is_folder = location.file().is_some();
        let mut rows = Vec::new();
        if location.file().is_some_and(in_trash) {
            rows.push(self.act(icons::TRASH, "Empty Recycle Bin", "", Self::empty_trash));
            rows.push(self.act(icons::RESTORE, "Restore the selected items", "", Self::restore).enable(!self.selected().is_empty()));
            rows.push(Row::Line);
        }
        rows.push(self.act(icons::SELECT, "Select all", "Ctrl+A", Self::select_all).enable(is_folder));
        rows.push(self.act("", "Select none", "", Self::select_none).enable(is_folder));
        rows.push(self.act("", "Invert selection", "", Self::invert).enable(is_folder));
        rows.push(Row::Line);
        rows.push(self.pin_row(location.file().cloned().into_iter().collect()));
        rows.push(self.act(icons::LINK, "Copy path", "Ctrl+Shift+C", Self::copy_path).enable(is_folder));
        rows.push(self.act(glyph::TERMINAL, "Open in Terminal", "", |w| w.terminal(None)).enable(location.file().is_some_and(|f| f.path().is_some())));
        rows.push(self.act(icons::EYE, if settings::get().hidden_files { "Hide hidden files" } else { "Show hidden files" }, "Ctrl+H", Self::toggle_hidden));
        rows.push(Row::Line);
        rows.push(self.act(icons::INFO, "Properties", "Alt+Enter", Self::properties).enable(is_folder));
        rows
    }

    /// The right-click menu of the selected files, or of the folder if there are none.
    pub fn file_menu(self: &Rc<Self>, parent: &impl IsA<gtk::Widget>, at: (f64, f64)) {
        let (files, can) = (self.selected(), self.can_now());
        let Some(first) = files.first().cloned() else { return menu::open(parent, Some(at), self.folder_rows()) };
        if in_trash(&first.file.0) {
            return menu::open(parent, Some(at), vec![
                self.act(icons::RESTORE, "Restore", "", Self::restore),
                self.act(icons::TRASH, "Delete permanently", "Del", |w| w.delete(true)),
                Row::Line,
                self.act(icons::INFO, "Properties", "Alt+Enter", Self::properties),
            ]);
        }
        let act = |action: fn(&Rc<Self>)| -> Box<dyn Fn()> {
            let weak = Rc::downgrade(self);
            Box::new(move || weak.upgrade().iter().for_each(action))
        };
        let mut rows = vec![Row::Icons(vec![
            (icons::CUT, icons::CUT_IN, "Cut", can.change, act(|w| w.copy(true))),
            (icons::COPY, icons::COPY_IN, "Copy", true, act(|w| w.copy(false))),
            (icons::PASTE, icons::PASTE_IN, "Paste", can.paste, act(Self::paste)),
            (icons::RENAME, icons::RENAME_IN, "Rename", can.change, act(|w| w.rename_selected())),
            (icons::TRASH, "", "Delete", can.change, act(|w| w.delete(false))),
        ])];
        rows.push(Row::Line);
        rows.push(self.act(icons::OPEN, "Open", "Enter", |w| w.open_files(w.selected())));
        if files.iter().all(|f| f.is_dir) {
            rows.push(self.act(icons::TAB, "Open in new tab", "", |w| {
                w.selected().iter().for_each(|f| w.add_tab(Location::Folder(f.destination()), false));
            }));
            rows.push(self.pin_row(files.iter().map(|f| f.destination()).collect()));
        } else if files.len() == 1 {
            let chosen = first.clone();
            rows.push(self.act("", "Open with…", "", move |w| props::open_with(&w.parent(), &chosen)));
        }
        if self.tab().is_some_and(|t| t.view.is_search()) && files.len() == 1 {
            let file = first.file.0.clone();
            rows.push(self.act(glyph::FOLDER, "Open file location", "", move |w| w.show_in_folder(&file)));
        }
        if files.len() == 1 && first.is_dir {
            if let Some(path) = first.file.0.path() {
                rows.push(self.act(glyph::TERMINAL, "Open in Terminal", "", move |w| w.terminal(Some(&path))));
            }
        }
        rows.push(Row::Line);
        rows.push(self.act(icons::LINK, "Copy as path", "Ctrl+Shift+C", Self::copy_path));
        rows.push(self.act(icons::INFO, "Properties", "Alt+Enter", Self::properties));
        menu::open(parent, Some(at), rows);
    }

    fn folder_rows(self: &Rc<Self>) -> Vec<Row> {
        let (can, location) = (self.can_now(), self.tab().map_or(Location::Home, |t| t.location()));
        let mut rows = Vec::new();
        if location.file().is_some_and(in_trash) {
            rows.push(self.act(icons::TRASH, "Empty Recycle Bin", "", Self::empty_trash));
        } else {
            rows.push(self.act(glyph::FOLDER, "New folder", "Ctrl+Shift+N", |w| w.create("New folder", true)).enable(can.create));
            rows.push(self.act(icons::FILE, "New text document", "", |w| w.create("New Text Document.txt", false)).enable(can.create));
            rows.push(self.act(icons::PASTE, "Paste", "Ctrl+V", Self::paste).enable(can.paste));
        }
        rows.push(Row::Line);
        rows.push(self.act(glyph::REFRESH, "Refresh", "F5", Self::refresh));
        rows.push(self.act(icons::SELECT, "Select all", "Ctrl+A", Self::select_all));
        rows.push(self.pick("Show hidden files", settings::get().hidden_files, Self::toggle_hidden));
        rows.push(Row::Line);
        rows.push(self.act(glyph::TERMINAL, "Open in Terminal", "", |w| w.terminal(None)).enable(location.file().is_some_and(|f| f.path().is_some())));
        rows.push(self.act(icons::INFO, "Properties", "Alt+Enter", Self::properties));
        rows
    }

    /// The menu of a place in the left pane or on a page.
    pub fn place_menu(self: &Rc<Self>, parent: &gtk::Widget, at: (f64, f64), location: &Location, drive: Option<&Drive>) {
        let (one, two, three) = (location.clone(), location.clone(), location.clone());
        let mut rows = vec![
            self.act(icons::OPEN, "Open", "", move |w| w.go(one.clone())),
            self.act(icons::TAB, "Open in new tab", "", move |w| w.add_tab(two.clone(), false)),
        ];
        if let Some(file) = location.file().filter(|f| places::can_pin(f)) {
            rows.push(self.pin_row(vec![file.clone()]));
        }
        if location.file().is_some_and(|f| f.equal(&places::trash())) {
            rows.push(self.act(icons::TRASH, "Empty Recycle Bin", "", Self::empty_trash));
        }
        if let Some(drive) = drive.filter(|d| d.mount.is_some()).cloned() {
            rows.push(self.act(icons::EJECT, "Eject", "", move |w| pages::eject(w, &drive)));
        }
        if location.file().is_some() {
            rows.push(Row::Line);
            rows.push(self.act(icons::INFO, "Properties", "", move |w| props::show_location(&w.parent(), &three)));
        }
        menu::open(parent, Some(at), rows);
    }

    pub fn drive_menu(self: &Rc<Self>, parent: &gtk::Widget, at: (f64, f64), drive: &Drive) {
        match drive.root() {
            Some(root) => self.place_menu(parent, at, &Location::Folder(root), Some(drive)),
            None => {
                let drive = drive.clone();
                menu::open(parent, Some(at), vec![self.act(icons::OPEN, "Open", "", move |w| pages::open_drive(w, &drive))]);
            }
        }
    }

    pub fn recent_menu(self: &Rc<Self>, parent: &gtk::Widget, at: (f64, f64), file: &gio::File) {
        let (one, two, three, uri) = (file.clone(), file.clone(), file.clone(), file.uri());
        menu::open(parent, Some(at), vec![
            self.act(icons::OPEN, "Open", "", move |w| w.open_unknown(one.clone())),
            self.act(glyph::FOLDER, "Open file location", "", move |w| w.show_in_folder(&two)),
            self.act("", "Remove from Recent", "", move |w| {
                if let Err(err) = gtk::RecentManager::default().remove_item(&uri) {
                    eprintln!("could not remove {uri} from the recent files: {err}");
                }
                w.refresh();
            }),
            Row::Line,
            self.act(icons::INFO, "Properties", "", move |w| props::show_location(&w.parent(), &Location::Folder(three.clone()))),
        ]);
    }

    fn show_in_folder(self: &Rc<Self>, file: &gio::File) {
        let Some(folder) = file.parent() else { return };
        self.go(Location::Folder(folder));
        if let Some(tab) = self.tab() {
            tab.view.select_files(&[file.clone()], false);
        }
    }

    // Commands

    pub fn set_mode(self: &Rc<Self>, mode: Mode) {
        if let Some(tab) = self.tab() {
            tab.view.set_mode(mode);
        }
        settings::change(|s| s.mode = mode);
        self.queue_update();
    }

    fn toggle_hidden(self: &Rc<Self>) {
        settings::change(|s| s.hidden_files = !s.hidden_files);
        self.each_view(|v| v.show_hidden_changed());
    }

    fn select_all(self: &Rc<Self>) {
        if let Some(tab) = self.tab() {
            tab.view.selection.select_all();
        }
    }

    fn select_none(self: &Rc<Self>) {
        if let Some(tab) = self.tab() {
            tab.view.selection.unselect_all();
        }
    }

    fn invert(self: &Rc<Self>) {
        let Some(tab) = self.tab() else { return };
        let selection = &tab.view.selection;
        let new = gtk::Bitset::new_range(0, selection.n_items());
        new.subtract(&selection.selection());
        selection.set_selection(&new, &gtk::Bitset::new_range(0, selection.n_items()));
    }

    fn copy_path(self: &Rc<Self>) {
        let mut paths: Vec<_> = self.selected().iter().map(|f| f.file.0.parse_name().to_string()).collect();
        if paths.is_empty() {
            paths.extend(self.tab().map(|t| t.location().address()));
        }
        self.window.clipboard().set_text(&paths.join("\n"));
    }

    fn copy(self: &Rc<Self>, cut: bool) {
        let files: Vec<_> = self.selected().iter().map(|f| f.file.0.clone()).collect();
        if files.is_empty() || (cut && !self.can_now().change) {
            return;
        }
        clip::set(&self.window.clipboard(), &files, cut);
        self.show_cut();
        self.queue_update();
    }

    fn paste(self: &Rc<Self>) {
        let Some(tab) = self.tab() else { return };
        let (Some(folder), true) = (tab.view.folder(), self.can_now().paste) else { return };
        let (window, tab) = (self.clone(), Rc::downgrade(&tab));
        glib::spawn_future_local(async move {
            let clipboard = window.window.clipboard();
            let (verb, files) = match clip::get(&clipboard).await {
                Ok((_, files)) if files.is_empty() => return,
                Ok(found) => found,
                Err(err) => return dialogs::error(Some(&window.parent()), "Paste", err.message()),
            };
            let before = clipboard.content();
            let outcome = window.transfer(verb, files, folder.clone()).await;
            // Moved files are no longer where the clipboard says. It may hold something newer by now.
            if verb == Verb::Move && outcome.whole && before.is_some() && clipboard.content() == before {
                clip::clear(&clipboard);
                window.show_cut();
            }
            window.reveal(&tab, &folder, &outcome.created, false);
        });
    }

    async fn transfer(self: &Rc<Self>, verb: Verb, files: Vec<gio::File>, folder: gio::File) -> dialogs::Outcome {
        let action = if verb == Verb::Copy { "Copying" } else { "Moving" };
        let task = Task { action, count: files.len() as u32, from: files.first().and_then(|f| f.parent()), to: Some(folder.clone()), bytes: true };
        dialogs::work(Some(self.parent()), task, move |engine| engine.transfer(verb, &files, &folder)).await
    }

    /// Files were dropped on a folder.
    pub fn drop_files(self: &Rc<Self>, mut files: Vec<gio::File>, folder: gio::File, drop: Option<gdk::Drop>) {
        // Dropping a folder on itself is a slip of the hand.
        files.retain(|f| !f.equal(&folder) && !(in_trash(f) && in_trash(&folder)));
        if files.is_empty() {
            return;
        }
        let action = drop.as_ref().map_or(gdk::DragAction::COPY, |d| crate::view::preferred(d, d.drag().is_some()));
        let free = drop.is_some_and(|d| d.actions().contains(gdk::DragAction::COPY | gdk::DragAction::MOVE));
        let (window, tab) = (self.clone(), self.tab().as_ref().map(Rc::downgrade).unwrap_or_default());
        glib::spawn_future_local(async move {
            if in_trash(&folder) {
                return window.trash(files).await;
            }
            // Like Windows: to another disk it is a copy, unless the user holds Shift.
            let first = files[0].clone();
            let near = gio::spawn_blocking(glib::clone!(#[strong] folder, move || ops::same_disk(&first, &folder))).await;
            let verb = if action == gdk::DragAction::MOVE && (!free || near.unwrap_or(false)) { Verb::Move } else { Verb::Copy };
            let outcome = window.transfer(verb, files, folder.clone()).await;
            window.reveal(&tab, &folder, &outcome.created, false);
        });
    }

    async fn trash(self: &Rc<Self>, files: Vec<gio::File>) {
        let task = Task { action: "Deleting", count: files.len() as u32, from: files.first().and_then(|f| f.parent()), to: None, bytes: false };
        dialogs::work(Some(self.parent()), task, move |engine| engine.trash(&files)).await;
        self.each_view(|v| if v.folder().is_some() { v.refresh() });
    }

    /// Puts the selected files into the trash; deletes them for good if wanted, or if they are there already.
    pub fn delete(self: &Rc<Self>, for_good: bool) {
        let files = self.selected();
        let Some(first) = files.first() else { return };
        let for_good = for_good || in_trash(&first.file.0);
        if !for_good && !self.can_now().change {
            return;
        }
        let name = Self::name_of_selection(&files);
        let files: Vec<_> = files.iter().map(|f| f.file.0.clone()).collect();
        let window = self.clone();
        glib::spawn_future_local(async move {
            if for_good {
                window.delete_for_good(files, &format!("Are you sure you want to permanently delete {name}? This cannot be undone.")).await;
            } else {
                window.trash(files).await;
            }
        });
    }

    async fn delete_for_good(self: &Rc<Self>, files: Vec<gio::File>, question: &str) {
        let (answer, _) = dialogs::ask(Some(&self.parent()), "Delete Permanently", &dialogs::label(question, "text"), &["Delete", "Cancel"], None).await;
        if answer != Some(0) {
            return;
        }
        let task = Task { action: "Deleting", count: files.len() as u32, from: files.first().and_then(|f| f.parent()), to: None, bytes: false };
        dialogs::work(Some(self.parent()), task, move |engine| engine.delete(&files)).await;
        self.each_view(|v| if v.folder().is_some() { v.refresh() });
    }

    fn empty_trash(self: &Rc<Self>) {
        let window = self.clone();
        glib::spawn_future_local(async move {
            let listed = gio::spawn_blocking(|| files::list(&places::trash(), &gio::Cancellable::new())).await;
            let files: Vec<_> = match listed {
                Ok(Ok(files)) => files.into_iter().map(|m| m.file.0).collect(),
                Ok(Err(err)) => return dialogs::error(Some(&window.parent()), "Recycle Bin", err.message()),
                Err(_) => return,
            };
            if files.is_empty() {
                return dialogs::error(Some(&window.parent()), "Recycle Bin", "The Recycle Bin is empty.");
            }
            let question = format!("Are you sure you want to permanently delete {} in the Recycle Bin? This cannot be undone.", files::items(files.len() as u32));
            window.delete_for_good(files, &question).await;
        });
    }

    fn restore(self: &Rc<Self>) {
        let files: Vec<_> = self.selected().iter().filter_map(|f| Some((f.file.0.clone(), f.origin.clone()?))).collect();
        if files.is_empty() {
            return dialogs::error(Some(&self.parent()), "Restore", "It is not known where these items came from.");
        }
        let window = self.clone();
        glib::spawn_future_local(async move {
            let task = Task { action: "Restoring", count: files.len() as u32, from: None, to: None, bytes: true };
            dialogs::work(Some(window.parent()), task, move |engine| engine.restore(&files)).await;
            window.each_view(|v| if v.folder().is_some() { v.refresh() });
        });
    }

    fn create(self: &Rc<Self>, name: &'static str, is_folder: bool) {
        let Some(tab) = self.tab() else { return };
        let (Some(folder), true) = (tab.view.folder(), self.can_now().create) else { return };
        let (window, tab) = (self.clone(), Rc::downgrade(&tab));
        glib::spawn_future_local(async move {
            let made = gio::spawn_blocking(glib::clone!(#[strong] folder, move || ops::create(&folder, name, is_folder))).await;
            match made {
                Ok(Ok(file)) => window.reveal(&tab, &folder, &[file], true),
                Ok(Err(why)) => dialogs::error(Some(&window.parent()), "New", &why),
                Err(_) => {}
            }
        });
    }

    /// Asks for a new name right below the first selected file.
    pub fn rename_selected(self: &Rc<Self>) {
        let (files, can) = (self.selected(), self.can_now());
        let (Some(tab), Some(meta), true) = (self.tab(), files.first().cloned(), can.change) else { return };
        let old = ops::name_of(&meta.file.0);
        let entry = gtk::Entry::builder().text(&old).width_chars(34).build();
        let problem = gtk::Label::builder().xalign(0.0).css_classes(["problem"]).visible(false).wrap(true).max_width_chars(34).build();
        let content = dialogs::column(6);
        content.append(&entry);
        content.append(&problem);
        let popover = gtk::Popover::builder().child(&content).has_arrow(false).css_classes(["menu", "rename"]).halign(gtk::Align::Start).build();
        popover.set_position(gtk::PositionType::Bottom);
        // The row itself may be replaced while the name is typed, so the list holds the entry.
        popover.set_parent(&tab.view.root);
        let place = tab.view.cell_of(&meta.file.0).and_then(|c| c.compute_bounds(&tab.view.root));
        if let Some(place) = place {
            popover.set_pointing_to(Some(&gdk::Rectangle::new(place.x() as i32, place.y() as i32, place.width() as i32, place.height() as i32)));
            if place.height() < 40.0 {
                // Over the old name, as if it was changed in its place.
                popover.set_offset(10, -(place.height() as i32) - 14);
            }
        }
        let weak = Rc::downgrade(self);
        entry.connect_activate(glib::clone!(#[weak] popover, #[weak] problem, move |entry| {
            let Some(window) = weak.upgrade() else { return };
            let name = entry.text().to_string();
            if name == ops::name_of(&meta.file.0) {
                return popover.popdown();
            }
            match ops::rename_to(&meta.file.0, &name) {
                Ok(file) => {
                    popover.popdown();
                    if places::pin_renamed(&meta.file.0, &file) {
                        Self::pins_changed();
                    }
                    if let (Some(tab), Some(folder)) = (window.tab(), file.parent()) {
                        window.reveal(&Rc::downgrade(&tab), &folder, &[file], false);
                    }
                }
                Err(why) => {
                    problem.set_label(&why);
                    problem.set_visible(true);
                }
            }
        }));
        let view = Rc::downgrade(&tab.view);
        popover.connect_closed(move |popover| {
            let (popover, view) = (popover.clone(), view.clone());
            glib::idle_add_local_once(move || {
                popover.unparent();
                if let Some(view) = view.upgrade() {
                    view.focus();
                }
            });
        });
        menu::close();
        popover.popup();
        entry.grab_focus();
        // The ending mostly stays.
        let stem = if files[0].is_dir { None } else { Path::new(&old).file_stem().map(|s| s.to_string_lossy().chars().count() as i32) };
        entry.select_region(0, stem.unwrap_or(-1));
    }

    fn properties(self: &Rc<Self>) {
        let files = self.selected();
        if !files.is_empty() {
            props::show(&self.parent(), files);
        } else if let Some(tab) = self.tab() {
            props::show_location(&self.parent(), &tab.location());
        }
    }

    /// Opens folders in here and files with their programs.
    pub fn open_files(self: &Rc<Self>, files: Vec<Rc<Meta>>) {
        if self.picker.is_some() {
            return self.picked(files);
        }
        if files.first().is_some_and(|f| in_trash(&f.file.0)) && !files[0].is_dir {
            return self.properties();
        }
        if files.len() > 15 {
            return dialogs::error(Some(&self.parent()), "Open", "Too many items are selected. Open at most 15 at once.");
        }
        let (folders, others): (Vec<_>, Vec<_>) = files.into_iter().partition(|f| f.is_dir);
        for file in others {
            self.launch(file);
        }
        // The first folder replaces the list with the others in it, so it is last.
        for folder in folders.iter().skip(1) {
            self.add_tab(Location::Folder(folder.destination()), false);
        }
        if let Some(folder) = folders.first() {
            self.go(Location::Folder(folder.destination()));
        }
    }

    fn launch(self: &Rc<Self>, meta: Rc<Meta>) {
        let context = WidgetExt::display(&self.window).app_launch_context();
        // Shortcuts start their program only if they were allowed to.
        if meta.executable && meta.content == "application/x-desktop" {
            if let Some(app) = meta.file.0.path().and_then(gio::DesktopAppInfo::from_filename) {
                if let Err(err) = app.launch(&[], Some(&context)) {
                    dialogs::error(Some(&self.parent()), &meta.name, err.message());
                }
                return;
            }
        }
        // Files that are not on a disk need a program that can read addresses.
        let Some(app) = gio::AppInfo::default_for_type(&meta.content, meta.file.0.path().is_none()) else {
            return props::open_with(&self.parent(), &meta);
        };
        match app.launch_uris(&[&meta.uri()], Some(&context)) {
            Ok(()) => remember(&meta),
            Err(err) => dialogs::error(Some(&self.parent()), &meta.name, err.message()),
        }
    }

    /// Opens a terminal in a folder, or in the one that is shown.
    fn terminal(self: &Rc<Self>, folder: Option<&Path>) {
        let shown = self.tab().and_then(|t| t.location().file().and_then(|f| f.path()));
        let Some(folder) = folder.map(Path::to_owned).or(shown) else { return };
        let beside = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.join("snowy-terminal"))).filter(|p| p.is_file());
        let own = beside.or_else(|| glib::find_program_in_path("snowy-terminal")).map(|p| (p, "-d"));
        let Some((program, option)) = own.or_else(|| glib::find_program_in_path("konsole").map(|p| (p, "--workdir"))) else {
            return dialogs::error(Some(&self.parent()), "Open in Terminal", "No terminal is installed.");
        };
        let arguments = [program.as_os_str(), option.as_ref(), folder.as_os_str()];
        if let Err(err) = gio::Subprocess::newv(&arguments, gio::SubprocessFlags::NONE) {
            dialogs::error(Some(&self.parent()), "Open in Terminal", err.message());
        }
    }

    // Keys

    /// Returns true if the key was a command.
    pub fn key(self: &Rc<Self>, key: gdk::Key, state: gdk::ModifierType) -> bool {
        use gdk::Key;
        let held = |mask| state.contains(mask);
        let (control, shift, alt) = (held(gdk::ModifierType::CONTROL_MASK), held(gdk::ModifierType::SHIFT_MASK), held(gdk::ModifierType::ALT_MASK));
        let focus = gtk::prelude::RootExt::focus(&self.window);
        let writing = focus.as_ref().is_some_and(|f| f.is::<gtk::Text>());
        // A name that is being typed in a small window of its own gets all keys.
        if focus.as_ref().is_some_and(|f| f.ancestor(gtk::Popover::static_type()).is_some()) {
            return false;
        }
        if self.picker.is_some() {
            match (control, key.to_lower()) {
                (true, Key::t | Key::w | Key::Tab | Key::ISO_Left_Tab) => return true,
                (true, Key::n) if !shift => return true,
                (false, Key::Escape) if !self.end_address() => {
                    if self.search.text().is_empty() {
                        self.window.close();
                    } else {
                        self.search.set_text("");
                    }
                    return true;
                }
                _ => {}
            }
        }
        match (control, alt, shift, key.to_lower()) {
            (true, false, false, Key::t) => self.add_tab(Location::Home, true),
            (true, false, false, Key::w) => drop(self.tab().map(|t| self.close_tab(&t))),
            (true, false, _, Key::Tab | Key::ISO_Left_Tab) => self.switch_tab(if shift { -1 } else { 1 }),
            (true, false, false, Key::n) => {
                if let Some(app) = self.window.application() {
                    Self::open(&app, vec![self.tab().map_or(Location::Home, |t| t.location())]);
                }
            }
            (true, false, false, Key::l) | (false, true, false, Key::d) | (false, false, false, Key::F4) => self.edit_address(),
            (true, false, false, Key::f) | (false, false, false, Key::F3) => drop(self.search.grab_focus()),
            (true, false, false, Key::h) => self.toggle_hidden(),
            (false, false, false, Key::F5) | (true, false, false, Key::r) => self.refresh(),
            (false, true, false, Key::Left) => self.step(-1),
            (false, true, false, Key::Right) => self.step(1),
            (false, true, false, Key::Up) => self.go_up(),
            (false, false, false, Key::Escape) if self.end_address() => {}
            (false, false, false, Key::Escape) if writing => {
                self.search.set_text("");
                if let Some(tab) = self.tab() {
                    tab.view.focus();
                }
            }
            _ if writing => return false,
            (false, false, false, Key::BackSpace) => self.step(-1),
            (false, false, false, Key::F2) => self.rename_selected(),
            (false, false, _, Key::Delete | Key::KP_Delete) => self.delete(shift),
            (false, false, true, Key::F10) | (false, false, false, Key::Menu) => self.menu_by_key(),
            (true, false, false, Key::a) => self.select_all(),
            (true, false, false, Key::c) => self.copy(false),
            (true, false, false, Key::x) => self.copy(true),
            (true, false, false, Key::v) => self.paste(),
            (true, false, true, Key::n) => self.create("New folder", true),
            (true, false, true, Key::c) => self.copy_path(),
            (false, true, false, Key::Return | Key::KP_Enter) => self.properties(),
            _ => return false,
        }
        true
    }

    fn menu_by_key(self: &Rc<Self>) {
        let Some(tab) = self.tab().filter(|t| t.location().file().is_some()) else { return };
        let cell = self.selected().first().and_then(|f| tab.view.cell_of(&f.file.0));
        let place = cell.and_then(|c| c.compute_bounds(&tab.view.root));
        self.file_menu(&tab.view.root, place.map_or((20.0, 40.0), |p| (f64::from(p.x()) + 20.0, f64::from(p.y() + p.height()))));
    }
}

/// Adds a file to the list of recent files that all desktops share.
pub fn remember(meta: &Meta) {
    if !gtk::RecentManager::default().add_item(&meta.uri()) {
        eprintln!("could not add {} to the recent files", meta.name);
    }
}
