//! The desktop itself: background, the files of the Desktop folder, and the blue box that selects them.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

use gtk::prelude::*;
use gtk::{gdk, gio, glib, graphene, pango};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::flyout::{menu_at, Entries};
use crate::Shell;

/// The least room of one icon, and around all of them.
const CELL: (i32, i32) = (92, 104);
const EDGE: i32 = 6;
const TASKBAR: i32 = 48;
const WANTED: &str = "standard::name,standard::display-name,standard::type,standard::icon,standard::is-hidden,thumbnail::path";

/// Marks what is dragged as icons of the desktop, for those that are no files too.
const DRAGGED: &str = "application/x-snowy-desktop-icons";

/// Column and row.
type Place = (i32, i32);

/// One desktop for every screen, made anew when a screen comes or goes or its settings change.
#[derive(Default)]
pub struct Desktops {
    all: Vec<Rc<Desktop>>,
}

impl Desktops {
    pub fn show(&mut self, app: &gtk::Application, shell: &Rc<Shell>) {
        // The main screen has the icons.
        let new = screens().iter().map(|(screen, main)| Desktop::new(app, shell, screen, *main)).collect();
        for old in std::mem::replace(&mut self.all, new) {
            old.window.destroy();
        }
    }
}

thread_local! {
    /// The connector of the main screen, as the compositor says.
    static MAIN: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Returns whether that is another one than before.
pub fn set_main(name: Option<String>) -> bool {
    MAIN.with_borrow_mut(|main| std::mem::replace(main, name.clone()) != name)
}

/// All screens, and which is the main one.
pub fn screens() -> Vec<(gdk::Monitor, bool)> {
    let Some(display) = gdk::Display::default() else { return Vec::new() };
    let all: Vec<gdk::Monitor> = display.monitors().iter::<gdk::Monitor>().flatten().collect();
    let named = MAIN.with_borrow(|main| all.iter().position(|m| main.is_some() && m.connector().as_deref() == main.as_deref()));
    let built_in = || all.iter().position(|m| m.connector().is_some_and(|c| c.starts_with("eDP")));
    let main = named.or_else(built_in).unwrap_or(0);
    all.into_iter().enumerate().map(|(index, screen)| (screen, index == main)).collect()
}

/// What an icon stands for.
#[derive(Clone)]
enum Item {
    Trash,
    File { file: gio::File, folder: bool, program: Option<gio::DesktopAppInfo> },
}

struct Icon {
    item: Item,
    area: gtk::Box,
    selected: Cell<bool>,
}

impl Icon {
    fn select(&self, on: bool) {
        self.selected.set(on);
        if on {
            self.area.add_css_class("selected");
        } else {
            self.area.remove_css_class("selected");
        }
    }
}

struct Desktop {
    window: gtk::Window,
    shell: Weak<Shell>,
    place: gtk::Fixed,
    /// The box drawn with the mouse, in a layer over the icons.
    band: gtk::Box,
    layer: gtk::Fixed,
    /// The room for icons: width and height without the edges and the taskbar.
    room: Cell<(i32, i32)>,
    /// Where the press was that began to drag icons.
    dragging: Cell<Option<(f64, f64)>>,
    icons: RefCell<Vec<Rc<Icon>>>,
    /// What was selected when the box was begun with Ctrl held.
    kept: RefCell<Vec<bool>>,
    watch: RefCell<Option<gio::FileMonitor>>,
}

fn room(width: i32, height: i32) -> (i32, i32) {
    (width - 2 * EDGE, height - TASKBAR - 2 * EDGE)
}

/// How many icons fit beside and below each other.
fn grid(room: (i32, i32)) -> Place {
    ((room.0 / CELL.0).max(1), (room.1 / CELL.1).max(1))
}

/// From one icon to the next. What is left over goes between them, so that the last ones touch the edges too.
fn step(room: (i32, i32)) -> (f64, f64) {
    let one = |room: i32, cell: i32, count: i32| match count {
        1 => f64::from(cell),
        _ => f64::from(room - cell) / f64::from(count - 1),
    };
    let grid = grid(room);
    (one(room.0, CELL.0, grid.0), one(room.1, CELL.1, grid.1))
}

fn places_file() -> PathBuf {
    glib::user_config_dir().join("snowy/desktop.json")
}

/// Where the user put the icons, by file name.
fn places() -> HashMap<String, Place> {
    std::fs::read(places_file()).ok().and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default()
}

fn save_places(places: &HashMap<String, Place>) {
    let (file, new) = (places_file(), places_file().with_extension("json.new"));
    let saved = serde_json::to_vec_pretty(places).map_err(std::io::Error::from);
    if let Err(err) = saved.and_then(|text| std::fs::write(&new, text)).and_then(|()| std::fs::rename(&new, &file)) {
        report(&format!("could not save the places of the icons: {err}"));
    }
}

/// A place for every icon: its own if there is room, else the first free one, column by column.
fn lay_out(names: &[String], own: &HashMap<String, Place>, grid: Place) -> Vec<Place> {
    let mut taken: Vec<Place> = Vec::new();
    let mut found: Vec<Option<Place>> = Vec::new();
    for name in names {
        let place = own.get(name).copied().filter(|p| p.0 >= 0 && p.1 >= 0 && p.0 < grid.0 && p.1 < grid.1 && !taken.contains(p));
        taken.extend(place);
        found.push(place);
    }
    let mut free = (0..).map(|index| (index / grid.1, index % grid.1)).filter(|place| !taken.contains(place));
    found.into_iter().map(|place| place.or_else(|| free.next()).unwrap_or_default()).collect()
}

/// Moves the chosen icons by this many cells, or as near to that as there is room. The others stay.
fn shift(places: &mut [Place], chosen: &[bool], by: Place, grid: Place) {
    let mut taken: Vec<Place> = places.iter().zip(chosen).filter(|(_, chosen)| !**chosen).map(|(place, _)| *place).collect();
    for (place, _) in places.iter_mut().zip(chosen).filter(|(_, chosen)| **chosen) {
        let wish = ((place.0 + by.0).clamp(0, grid.0 - 1), (place.1 + by.1).clamp(0, grid.1 - 1));
        let all = (0..grid.0).flat_map(|column| (0..grid.1).map(move |row| (column, row)));
        let nearest = all.filter(|p| !taken.contains(p)).min_by_key(|p| (p.0 - wish.0).pow(2) + (p.1 - wish.1).pow(2));
        *place = nearest.unwrap_or(*place);
        taken.push(*place);
    }
}

impl Desktop {
    fn new(app: &gtk::Application, shell: &Rc<Shell>, monitor: &gdk::Monitor, main: bool) -> Rc<Self> {
        let window = gtk::Window::builder().application(app).css_classes(["wallpaper"]).build();
        window.init_layer_shell();
        window.set_namespace(Some("wallpaper"));
        window.set_layer(Layer::Background);
        window.set_monitor(Some(monitor));
        window.set_keyboard_mode(KeyboardMode::None);
        // Under the taskbar too.
        window.set_exclusive_zone(-1);
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            window.set_anchor(edge, true);
        }
        let config = shell.config.borrow().clone();
        let all = gtk::Overlay::new();
        let back = gtk::Box::builder().hexpand(true).vexpand(true).build();
        back.add_css_class(&snowy_ui::theme::class(config.theme.as_deref()));
        all.set_child(Some(&back));
        if let Some(path) = config.wallpaper.filter(|p| Path::new(p).is_file()) {
            let picture = gtk::Picture::for_filename(path);
            picture.set_content_fit(gtk::ContentFit::Cover);
            all.add_overlay(&picture);
        }
        let place = gtk::Fixed::new();
        all.add_overlay(&place);
        let band = gtk::Box::builder().css_classes(["band"]).visible(false).build();
        let layer = gtk::Fixed::builder().can_target(false).build();
        layer.put(&band, 0.0, 0.0);
        all.add_overlay(&layer);
        window.set_child(Some(&all));

        let this = Rc::new(Self {
            window,
            shell: Rc::downgrade(shell),
            place,
            band,
            layer,
            room: Cell::new(room(monitor.geometry().width(), monitor.geometry().height())),
            dragging: Cell::default(),
            icons: RefCell::default(),
            kept: RefCell::default(),
            watch: RefCell::default(),
        });
        this.connect_band(&all);
        this.connect_menu(&all);
        this.connect_drop(&all);
        if main && config.desktop_icons.unwrap_or(true) {
            this.watch_folder();
            this.fill();
        }
        // Another scale, resolution or orientation changes the room.
        let weak = Rc::downgrade(&this);
        this.window.connect_realize(move |window| {
            let (Some(surface), weak) = (window.surface(), weak.clone()) else { return };
            surface.connect_layout(move |_, width, height| {
                let new = room(width, height);
                if let Some(this) = weak.upgrade().filter(|this| this.room.replace(new) != new) {
                    this.arrange();
                }
            });
        });
        this.window.present();
        this
    }

    fn places(&self) -> Vec<Place> {
        let names: Vec<String> = self.icons.borrow().iter().map(|icon| icon.item.key()).collect();
        lay_out(&names, &places(), grid(self.room.get()))
    }

    fn arrange(&self) {
        let step = step(self.room.get());
        let at = |index: i32, step: f64| f64::from(EDGE) + (f64::from(index) * step).round();
        for (icon, (column, row)) in self.icons.borrow().iter().zip(self.places()) {
            self.place.move_(&icon.area, at(column, step.0), at(row, step.1));
        }
    }

    /// Lets the selected icons be dragged: to another place, into a folder, or as files to other programs.
    fn connect_drag(self: &Rc<Self>, icon: &Rc<Icon>) {
        let drag = gtk::DragSource::builder().actions(gdk::DragAction::COPY | gdk::DragAction::MOVE).build();
        let (weak, own) = (Rc::downgrade(self), Rc::downgrade(icon));
        drag.connect_prepare(move |drag, x, y| {
            let (this, icon) = (weak.upgrade()?, own.upgrade()?);
            if !icon.selected.get() {
                this.select_only(&icon);
            }
            let start = icon.area.compute_point(&this.layer, &graphene::Point::new(x as f32, y as f32))?;
            this.dragging.set(Some((f64::from(start.x()), f64::from(start.y()))));
            drag.set_icon(Some(&gtk::WidgetPaintable::new(Some(&icon.area))), x as i32, y as i32);
            let mark = gdk::ContentProvider::for_bytes(DRAGGED, &glib::Bytes::from_static(b"1"));
            let files: Vec<gio::File> = this.icons.borrow().iter().filter(|i| i.selected.get()).filter_map(|i| i.item.file()).collect();
            if files.is_empty() {
                return Some(mark);
            }
            Some(gdk::ContentProvider::new_union(&[gdk::ContentProvider::for_value(&gdk::FileList::from_array(&files).to_value()), mark]))
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_end(move |_, _, _| {
            if let Some(this) = weak.upgrade() {
                this.dragging.set(None);
            }
        });
        icon.area.add_controller(drag);
    }

    fn connect_drop(self: &Rc<Self>, all: &gtk::Overlay) {
        let drop = gtk::DropTargetAsync::new(Some(gdk::ContentFormats::new(&[DRAGGED])), gdk::DragAction::MOVE);
        let weak = Rc::downgrade(self);
        drop.connect_accept(move |_, _| weak.upgrade().is_some_and(|this| this.dragging.get().is_some()));
        drop.connect_drag_motion(|_, _, _, _| gdk::DragAction::MOVE);
        let weak = Rc::downgrade(self);
        drop.connect_drop(move |_, drop, x, y| {
            let Some((this, from)) = weak.upgrade().and_then(|this| Some((this.clone(), this.dragging.take()?))) else { return false };
            drop.finish(gdk::DragAction::MOVE);
            this.dropped(from, (x, y));
            true
        });
        all.add_controller(drop);
    }

    fn dropped(&self, from: (f64, f64), to: (f64, f64)) {
        let files = || self.icons.borrow().iter().filter(|i| i.selected.get()).filter_map(|i| i.item.file()).collect::<Vec<_>>();
        match self.icon_at(to.0, to.1).filter(|icon| !icon.selected.get()).map(|icon| icon.item.clone()) {
            Some(Item::Trash) => return trash(&files()),
            Some(Item::File { file, folder: true, .. }) => return move_into(&files(), &file),
            _ => {}
        }
        let step = step(self.room.get());
        let by = (((to.0 - from.0) / step.0).round() as i32, ((to.1 - from.1) / step.1).round() as i32);
        if by == (0, 0) {
            return;
        }
        let mut new = self.places();
        let icons = self.icons.borrow().clone();
        shift(&mut new, &icons.iter().map(|icon| icon.selected.get()).collect::<Vec<_>>(), by, grid(self.room.get()));
        // All of them, so that none slips into the place that is free now.
        save_places(&icons.iter().map(|icon| icon.item.key()).zip(new).collect());
        self.arrange();
    }

    fn connect_band(self: &Rc<Self>, all: &gtk::Overlay) {
        let drag = gtk::GestureDrag::builder().button(gdk::BUTTON_PRIMARY).build();
        let weak = Rc::downgrade(self);
        drag.connect_drag_begin(move |drag, x, y| {
            let Some(this) = weak.upgrade() else { return };
            // Icons take their own clicks.
            if this.icon_at(x, y).is_some() {
                drag.set_state(gtk::EventSequenceState::Denied);
                return;
            }
            let adds = drag.current_event_state().contains(gdk::ModifierType::CONTROL_MASK);
            let kept = this.icons.borrow().iter().map(|icon| adds && icon.selected.get()).collect();
            this.kept.replace(kept);
            this.select_in(None);
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_update(move |drag, dx, dy| {
            let (Some(this), Some((x, y))) = (weak.upgrade(), drag.start_point()) else { return };
            let area = span((x, y), (dx, dy), (this.window.width(), this.window.height()));
            this.layer.move_(&this.band, f64::from(area.x()), f64::from(area.y()));
            this.band.set_size_request(area.width() as i32, area.height() as i32);
            this.band.set_visible(true);
            this.select_in(Some(&area));
        });
        let weak = Rc::downgrade(self);
        drag.connect_end(move |_, _| {
            if let Some(this) = weak.upgrade() {
                this.band.set_visible(false);
            }
        });
        all.add_controller(drag);
    }

    /// Selects the icons a box touches, besides those that were selected before.
    fn select_in(&self, area: Option<&graphene::Rect>) {
        for (index, icon) in self.icons.borrow().iter().enumerate() {
            let touched = area.is_some_and(|area| {
                icon.area.compute_bounds(&self.layer).is_some_and(|bounds| bounds.intersection(area).is_some())
            });
            icon.select(touched || self.kept.borrow().get(index) == Some(&true));
        }
    }

    fn icon_at(&self, x: f64, y: f64) -> Option<Rc<Icon>> {
        let point = graphene::Point::new(x as f32, y as f32);
        self.icons.borrow().iter().find(|i| i.area.compute_bounds(&self.layer).is_some_and(|b| b.contains_point(&point))).cloned()
    }

    fn watch_folder(self: &Rc<Self>) {
        let monitor = match gio::File::for_path(folder()).monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE) {
            Ok(monitor) => monitor,
            Err(err) => return eprintln!("the desktop will not follow its folder: {err}"),
        };
        let (weak, waiting) = (Rc::downgrade(self), Rc::new(Cell::new(false)));
        monitor.connect_changed(move |_, _, _, event| {
            // A file being written reports every piece, and only its end can matter here.
            if event == gio::FileMonitorEvent::Changed || waiting.replace(true) {
                return;
            }
            let (weak, waiting) = (weak.clone(), waiting.clone());
            glib::timeout_add_local_once(std::time::Duration::from_millis(250), move || {
                waiting.set(false);
                if let Some(this) = weak.upgrade() {
                    this.fill();
                }
            });
        });
        self.watch.replace(Some(monitor));
    }

    /// Reads the folder and shows it, keeping what was selected.
    fn fill(self: &Rc<Self>) {
        let selected: Vec<gio::File> = self.icons.borrow().iter().filter(|i| i.selected.get()).filter_map(|i| i.item.file()).collect();
        while let Some(child) = self.place.first_child() {
            self.place.remove(&child);
        }
        let mut icons = vec![self.icon(Item::Trash, "Recycle Bin", &gio::ThemedIcon::new("user-trash").upcast(), None)];
        for (path, info) in read(&folder()) {
            let folder = info.file_type() == gio::FileType::Directory;
            let program = path.extension().is_some_and(|e| e == "desktop").then(|| trusted(&path)).flatten();
            let name = program.as_ref().map_or_else(|| info.display_name(), |p| p.display_name());
            let icon = program.as_ref().and_then(|p| p.icon()).or_else(|| info.icon());
            let icon = icon.unwrap_or_else(|| gio::ThemedIcon::new("text-x-generic").upcast());
            let small = info.attribute_byte_string("thumbnail::path").map(PathBuf::from).filter(|_| program.is_none());
            let item = Item::File { file: gio::File::for_path(&path), folder, program };
            icons.push(self.icon(item, &name, &icon, small));
        }
        for icon in &icons {
            self.place.put(&icon.area, 0.0, 0.0);
            icon.select(icon.item.file().is_some_and(|file| selected.iter().any(|old| old.equal(&file))));
        }
        self.icons.replace(icons);
        self.arrange();
    }

    fn icon(self: &Rc<Self>, item: Item, name: &str, icon: &gio::Icon, small: Option<PathBuf>) -> Rc<Icon> {
        let area = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).css_classes(["desk-icon"]).build();
        area.set_size_request(CELL.0 - 6, -1);
        let image = small.map_or_else(|| gtk::Image::from_gicon(icon), gtk::Image::from_file);
        image.set_pixel_size(48);
        area.append(&image);
        let label = gtk::Label::builder().label(name).justify(gtk::Justification::Center).wrap(true).lines(2).build();
        label.set_wrap_mode(pango::WrapMode::WordChar);
        label.set_ellipsize(pango::EllipsizeMode::End);
        label.set_width_chars(11);
        label.set_max_width_chars(11);
        area.append(&label);
        area.set_tooltip_text(Some(name));
        let icon = Rc::new(Icon { item, area, selected: Cell::new(false) });

        let click = gtk::GestureClick::builder().button(gdk::BUTTON_PRIMARY).build();
        let (weak, own) = (Rc::downgrade(self), Rc::downgrade(&icon));
        click.connect_pressed(move |click, times, _, _| {
            let (Some(this), Some(icon)) = (weak.upgrade(), own.upgrade()) else { return };
            if click.current_event_state().contains(gdk::ModifierType::CONTROL_MASK) {
                icon.select(!icon.selected.get());
                return;
            }
            // Of several, all may be about to be dragged.
            if !icon.selected.get() {
                this.select_only(&icon);
            }
            if times == 2 {
                icon.item.open();
            }
        });
        let (weak, own) = (Rc::downgrade(self), Rc::downgrade(&icon));
        click.connect_released(move |click, _, _, _| {
            let (Some(this), Some(icon)) = (weak.upgrade(), own.upgrade()) else { return };
            if !click.current_event_state().contains(gdk::ModifierType::CONTROL_MASK) {
                this.select_only(&icon);
            }
        });
        icon.area.add_controller(click);
        self.connect_drag(&icon);
        icon
    }

    fn select_only(&self, chosen: &Rc<Icon>) {
        self.icons.borrow().iter().for_each(|icon| icon.select(Rc::ptr_eq(icon, chosen)));
    }

    fn connect_menu(self: &Rc<Self>, all: &gtk::Overlay) {
        let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
        let (weak, parent) = (Rc::downgrade(self), all.downgrade());
        click.connect_pressed(move |_, _, x, y| {
            let (Some(this), Some(parent)) = (weak.upgrade(), parent.upgrade()) else { return };
            let entries = match this.icon_at(x, y) {
                Some(icon) => {
                    if !icon.selected.get() {
                        this.select_only(&icon);
                    }
                    this.icon_entries()
                }
                None => {
                    this.kept.take();
                    this.select_in(None);
                    this.entries()
                }
            };
            menu_at(&parent, Some((x, y)), entries);
        });
        all.add_controller(click);
    }

    fn icon_entries(self: &Rc<Self>) -> Entries {
        let chosen: Vec<Item> = self.icons.borrow().iter().filter(|i| i.selected.get()).map(|i| i.item.clone()).collect();
        let files: Vec<gio::File> = chosen.iter().filter_map(Item::file).collect();
        let mut entries: Entries = vec![("Open".into(), Box::new(move || chosen.iter().for_each(Item::open)))];
        if !files.is_empty() {
            entries.push(("Show in File Explorer".into(), Box::new(|| start("snowy-explorer", &[&folder().to_string_lossy()]))));
            entries.push((String::new(), Box::new(|| {})));
            entries.push(("Move to Recycle Bin".into(), Box::new(move || trash(&files))));
        }
        entries
    }

    fn entries(self: &Rc<Self>) -> Entries {
        let (weak, again, sorted) = (self.shell.clone(), Rc::downgrade(self), Rc::downgrade(self));
        let shown = self.shell.upgrade().is_none_or(|s| s.config.borrow().desktop_icons.unwrap_or(true));
        let line = || -> (String, Box<dyn Fn()>) { (String::new(), Box::new(|| {})) };
        vec![
            (if shown { "Hide desktop icons" } else { "Show desktop icons" }.into(), Box::new(move || {
                // Written by the Settings program's rules: the change comes back through the file.
                if let Some(shell) = weak.upgrade() {
                    let mut new = shell.config.borrow().clone();
                    new.desktop_icons = Some(!shown);
                    new.save();
                }
            })),
            ("Sort by name".into(), Box::new(move || {
                save_places(&HashMap::new());
                if let Some(this) = sorted.upgrade() {
                    this.arrange();
                }
            })),
            ("Refresh".into(), Box::new(move || {
                if let Some(this) = again.upgrade().filter(|this| this.watch.borrow().is_some()) {
                    this.fill();
                }
            })),
            line(),
            ("New folder".into(), Box::new(|| {
                if let Err(err) = new_folder(&folder()) {
                    report(&format!("could not make a folder on the desktop: {err}"));
                }
            })),
            ("Open in Terminal".into(), Box::new(|| start("snowy-terminal", &["-d", &folder().to_string_lossy()]))),
            line(),
            ("Display settings".into(), Box::new(|| start("snowy-settings", &["display"]))),
            ("Personalize".into(), Box::new(|| start("snowy-settings", &["personalization"]))),
        ]
    }
}

fn trash(files: &[gio::File]) {
    for file in files {
        if let Err(err) = file.trash(gio::Cancellable::NONE) {
            report(&format!("could not move {} to the recycle bin: {err}", file.uri()));
        }
    }
}

/// Never replaces a file, and never copies: across disks that takes long, and the Explorer shows how far it is.
fn move_into(files: &[gio::File], folder: &gio::File) {
    for file in files {
        let Some(name) = file.basename() else { continue };
        let flags = gio::FileCopyFlags::NO_FALLBACK_FOR_MOVE | gio::FileCopyFlags::NOFOLLOW_SYMLINKS;
        if let Err(err) = file.move_(&folder.child(&name), flags, gio::Cancellable::NONE, None) {
            report(&format!("could not move {}: {err}", name.display()));
        }
    }
}

impl Item {
    /// The name its place is saved under. No file can have the one of the recycle bin.
    fn key(&self) -> String {
        match self {
            Self::Trash => "trash:/".into(),
            Self::File { file, .. } => file.basename().unwrap_or_default().to_string_lossy().into_owned(),
        }
    }

    fn file(&self) -> Option<gio::File> {
        match self {
            Self::Trash => None,
            Self::File { file, .. } => Some(file.clone()),
        }
    }

    fn open(&self) {
        match self {
            Self::Trash => start("snowy-explorer", &["trash:///"]),
            Self::File { program: Some(program), .. } => {
                if let Err(err) = program.launch(&[], gio::AppLaunchContext::NONE) {
                    report(&format!("could not start {}: {err}", program.name()));
                }
            }
            Self::File { file, folder: true, .. } => start("snowy-explorer", &[&file.uri()]),
            Self::File { file, .. } => {
                if let Err(err) = gio::AppInfo::launch_default_for_uri(&file.uri(), gio::AppLaunchContext::NONE) {
                    report(&format!("could not open {}: {err}", file.uri()));
                }
            }
        }
    }
}

/// Tells the user, who would otherwise wait for something that does not come.
fn report(text: &str) {
    eprintln!("{text}");
    snowy_ui::run(&["notify-send", "--app-name=Desktop", "Something went wrong", text]);
}

/// Runs one of our own programs, which are installed beside this one.
pub fn start(name: &str, args: &[&str]) {
    let beside = std::env::current_exe().ok().and_then(|own| Some(own.parent()?.join(name))).filter(|p| p.is_file());
    let program = beside.map_or_else(|| name.to_owned(), |p| p.to_string_lossy().into_owned());
    snowy_ui::run(&[&[program.as_str()], args].concat());
}

fn folder() -> PathBuf {
    glib::user_special_dir(glib::UserDirectory::Desktop).unwrap_or_else(|| glib::home_dir().join("Desktop"))
}

/// A starter that was downloaded must not run, or look like what it claims to be, before the user made it executable.
fn trusted(path: &Path) -> Option<gio::DesktopAppInfo> {
    let mode = std::fs::metadata(path).ok()?.permissions().mode();
    (mode & 0o100 != 0).then(|| gio::DesktopAppInfo::from_filename(path)).flatten()
}

/// Folders first, then by name.
fn read(folder: &Path) -> Vec<(PathBuf, gio::FileInfo)> {
    let list = match gio::File::for_path(folder).enumerate_children(WANTED, gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE) {
        Ok(list) => list,
        Err(err) => {
            eprintln!("could not read the desktop folder: {err}");
            return Vec::new();
        }
    };
    let mut found: Vec<_> = list.flatten().filter(|info| !info.is_hidden()).map(|info| (folder.join(info.name()), info)).collect();
    found.sort_by_cached_key(|(_, info)| {
        let key = glib::FilenameCollationKey::from(info.display_name().to_lowercase());
        (info.file_type() != gio::FileType::Directory, key)
    });
    found
}

fn new_folder(place: &Path) -> std::io::Result<()> {
    let names = std::iter::once("New folder".to_owned()).chain((2..).map(|n| format!("New folder ({n})")));
    for name in names {
        match std::fs::create_dir(place.join(name)) {
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
            other => return other,
        }
    }
    Ok(())
}

/// The box between two corners, kept inside the screen.
fn span(from: (f64, f64), moved: (f64, f64), size: (i32, i32)) -> graphene::Rect {
    let side = |from: f64, moved: f64, size: i32| {
        let to = (from + moved).clamp(0.0, f64::from(size.max(1) - 1));
        (from.min(to).round(), (from - to).abs().round().max(1.0))
    };
    let ((x, width), (y, height)) = (side(from.0, moved.0, size.0), side(from.1, moved.1, size.1));
    graphene::Rect::new(x as f32, y as f32, width as f32, height as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_can_be_drawn_in_every_direction() {
        let sides = |r: graphene::Rect| (r.x(), r.y(), r.width(), r.height());
        assert_eq!(sides(span((100.0, 100.0), (50.0, 20.0), (800, 600))), (100.0, 100.0, 50.0, 20.0));
        assert_eq!(sides(span((100.0, 100.0), (-60.0, -40.0), (800, 600))), (40.0, 60.0, 60.0, 40.0));
        assert_eq!(sides(span((100.0, 100.0), (-500.0, 9000.0), (800, 600))), (0.0, 100.0, 100.0, 499.0));
    }

    #[test]
    fn the_last_icons_touch_the_edges() {
        for (width, height) in [(1920, 1080), (1536, 864), (1280, 1024), (100, 100)] {
            let room = room(width, height);
            let (count, step) = (grid(room), step(room));
            assert!(step.0 >= f64::from(CELL.0) && step.1 >= f64::from(CELL.1));
            if count.0 > 1 {
                let right = f64::from(EDGE + CELL.0) + f64::from(count.0 - 1) * step.0;
                let bottom = f64::from(EDGE + CELL.1) + f64::from(count.1 - 1) * step.1;
                assert!((right - f64::from(width - EDGE)).abs() < 0.01 && (bottom - f64::from(height - TASKBAR - EDGE)).abs() < 0.01);
            }
        }
    }

    #[test]
    fn icons_stay_where_they_were_put() {
        let names = ["a", "b", "c", "d"].map(String::from);
        let own = HashMap::from([("c".to_owned(), (0, 0)), ("d".to_owned(), (7, 1))]);
        // "d" has no room on the smaller screen.
        assert_eq!(lay_out(&names, &own, (3, 2)), [(0, 1), (1, 0), (0, 0), (1, 1)]);
        assert_eq!(lay_out(&names, &own, (9, 2)), [(0, 1), (1, 0), (0, 0), (7, 1)]);

        let mut places = vec![(0, 0), (0, 1), (1, 0)];
        shift(&mut places, &[true, true, false], (1, 0), (3, 2));
        assert_eq!(places[2], (1, 0));
        assert_eq!(places[1], (1, 1));
        assert!(![(1, 0), (1, 1)].contains(&places[0]));
        shift(&mut places, &[false, true, false], (50, 50), (3, 2));
        assert_eq!(places[1], (2, 1));
    }

    #[test]
    fn folders_come_first_and_new_ones_get_a_free_name() {
        let place = std::env::temp_dir().join(format!("snowy-desktop-test-{}", std::process::id()));
        std::fs::create_dir_all(&place).unwrap();
        std::fs::write(place.join("a.txt"), "").unwrap();
        std::fs::write(place.join(".hidden"), "").unwrap();
        std::fs::write(place.join("x.desktop"), "[Desktop Entry]\nType=Application\nName=X\nExec=true\n").unwrap();
        new_folder(&place).unwrap();
        new_folder(&place).unwrap();
        let names: Vec<_> = read(&place).into_iter().map(|(p, _)| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        let program = trusted(&place.join("x.desktop"));
        std::fs::remove_dir_all(&place).unwrap();
        assert_eq!(names, ["New folder", "New folder (2)", "a.txt", "x.desktop"]);
        assert!(program.is_none());
    }
}
