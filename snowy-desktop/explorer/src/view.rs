//! The contents of one folder, as a table or as icons, kept up to date while it is shown.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, gio, glib, pango};
use serde::{Deserialize, Serialize};

use crate::band::{self, Band};
use crate::files::{self, compare, meta, Meta, Row, Sort};
use crate::thumbs::{self, Ticket};
use crate::window::Window;
use crate::{clip, places, settings};

#[derive(Clone, Copy, PartialEq, Debug, Deserialize, Serialize)]
pub enum Mode {
    ExtraLarge,
    Large,
    Medium,
    List,
    Details,
}

impl Mode {
    pub const ALL: [(Self, &'static str); 5] = [
        (Self::ExtraLarge, "Extra large icons"),
        (Self::Large, "Large icons"),
        (Self::Medium, "Medium icons"),
        (Self::List, "List"),
        (Self::Details, "Details"),
    ];

    /// The next larger or smaller way to show files. `ALL` begins with the largest.
    fn step(self, larger: bool) -> Option<Self> {
        let now = Self::ALL.iter().position(|(mode, _)| *mode == self)?;
        let next = if larger { now.checked_sub(1)? } else { now + 1 };
        Self::ALL.get(next).map(|(mode, _)| *mode)
    }

    fn icon_size(self) -> i32 {
        match self {
            Self::ExtraLarge => 192,
            Self::Large => 96,
            Self::Medium => 48,
            Self::List | Self::Details => 16,
        }
    }
}

mod cell {
    use super::*;

    /// A widget that knows which file it shows.
    #[derive(Default)]
    pub struct Cell {
        pub item: glib::WeakRef<gtk::ListItem>,
        pub ticket: RefCell<Option<Ticket>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Cell {
        const NAME: &'static str = "SnowyFileCell";
        type Type = super::FileCell;
        type ParentType = gtk::Box;
    }

    impl ObjectImpl for Cell {}
    impl WidgetImpl for Cell {}
    impl BoxImpl for Cell {}
}

glib::wrapper! {
    pub struct FileCell(ObjectSubclass<cell::Cell>)
        @extends gtk::Box, gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Orientable;
}

impl FileCell {
    fn new(item: &gtk::ListItem, orientation: gtk::Orientation, spacing: i32) -> Self {
        let cell: Self = glib::Object::builder().property("orientation", orientation).property("spacing", spacing).build();
        cell.imp().item.set(Some(item));
        cell
    }

    pub fn position(&self) -> Option<u32> {
        self.imp().item.upgrade().map(|i| i.position()).filter(|p| *p != gtk::INVALID_LIST_POSITION)
    }

    pub fn meta(&self) -> Option<Rc<Meta>> {
        meta(&self.imp().item.upgrade()?.item()?)
    }
}

/// Calls back for every file cell below a widget.
fn each_cell(widget: &gtk::Widget, action: &mut impl FnMut(&FileCell)) {
    if let Some(cell) = widget.downcast_ref() {
        return action(cell);
    }
    let mut child = widget.first_child();
    while let Some(widget) = child {
        each_cell(&widget, action);
        child = widget.next_sibling();
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Scan {
    Idle,
    Running,
    /// Something changed while it was running.
    Again,
}

pub struct View {
    pub root: gtk::Overlay,
    window: Weak<Window>,
    stack: gtk::Stack,
    columns: gtk::ColumnView,
    grid: gtk::GridView,
    place_column: gtk::ColumnViewColumn,
    message: gtk::Label,
    /// The box drawn with the mouse, in a layer over the files.
    frame: gtk::Box,
    layer: gtk::Fixed,
    band: RefCell<Option<Band>>,
    store: gio::ListStore,
    filter: gtk::CustomFilter,
    pub selection: gtk::MultiSelection,
    order: Rc<Cell<(Sort, bool)>>,
    mode: Cell<Mode>,
    folder: RefCell<Option<gio::File>>,
    monitor: RefCell<Option<gio::FileMonitor>>,
    /// Stops the reading or searching that belongs to what was shown before.
    cancel: RefCell<gio::Cancellable>,
    scan: Cell<Scan>,
    /// Addresses of files to select as soon as they appear.
    awaited: RefCell<HashSet<String>>,
    rename_next: Cell<bool>,
    pub searching: Cell<bool>,
    search_text: RefCell<Option<String>>,
    typed: RefCell<(String, Option<Instant>)>,
}

impl View {
    pub fn new(window: &Weak<Window>) -> Rc<Self> {
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let owner = window.clone();
        let filter = gtk::CustomFilter::new(move |object| {
            let Some(meta) = meta(object).filter(|m| !m.hidden || settings::get().hidden_files) else { return false };
            owner.upgrade().is_none_or(|w| w.picker.as_ref().is_none_or(|p| p.shows(&meta)))
        });
        let order = Rc::new(Cell::new((Sort::Name, false)));
        let sorter = gtk::CustomSorter::new(glib::clone!(#[strong] order, move |a, b| {
            let (sort, descending) = order.get();
            let rows = (a.downcast_ref::<glib::BoxedAnyObject>(), b.downcast_ref::<glib::BoxedAnyObject>());
            let (Some(a), Some(b)) = rows else { return gtk::Ordering::Equal };
            compare(&a.borrow::<Row>(), &b.borrow::<Row>(), sort, descending).into()
        }));
        let shown = gtk::FilterListModel::new(Some(store.clone()), Some(filter.clone()));
        let sorted = gtk::SortListModel::new(Some(shown), Some(sorter.clone()));
        let selection = gtk::MultiSelection::new(Some(sorted));

        let columns = gtk::ColumnView::builder().css_classes(["files"]).build();
        let grid = gtk::GridView::builder().css_classes(["files"]).max_columns(100).build();
        let scroller = |child: &gtk::Widget| gtk::ScrolledWindow::builder().child(child).vexpand(true).hexpand(true).build();
        let stack = gtk::Stack::new();
        stack.add_named(&scroller(columns.upcast_ref()), Some("table"));
        stack.add_named(&scroller(grid.upcast_ref()), Some("icons"));
        let message = gtk::Label::builder().css_classes(["message"]).valign(gtk::Align::Start).wrap(true).can_target(false).visible(false).build();
        let root = gtk::Overlay::builder().child(&stack).focusable(false).build();
        root.add_overlay(&message);
        let frame = gtk::Box::builder().css_name("rubberband").visible(false).build();
        let layer = gtk::Fixed::builder().can_target(false).overflow(gtk::Overflow::Hidden).build();
        layer.put(&frame, 0.0, 0.0);
        root.add_overlay(&layer);

        let place_column = gtk::ColumnViewColumn::builder().title("Folder").visible(false).build();
        let view = Rc::new(Self {
            root,
            window: window.clone(),
            stack,
            columns,
            grid,
            place_column,
            message,
            frame,
            layer,
            band: RefCell::default(),
            store,
            filter,
            selection,
            order,
            mode: Cell::new(settings::get().mode),
            folder: RefCell::default(),
            monitor: RefCell::default(),
            cancel: RefCell::new(gio::Cancellable::new()),
            scan: Cell::new(Scan::Idle),
            awaited: RefCell::default(),
            rename_next: Cell::new(false),
            searching: Cell::new(false),
            search_text: RefCell::default(),
            typed: RefCell::default(),
        });
        view.make_columns(&sorter);
        view.connect();
        view.set_mode(view.mode.get());
        view
    }

    fn make_columns(self: &Rc<Self>, sorter: &gtk::CustomSorter) {
        let parts = [
            (Sort::Name, "Name", 253),
            (Sort::Date, "Date modified", 144),
            (Sort::Type, "Type", 120),
            (Sort::Size, "Size", 80),
            (Sort::Folder, "Folder", 300),
        ];
        for (sort, title, width) in parts {
            let column = match sort {
                Sort::Folder => self.place_column.clone(),
                _ => gtk::ColumnViewColumn::builder().title(title).build(),
            };
            column.set_factory(Some(&if sort == Sort::Name { self.name_factory(Mode::Details) } else { text_factory(sort) }));
            // Only makes the header react; the real order is made below.
            column.set_sorter(Some(&gtk::CustomSorter::new(|_, _| gtk::Ordering::Equal)));
            column.set_fixed_width(width);
            column.set_resizable(true);
            column.set_id(Some(title));
            self.columns.append_column(&column);
        }
        let Some(header) = self.columns.sorter().and_downcast::<gtk::ColumnViewSorter>() else { return };
        let (order, sorter) = (self.order.clone(), sorter.clone());
        header.connect_changed(move |header, _| {
            let sort = header.primary_sort_column().and_then(|c| c.id()).and_then(|t| parts.iter().find(|p| p.1 == t));
            let new = sort.map_or((Sort::Name, false), |(sort, _, _)| (*sort, header.primary_sort_order() == gtk::SortType::Descending));
            if order.replace(new) != new {
                sorter.changed(gtk::SorterChange::Different);
            }
        });
        self.sort_by(Sort::Name, false);
    }

    pub fn order(&self) -> (Sort, bool) {
        self.order.get()
    }

    pub fn sort_by(&self, sort: Sort, descending: bool) {
        let index = [Sort::Name, Sort::Date, Sort::Type, Sort::Size, Sort::Folder].iter().position(|s| *s == sort).unwrap_or(0);
        let column = self.columns.columns().item(index as u32).and_downcast::<gtk::ColumnViewColumn>();
        self.columns.sort_by_column(column.as_ref(), if descending { gtk::SortType::Descending } else { gtk::SortType::Ascending });
    }

    /// Cells with an icon and a name.
    fn name_factory(self: &Rc<Self>, mode: Mode) -> gtk::SignalListItemFactory {
        let factory = gtk::SignalListItemFactory::new();
        let small = matches!(mode, Mode::Details | Mode::List);
        let weak = Rc::downgrade(self);
        factory.connect_setup(move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            let cell = FileCell::new(item, if small { gtk::Orientation::Horizontal } else { gtk::Orientation::Vertical }, 4);
            let name = gtk::Label::builder().ellipsize(pango::EllipsizeMode::End);
            let name = if small {
                name.xalign(0.0).hexpand(true)
            } else {
                name.justify(gtk::Justification::Center).wrap(true).wrap_mode(pango::WrapMode::WordChar).lines(2).valign(gtk::Align::Start)
            };
            let name = name.build();
            match mode {
                Mode::List => cell.set_width_request(220),
                Mode::Details => {}
                _ => cell.set_size_request((mode.icon_size() + 24).max(92), mode.icon_size() + 48),
            }
            cell.append(&gtk::Image::new());
            cell.append(&name);
            if let Some(view) = weak.upgrade() {
                view.make_draggable(&cell);
            }
            item.set_child(Some(&cell));
        });
        factory.connect_bind(move |_, item| {
            let Some(cell) = item.downcast_ref::<gtk::ListItem>().and_then(|i| i.child()).and_downcast::<FileCell>() else { return };
            let parts = (cell.meta(), cell.first_child().and_downcast::<gtk::Image>(), cell.last_child().and_downcast::<gtk::Label>());
            let (Some(meta), Some(image), Some(name)) = parts else { return };
            name.set_label(&meta.name);
            cell.set_tooltip_text(if small { None } else { Some(&meta.name) });
            cell.set_opacity(opacity(&meta));
            let ticket = thumbs::fill(&image, &meta, mode.icon_size());
            cell.imp().ticket.replace(ticket);
        });
        factory.connect_unbind(|_, item| {
            if let Some(cell) = item.downcast_ref::<gtk::ListItem>().and_then(|i| i.child()).and_downcast::<FileCell>() {
                cell.imp().ticket.take();
                cell.remove_css_class("drop");
            }
        });
        factory
    }

    fn make_draggable(self: &Rc<Self>, cell: &FileCell) {
        let drag = gtk::DragSource::builder().actions(gdk::DragAction::COPY | gdk::DragAction::MOVE).build();
        let weak = Rc::downgrade(self);
        drag.connect_prepare(glib::clone!(
            #[weak]
            cell,
            #[upgrade_or]
            None,
            move |drag, _, _| {
                let (view, position, meta) = (weak.upgrade()?, cell.position()?, cell.meta()?);
                if !view.selection.is_selected(position) {
                    view.selection.select_item(position, true);
                }
                let icon = gtk::IconTheme::for_display(&cell.display()).lookup_by_gicon(
                    &meta.gicon(), 48, cell.scale_factor(), gtk::TextDirection::None, gtk::IconLookupFlags::empty(),
                );
                drag.set_icon(Some(&icon), 24, 24);
                let files: Vec<_> = view.selected().iter().map(|m| m.file.0.clone()).collect();
                Some(clip::provider(&files, false))
            }
        ));
        cell.add_controller(drag);
    }

    fn connect(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        let tell = move || {
            if let Some(view) = weak.upgrade() {
                view.tell();
            }
        };
        self.selection.connect_selection_changed(glib::clone!(#[strong] tell, move |_, _, _| tell()));
        let weak = Rc::downgrade(self);
        self.selection.connect_items_changed(move |_, _, _, _| {
            // What the box began with has other positions now.
            if let Some(view) = weak.upgrade() {
                view.end_band();
            }
            tell();
        });

        let weak = Rc::downgrade(self);
        let open = move |position: u32| {
            let Some(view) = weak.upgrade() else { return };
            let Some(window) = view.window.upgrade() else { return };
            let mut files = view.selected();
            if !view.selection.is_selected(position) {
                files = view.selection.item(position).and_then(|o| meta(&o)).into_iter().collect();
            }
            window.open_files(files);
        };
        self.columns.connect_activate(glib::clone!(#[strong] open, move |_, position| open(position)));
        self.grid.connect_activate(move |_, position| open(position));

        let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
        let weak = Rc::downgrade(self);
        click.connect_pressed(move |gesture, _, x, y| {
            let Some(view) = weak.upgrade() else { return };
            if view.is_on(x, y, &["header", "scrollbar"]) {
                return;
            }
            gesture.set_state(gtk::EventSequenceState::Claimed);
            view.focus();
            match view.cell_at(x, y).and_then(|c| c.position()) {
                Some(position) if !view.selection.is_selected(position) => drop(view.selection.select_item(position, true)),
                Some(_) => {}
                None => drop(view.selection.unselect_all()),
            }
            if let Some(window) = view.window.upgrade() {
                window.file_menu(&view.root, (x, y));
            }
        });
        self.root.add_controller(click);

        let press = gtk::GestureClick::builder().button(gdk::BUTTON_PRIMARY).propagation_phase(gtk::PropagationPhase::Capture).build();
        let weak = Rc::downgrade(self);
        press.connect_pressed(move |gesture, _, x, y| {
            let Some(view) = weak.upgrade() else { return };
            let held = gesture.current_event_state().intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK);
            if !held && view.on_nothing(x, y) {
                view.selection.unselect_all();
            }
        });
        self.root.add_controller(press);
        self.connect_band();

        // The middle button opens folders in a new tab.
        let click = gtk::GestureClick::builder().button(gdk::BUTTON_MIDDLE).build();
        let weak = Rc::downgrade(self);
        click.connect_released(move |_, _, x, y| {
            let Some(view) = weak.upgrade() else { return };
            let folder = view.cell_at(x, y).and_then(|c| c.meta()).filter(|m| m.is_dir);
            if let (Some(window), Some(meta)) = (view.window.upgrade(), folder) {
                window.add_tab(places::Location::Folder(meta.destination()), false);
            }
        });
        self.root.add_controller(click);

        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, state| {
            let typed = key.to_unicode().filter(|c| !c.is_control());
            let held = state.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK);
            match (weak.upgrade(), typed) {
                (Some(view), Some(letter)) if !held && view.type_ahead(letter) => glib::Propagation::Stop,
                _ => glib::Propagation::Proceed,
            }
        });
        self.root.add_controller(keys);
        self.connect_zoom();
        self.accept_drops();
    }

    /// The wheel makes the icons larger or smaller while Ctrl is held.
    fn connect_zoom(self: &Rc<Self>) {
        // Before the list, which would scroll.
        let wheel = gtk::EventControllerScroll::builder().flags(gtk::EventControllerScrollFlags::VERTICAL).propagation_phase(gtk::PropagationPhase::Capture).build();
        let turned = Rc::new(Cell::new(0.0));
        let weak = Rc::downgrade(self);
        wheel.connect_scroll(move |wheel, _, dy| {
            if !wheel.current_event_state().contains(gdk::ModifierType::CONTROL_MASK) {
                turned.set(0.0);
                return glib::Propagation::Proceed;
            }
            // Touchpads send many small steps.
            let sum = turned.get() + if wheel.unit() == gdk::ScrollUnit::Surface { dy / 60.0 } else { dy };
            turned.set(if sum.abs() < 1.0 { sum } else { 0.0 });
            let window = weak.upgrade().and_then(|v| Some((v.window.upgrade()?, v)));
            if let (true, Some((window, view))) = (sum.abs() >= 1.0, window) {
                if let Some(mode) = view.mode.get().step(sum < 0.0) {
                    let first = view.first_seen();
                    window.set_mode(mode);
                    if let Some(first) = first {
                        view.scroll_to(first, gtk::ListScrollFlags::NONE);
                    }
                }
            }
            glib::Propagation::Stop
        });
        self.root.add_controller(wheel);
    }

    /// A file to keep in sight when the list changes its look: a selected one if it is seen, else the first that is.
    fn first_seen(&self) -> Option<u32> {
        let (list, height) = (self.stack.visible_child()?, f64::from(self.root.height()));
        let (mut first, mut chosen) = (None, None);
        each_cell(&list, &mut |cell| {
            let Some(position) = cell.position().filter(|_| cell.is_mapped()) else { return };
            let seen = cell.compute_bounds(&self.root).is_some_and(|b| f64::from(b.y() + b.height()) > self.top() && f64::from(b.y()) < height);
            if seen {
                first = Some(first.map_or(position, |f: u32| f.min(position)));
                if self.selection.is_selected(position) {
                    chosen = Some(chosen.map_or(position, |c: u32| c.min(position)));
                }
            }
        });
        chosen.or(first)
    }

    /// A drag that begins on a name or an icon moves files; elsewhere it draws a box that selects.
    fn connect_band(self: &Rc<Self>) {
        // Before the rows, which would take the drag for themselves.
        let drag = gtk::GestureDrag::builder().button(gdk::BUTTON_PRIMARY).propagation_phase(gtk::PropagationPhase::Capture).build();
        let weak = Rc::downgrade(self);
        drag.connect_drag_begin(move |drag, x, y| {
            let Some(view) = weak.upgrade() else { return };
            // The box for a new name lies over the list, but is a surface of its own.
            let own = drag.current_event().and_then(|e| e.surface()) == view.root.native().and_then(|n| n.surface());
            if !own || view.on_name(x, y) || view.is_on(x, y, &["header", "scrollbar"]) {
                drag.set_state(gtk::EventSequenceState::Denied);
            }
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_update(move |drag, dx, dy| {
            let (Some(view), Some((x, y))) = (weak.upgrade(), drag.start_point()) else { return };
            let to = (x + dx, y + dy);
            if view.band.borrow().is_none() {
                if !view.root.drag_check_threshold(x as i32, y as i32, to.0 as i32, to.1 as i32) {
                    return;
                }
                drag.set_state(gtk::EventSequenceState::Claimed);
                let held = drag.current_event_state().intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK);
                view.begin_band((x, y), held);
            }
            if let Some(band) = view.band.borrow_mut().as_mut() {
                band.to = to;
            }
            view.draw_band();
        });
        let weak = Rc::downgrade(self);
        drag.connect_end(move |_, _| {
            let Some(view) = weak.upgrade() else { return };
            // For the keys that work with what is selected.
            if view.end_band() && view.root.focus_child().is_none() {
                view.focus();
            }
        });
        self.root.add_controller(drag);
    }

    /// How far the files that are seen are scrolled.
    fn scrolling(&self) -> Option<(gtk::Adjustment, gtk::Adjustment)> {
        let scroller = self.stack.visible_child().and_downcast::<gtk::ScrolledWindow>()?;
        Some((scroller.hadjustment(), scroller.vadjustment()))
    }

    /// Where the files begin, below the titles of the columns.
    fn top(&self) -> f64 {
        let titles = self.columns.first_child().filter(|_| self.mode.get() == Mode::Details);
        titles.map_or(0.0, |t| f64::from(t.height()))
    }

    fn begin_band(self: &Rc<Self>, at: (f64, f64), held: bool) {
        let Some((across, down)) = self.scrolling() else { return };
        let kept = if held { self.selection.selection().copy() } else { gtk::Bitset::new_empty() };
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local(Duration::from_millis(16), move || {
            if let Some(view) = weak.upgrade() {
                view.follow_band();
            }
            glib::ControlFlow::Continue
        });
        self.band.replace(Some(Band {
            from: (at.0 + across.value(), at.1 + down.value()),
            to: at,
            scrolled: down.value(),
            kept,
            timer: Some(timer),
        }));
    }

    /// Scrolls at the edges, and draws the box anew after that and after turning the wheel.
    fn follow_band(&self) {
        let Some((_, down)) = self.scrolling() else { return };
        let Some((to, scrolled)) = self.band.borrow().as_ref().map(|b| (b.to.1, b.scrolled)) else { return };
        let push = band::push(to, self.top(), f64::from(self.root.height()));
        if push != 0.0 {
            down.set_value(down.value() + push);
        }
        if down.value() != scrolled {
            self.draw_band();
        }
    }

    fn draw_band(&self) {
        let Some((across, down)) = self.scrolling() else { return };
        let (left, up) = (across.value(), down.value());
        let (area, chosen) = {
            let mut band = self.band.borrow_mut();
            let Some(band) = band.as_mut() else { return };
            band.scrolled = up;
            let area = band::between(band.from, (band.to.0 + left, band.to.1 + up));
            let mut seen = BTreeMap::new();
            each_cell(self.stack.upcast_ref(), &mut |cell| {
                let Some(position) = cell.position().filter(|p| cell.is_mapped() && !seen.contains_key(p)) else { return };
                let mut row = cell.parent();
                while let Some(widget) = row.take_if(|w| !matches!(w.css_name().as_str(), "row" | "child")) {
                    row = widget.parent();
                }
                if let Some(place) = row.and_then(|r| r.compute_bounds(&self.root)) {
                    seen.insert(position, place.offset_r(left as f32, up as f32));
                }
            });
            let chosen = band.kept.copy();
            for position in band::touched(&seen, self.selection.n_items(), &area) {
                chosen.add(position);
            }
            (area.offset_r(-left as f32, -up as f32), chosen)
        };
        let whole = gtk::graphene::Rect::new(0.0, self.top() as f32, self.root.width() as f32, self.root.height() as f32 - self.top() as f32);
        if let Some(part) = area.intersection(&whole) {
            self.layer.move_(&self.frame, f64::from(part.x()), f64::from(part.y()));
            self.frame.set_size_request(part.width() as i32, part.height() as i32);
        }
        self.frame.set_visible(true);
        if !chosen.equals(&self.selection.selection()) {
            let every = gtk::Bitset::new_range(0, self.selection.n_items());
            self.selection.set_selection(&chosen, &every);
        }
    }

    /// Returns whether there was a box.
    fn end_band(&self) -> bool {
        self.frame.set_visible(false);
        self.band.take().is_some()
    }

    fn accept_drops(self: &Rc<Self>) {
        let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY | gdk::DragAction::MOVE);
        let hover = Rc::new(glib::WeakRef::<FileCell>::new());
        let mark = glib::clone!(#[strong] hover, move |cell: Option<&FileCell>| {
            if hover.upgrade().as_ref() != cell {
                if let Some(old) = hover.upgrade() {
                    old.remove_css_class("drop");
                }
                if let Some(new) = cell {
                    new.add_css_class("drop");
                }
                hover.set(cell);
            }
        });
        let weak = Rc::downgrade(self);
        drop.connect_motion(glib::clone!(#[strong] mark, move |drop, x, y| {
            let Some(view) = weak.upgrade() else { return gdk::DragAction::empty() };
            let cell = view.cell_at(x, y).filter(|c| c.meta().is_some_and(|m| m.is_dir));
            mark(cell.as_ref());
            if view.drop_folder(x, y).is_none() {
                return gdk::DragAction::empty();
            }
            drop.current_drop().map_or(gdk::DragAction::COPY, |d| preferred(&d, d.drag().is_some()))
        }));
        drop.connect_leave(glib::clone!(#[strong] mark, move |_| mark(None)));
        let weak = Rc::downgrade(self);
        drop.connect_drop(move |drop, value, x, y| {
            mark(None);
            let (Some(view), Ok(files)) = (weak.upgrade(), value.get::<gdk::FileList>()) else { return false };
            let (Some(window), Some(folder)) = (view.window.upgrade(), view.drop_folder(x, y)) else { return false };
            window.drop_files(files.files(), folder, drop.current_drop());
            true
        });
        self.root.add_controller(drop);
    }

    /// Where files dropped at a point go: into the folder that is there, or into the one that is shown.
    fn drop_folder(&self, x: f64, y: f64) -> Option<gio::File> {
        let into = self.cell_at(x, y).and_then(|c| c.meta()).filter(|m| m.is_dir).map(|m| m.destination());
        // The results of a search are from many folders; letting go of one must not move it.
        into.or_else(|| self.folder().filter(|_| !self.is_search()))
    }

    /// True if there is a widget with one of these names at a point.
    fn is_on(&self, x: f64, y: f64, names: &[&str]) -> bool {
        let mut widget = self.root.pick(x, y, gtk::PickFlags::DEFAULT);
        while let Some(w) = widget.filter(|w| w != &self.root) {
            if names.contains(&w.css_name().as_str()) {
                return true;
            }
            widget = w.parent();
        }
        false
    }

    fn on_nothing(&self, x: f64, y: f64) -> bool {
        !self.is_on(x, y, &["row", "child", "header", "scrollbar"])
    }

    /// True for the icon and the letters of a name, but not for the empty space beside them.
    fn on_name(&self, x: f64, y: f64) -> bool {
        let Some(widget) = self.root.pick(x, y, gtk::PickFlags::DEFAULT) else { return false };
        let Some(cell) = widget.ancestor(FileCell::static_type()).filter(|c| c.first_child().is_some_and(|w| w.is::<gtk::Image>())) else { return false };
        let Some(label) = cell.last_child().and_downcast::<gtk::Label>() else { return false };
        let from = |widget: &gtk::Widget| self.root.compute_point(widget, &gtk::graphene::Point::new(x as f32, y as f32));
        let (width, height) = label.layout().pixel_size();
        if matches!(self.mode.get(), Mode::Details | Mode::List) {
            return from(label.upcast_ref()).is_some_and(|p| p.x() < width as f32);
        }
        // Both are in the middle of their tile, which is larger.
        let within = |widget: &gtk::Widget, width: i32| {
            from(widget).is_some_and(|p| (p.x() - widget.width() as f32 / 2.0).abs() <= width as f32 / 2.0 && p.y() >= 0.0)
        };
        let on_label = within(label.upcast_ref(), width) && from(label.upcast_ref()).is_some_and(|p| p.y() < height as f32);
        let on_icon = |icon: gtk::Widget| within(&icon, self.mode.get().icon_size()) && from(&icon).is_some_and(|p| p.y() < icon.height() as f32);
        on_label || cell.first_child().is_some_and(on_icon)
    }

    /// The first cell of the row or tile at a point.
    fn cell_at(&self, x: f64, y: f64) -> Option<FileCell> {
        let mut widget = self.root.pick(x, y, gtk::PickFlags::DEFAULT)?;
        loop {
            if let Some(cell) = widget.downcast_ref::<FileCell>() {
                return Some(cell.clone());
            }
            if matches!(widget.css_name().as_str(), "row" | "child") {
                let mut first = None;
                each_cell(&widget, &mut |cell| {
                    first.get_or_insert_with(|| cell.clone());
                });
                return first;
            }
            widget = widget.parent().filter(|p| p != &self.root)?;
        }
    }

    /// Selects the next file that starts with what is typed quickly.
    fn type_ahead(&self, letter: char) -> bool {
        let mut typed = self.typed.borrow_mut();
        if typed.1.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
            typed.0.clear();
        }
        // Space alone is for selecting.
        if typed.0.is_empty() && letter == ' ' {
            return false;
        }
        typed.0.extend(letter.to_lowercase());
        typed.1 = Some(Instant::now());
        let count = self.selection.n_items();
        let first = gtk::BitsetIter::init_first(&self.selection.selection()).map_or(0, |(_, p)| p);
        // The same letter again goes on to the next file.
        let single = typed.0.chars().all(|c| Some(c) == typed.0.chars().next());
        let (wanted, start) = if single { (typed.0.chars().take(1).collect(), first + 1) } else { (typed.0.clone(), first) };
        let found = (0..count).map(|i| (start + i) % count).find(|i| {
            self.selection.item(*i).and_then(|o| meta(&o)).is_some_and(|m| m.name.to_lowercase().starts_with(&wanted))
        });
        if let Some(position) = found {
            self.go_to(position);
        }
        true
    }

    pub fn mode(&self) -> Mode {
        self.mode.get()
    }

    pub fn set_mode(self: &Rc<Self>, mode: Mode) {
        self.mode.set(mode);
        // Only the list that is seen gets the files; the other would do the same work again.
        if mode == Mode::Details {
            self.grid.set_model(gtk::SelectionModel::NONE);
            self.columns.set_model(Some(&self.selection));
            self.stack.set_visible_child_name("table");
        } else {
            self.columns.set_model(gtk::SelectionModel::NONE);
            self.grid.set_factory(Some(&self.name_factory(mode)));
            self.grid.set_model(Some(&self.selection));
            self.stack.set_visible_child_name("icons");
        }
    }

    pub fn folder(&self) -> Option<gio::File> {
        self.folder.borrow().clone()
    }

    pub fn focus(&self) {
        if self.mode.get() == Mode::Details { self.columns.grab_focus() } else { self.grid.grab_focus() };
    }

    pub fn selected(&self) -> Vec<Rc<Meta>> {
        let selected = self.selection.selection();
        let (mut files, mut next) = (Vec::with_capacity(selected.size() as usize), gtk::BitsetIter::init_first(&selected));
        if let Some((iter, first)) = &mut next {
            files.extend(self.selection.item(*first).and_then(|o| meta(&o)));
            for position in iter {
                files.extend(self.selection.item(position).and_then(|o| meta(&o)));
            }
        }
        files
    }

    fn go_to(&self, position: u32) {
        self.scroll_to(position, gtk::ListScrollFlags::FOCUS | gtk::ListScrollFlags::SELECT);
    }

    fn scroll_to(&self, position: u32, flags: gtk::ListScrollFlags) {
        if self.mode.get() == Mode::Details {
            self.columns.scroll_to(position, None, flags, None);
        } else {
            self.grid.scroll_to(position, flags, None);
        }
    }

    /// The cell that shows a file, if it can be seen.
    pub fn cell_of(&self, file: &gio::File) -> Option<FileCell> {
        let mut found = None;
        each_cell(self.stack.upcast_ref(), &mut |cell| {
            if found.is_none() && cell.is_mapped() && cell.meta().is_some_and(|m| m.file.0.equal(file)) {
                found = Some(cell.clone());
            }
        });
        found
    }

    /// Selects files now or when they appear, and starts to rename the first if wanted.
    pub fn select_files(self: &Rc<Self>, files: &[gio::File], rename: bool) {
        *self.awaited.borrow_mut() = files.iter().map(|f| f.uri().into()).collect();
        self.rename_next.set(rename);
        self.select_awaited();
    }

    fn select_awaited(self: &Rc<Self>) {
        let mut awaited = self.awaited.borrow_mut();
        if awaited.is_empty() {
            return;
        }
        let found: Vec<u32> = (0..self.selection.n_items())
            .filter(|i| self.selection.item(*i).and_then(|o| meta(&o)).is_some_and(|m| awaited.contains(&m.uri())))
            .collect();
        let Some(first) = found.first().copied() else { return };
        // Files that were filtered out would otherwise be waited for for ever.
        awaited.clear();
        drop(awaited);
        self.go_to(first);
        for position in &found[1..] {
            self.selection.select_item(*position, false);
        }
        if self.rename_next.take() {
            let weak = Rc::downgrade(self);
            // The new row has no place on the screen yet.
            glib::timeout_add_local_once(Duration::from_millis(120), move || {
                if let Some(window) = weak.upgrade().and_then(|v| v.window.upgrade()) {
                    window.rename_selected();
                }
            });
        }
    }

    /// Draws cut files paler.
    pub fn show_cut(&self) {
        each_cell(self.stack.upcast_ref(), &mut |cell| {
            if let Some(meta) = cell.meta() {
                cell.set_opacity(opacity(&meta));
            }
        });
    }

    pub fn show_hidden_changed(self: &Rc<Self>) {
        self.filter.changed(gtk::FilterChange::Different);
        if self.search_text.borrow().is_some() {
            self.refresh();
        }
        self.show_message(None);
    }

    /// Forgets everything that is on its way.
    fn begin(&self) -> gio::Cancellable {
        let cancel = gio::Cancellable::new();
        self.cancel.replace(cancel.clone()).cancel();
        self.scan.set(Scan::Idle);
        self.searching.set(false);
        cancel
    }

    pub fn open(self: &Rc<Self>, folder: &gio::File) {
        self.begin();
        self.folder.replace(Some(folder.clone()));
        self.search_text.take();
        self.awaited.borrow_mut().clear();
        self.place_column.set_visible(false);
        if let Some(date) = self.columns.columns().item(1).and_downcast::<gtk::ColumnViewColumn>() {
            date.set_title(Some(if places::in_trash(folder) { "Date deleted" } else { "Date modified" }));
        }
        if self.order.get().0 == Sort::Folder {
            self.sort_by(Sort::Name, false);
        }
        self.store.remove_all();
        self.message.set_visible(false);
        let monitor = folder.monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE);
        // Without it, F5 still works.
        self.monitor.replace(monitor.ok().inspect(|monitor| {
            let weak = Rc::downgrade(self);
            monitor.connect_changed(move |_, _, _, _| {
                if let Some(view) = weak.upgrade().filter(|v| v.search_text.borrow().is_none()) {
                    view.scan();
                }
            });
        }));
        self.scan();
        let (weak, cancel) = (Rc::downgrade(self), self.cancel.borrow().clone());
        glib::timeout_add_local_once(Duration::from_millis(400), move || {
            if let Some(view) = weak.upgrade().filter(|v| !cancel.is_cancelled() && v.scan.get() == Scan::Running && v.store.n_items() == 0) {
                view.show_message(Some("Working on it…"));
            }
        });
    }

    /// Leaves the folder, so nothing goes on behind another page.
    pub fn close(&self) {
        self.begin();
        self.folder.take();
        self.monitor.take();
        self.search_text.take();
        self.store.remove_all();
    }

    pub fn refresh(self: &Rc<Self>) {
        match self.search_text.borrow().clone() {
            Some(text) => self.search(&text),
            None => self.scan(),
        }
    }

    /// Reads the folder again and changes only what is different, so the selection and the place in the list stay.
    fn scan(self: &Rc<Self>) {
        if self.scan.get() != Scan::Idle {
            return self.scan.set(Scan::Again);
        }
        let Some(folder) = self.folder() else { return };
        self.scan.set(Scan::Running);
        let (view, cancel) = (self.clone(), self.cancel.borrow().clone());
        glib::spawn_future_local(async move {
            let begun = Instant::now();
            let read = glib::clone!(#[strong] folder, #[strong] cancel, move || files::list(&folder, &cancel));
            let result = gio::spawn_blocking(read).await;
            if cancel.is_cancelled() {
                return;
            }
            match result {
                Ok(Ok(files)) => {
                    view.apply(files);
                    view.show_message(None);
                    view.select_awaited();
                }
                Ok(Err(err)) if err.matches(gio::IOErrorEnum::NotMounted) => return view.mount(folder).await,
                Ok(Err(err)) => {
                    view.store.remove_all();
                    view.show_message(Some(match err.kind::<gio::IOErrorEnum>() {
                        Some(gio::IOErrorEnum::NotFound) => "This folder is not available. It may have been moved or deleted.",
                        Some(gio::IOErrorEnum::PermissionDenied) => "You don't have permission to open this folder.",
                        _ => err.message(),
                    }));
                }
                Err(_) => view.show_message(Some("This folder could not be read because of an error in the program.")),
            }
            // A folder where much happens is not read all the time.
            // The first time can be slow only because the disk was asleep, so what changes then must not wait for long.
            let took = begun.elapsed();
            let rest = (took * 4).min(took.max(Duration::from_secs(1)));
            glib::timeout_future(rest.max(Duration::from_millis(150))).await;
            if !cancel.is_cancelled() && view.scan.replace(Scan::Idle) == Scan::Again {
                view.scan();
            }
        });
    }

    async fn mount(self: Rc<Self>, folder: gio::File) {
        let cancel = self.cancel.borrow().clone();
        self.show_message(Some("Connecting…"));
        let parent = self.window.upgrade().map(|w| w.window.clone());
        let asking = gtk::MountOperation::new(parent.as_ref());
        let result = folder.mount_enclosing_volume_future(gio::MountMountFlags::NONE, Some(&asking)).await;
        if cancel.is_cancelled() {
            return;
        }
        match result {
            Ok(()) => self.open(&folder),
            Err(err) => self.show_message(Some(err.message())),
        }
    }

    fn apply(&self, files: Vec<Meta>) {
        let mut new: HashMap<String, Meta> = files.into_iter().map(|m| (m.uri(), m)).collect();
        let selected: HashSet<String> = self.selected().iter().map(|m| m.uri()).collect();
        let (mut rows, mut changes, mut replaced) = (Vec::new(), Vec::new(), false);
        for index in 0..self.store.n_items() {
            let Some((object, old)) = self.store.item(index).and_then(|o| meta(&o).map(|m| (o, m))) else { continue };
            match new.remove(&old.uri()) {
                None => changes.push((index, None)),
                Some(now) if now == *old => rows.push(object),
                Some(now) => {
                    replaced |= selected.contains(&now.uri());
                    let row = Row::new(now).upcast::<glib::Object>();
                    changes.push((index, Some(row.clone())));
                    rows.push(row);
                }
            }
        }
        let added: Vec<glib::Object> = new.into_values().map(|m| Row::new(m).upcast()).collect();
        if changes.len() > 50 {
            // Sorting everything once is quicker than many small steps.
            rows.extend(added);
            self.store.splice(0, self.store.n_items(), &rows);
        } else {
            for (index, row) in changes.into_iter().rev() {
                self.store.splice(index, 1, row.as_slice());
            }
            if !added.is_empty() {
                self.store.extend_from_slice(&added);
            }
        }
        if replaced {
            for position in 0..self.selection.n_items() {
                if self.selection.item(position).and_then(|o| meta(&o)).is_some_and(|m| selected.contains(&m.uri())) {
                    self.selection.select_item(position, false);
                }
            }
        }
    }

    fn show_message(&self, text: Option<&str>) {
        let nothing = if self.search_text.borrow().is_some() { "No items match your search." } else { "This folder is empty." };
        self.message.set_label(text.unwrap_or(nothing));
        self.message.set_visible(text.is_some() || (self.selection.n_items() == 0 && !self.searching.get()));
        self.tell();
    }

    /// Lets the window show the new counts and which commands apply.
    fn tell(&self) {
        if let Some(window) = self.window.upgrade() {
            window.queue_update();
        }
    }

    /// Shows files below the folder whose names match, as they are found.
    pub fn search(self: &Rc<Self>, text: &str) {
        let Some(folder) = self.folder() else { return };
        let cancel = self.begin();
        if text.trim().is_empty() {
            return self.open(&folder);
        }
        self.search_text.replace(Some(text.to_owned()));
        self.searching.set(true);
        self.place_column.set_visible(true);
        self.store.remove_all();
        self.show_message(None);
        let (sender, mut found) = futures_channel::mpsc::unbounded();
        let (query, hidden, stop) = (text.to_owned(), settings::get().hidden_files, cancel.clone());
        std::thread::spawn(move || files::search(folder, &query, hidden, &sender, &stop));
        let view = self.clone();
        glib::spawn_future_local(async move {
            while let Some(batch) = found.next().await {
                if cancel.is_cancelled() {
                    return;
                }
                let rows: Vec<_> = batch.into_iter().map(Row::new).collect();
                view.store.extend_from_slice(&rows);
                view.show_message(None);
            }
            if !cancel.is_cancelled() {
                view.searching.set(false);
                view.show_message(None);
            }
        });
    }

    pub fn is_search(&self) -> bool {
        self.search_text.borrow().is_some()
    }
}

fn opacity(meta: &Meta) -> f64 {
    if meta.hidden || clip::is_cut(&meta.uri()) { 0.55 } else { 1.0 }
}

/// Copy or move, as the user holds Ctrl or Shift. Files from other programs are copied, which cannot lose anything.
pub fn preferred(drop: &gdk::Drop, own: bool) -> gdk::DragAction {
    let (actions, both) = (drop.actions(), gdk::DragAction::COPY | gdk::DragAction::MOVE);
    match actions.contains(both) {
        true if own => gdk::DragAction::MOVE,
        true => gdk::DragAction::COPY,
        false if actions.contains(gdk::DragAction::MOVE) => gdk::DragAction::MOVE,
        false => gdk::DragAction::COPY,
    }
}

/// Cells with only text.
fn text_factory(sort: Sort) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
        let cell = FileCell::new(item, gtk::Orientation::Horizontal, 0);
        let label = gtk::Label::builder().ellipsize(pango::EllipsizeMode::End).hexpand(true).xalign(if sort == Sort::Size { 1.0 } else { 0.0 });
        cell.append(&label.build());
        item.set_child(Some(&cell));
    });
    factory.connect_bind(move |_, item| {
        let Some(cell) = item.downcast_ref::<gtk::ListItem>().and_then(|i| i.child()).and_downcast::<FileCell>() else { return };
        let (Some(meta), Some(label)) = (cell.meta(), cell.first_child().and_downcast::<gtk::Label>()) else { return };
        label.set_label(&match sort {
            Sort::Name => meta.name.clone(),
            Sort::Date => files::date(meta.modified),
            Sort::Type => meta.kind.clone(),
            Sort::Size if meta.is_dir => String::new(),
            Sort::Size => files::size(meta.size),
            Sort::Folder => meta.file.0.parent().map(|p| p.parse_name().to_string()).unwrap_or_default(),
        });
        cell.set_opacity(opacity(&meta));
    });
    factory
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wheel_goes_through_all_views() {
        assert_eq!(Mode::Details.step(true), Some(Mode::List));
        assert_eq!(Mode::Details.step(false), None);
        assert_eq!(Mode::ExtraLarge.step(true), None);
        assert_eq!(Mode::ExtraLarge.step(false), Some(Mode::Large));
    }
}
