//! The list used by every page: pages describe their rows as [`Spec`]s, and the table changes only what differs.

use std::cell::{Cell as StdCell, RefCell};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, gio, glib, graphene};

use crate::settings::Settings;

/// Text to show, number to sort by, and a shade for heat-map columns.
#[derive(Clone, Default, PartialEq)]
pub struct Cell {
    pub text: String,
    pub num: f64,
    pub heat: usize,
}

impl Cell {
    pub fn text(text: impl Into<String>) -> Self {
        Self { text: text.into(), ..Self::default() }
    }

    pub fn num(text: String, num: f64) -> Self {
        Self { text, num, heat: 0 }
    }
}

/// A process as (PID, start time).
pub type Pid = (u32, u64);

#[derive(Clone, Default)]
pub struct Spec {
    pub key: String,
    pub icon: Option<gio::Icon>,
    pub cells: Vec<Cell>,
    pub children: Vec<Spec>,
    pub section: bool,
    /// Rows are ordered by rank first and only then by the sorted column.
    pub rank: u8,
    pub pids: Vec<Pid>,
    /// systemd user units behind this row.
    pub units: Vec<String>,
    pub efficient: bool,
    /// Lower-case text the search box looks at.
    pub search: String,
}

pub struct Column {
    pub id: &'static str,
    pub title: &'static str,
    pub width: i32,
    pub numeric: bool,
    pub heat: bool,
    pub hidden: bool,
    pub expand: bool,
}

impl Column {
    pub const fn text(id: &'static str, title: &'static str, width: i32) -> Self {
        Self { id, title, width, numeric: false, heat: false, hidden: false, expand: false }
    }

    pub const fn num(id: &'static str, title: &'static str, width: i32) -> Self {
        Self { numeric: true, ..Self::text(id, title, width) }
    }

    pub const fn heat(id: &'static str, title: &'static str, width: i32) -> Self {
        Self { heat: true, ..Self::num(id, title, width) }
    }

    pub const fn hidden(self) -> Self {
        Self { hidden: true, ..self }
    }

    pub const fn expand(self) -> Self {
        Self { expand: true, ..self }
    }
}

mod imp {
    use super::*;
    use gtk::glib::Properties;

    #[derive(Properties, Default)]
    #[properties(wrapper_type = super::Row)]
    pub struct Row {
        /// Goes up whenever something visible changed.
        #[property(get, set)]
        revision: StdCell<u32>,
        pub spec: RefCell<Spec>,
        pub children: RefCell<Option<gio::ListStore>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Row {
        const NAME: &'static str = "TaskManagerRow";
        type Type = super::Row;
    }

    #[glib::derived_properties]
    impl ObjectImpl for Row {}
}

glib::wrapper! {
    pub struct Row(ObjectSubclass<imp::Row>);
}

impl Row {
    fn new(mut spec: Spec) -> Self {
        let row: Self = glib::Object::new();
        let children = std::mem::take(&mut spec.children);
        if !children.is_empty() {
            let store = gio::ListStore::new::<Row>();
            sync(&store, children);
            row.imp().children.replace(Some(store));
        }
        row.imp().spec.replace(spec);
        row
    }

    fn apply(&self, mut spec: Spec) {
        let children = std::mem::take(&mut spec.children);
        if let Some(store) = self.imp().children.borrow().as_ref() {
            sync(store, children);
        }
        let changed = {
            let old = self.spec();
            old.cells != spec.cells || !same_icon(&old.icon, &spec.icon)
        };
        self.imp().spec.replace(spec);
        if changed {
            self.set_revision(self.revision().wrapping_add(1));
        }
    }

    pub fn spec(&self) -> std::cell::Ref<'_, Spec> {
        self.imp().spec.borrow()
    }

    fn has_children(&self) -> bool {
        self.imp().children.borrow().is_some()
    }
}

fn same_icon(a: &Option<gio::Icon>, b: &Option<gio::Icon>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.equal(Some(b)),
        (None, None) => true,
        _ => false,
    }
}

/// Makes `store` hold one row per spec. Rows are matched by key, so selection and expansion survive.
fn sync(store: &gio::ListStore, specs: Vec<Spec>) {
    let index: HashMap<String, usize> = specs.iter().enumerate().map(|(i, s)| (s.key.clone(), i)).collect();
    let mut specs: Vec<Option<Spec>> = specs.into_iter().map(Some).collect();
    let mut i = 0;
    while let Some(row) = store.item(i).and_downcast::<Row>() {
        let spec = index.get(&row.spec().key).and_then(|&at| specs[at].take());
        match spec {
            Some(spec) if row.has_children() != spec.children.is_empty() => row.apply(spec),
            // Whether a row can be expanded is fixed once the list has seen it, so replace it.
            Some(spec) => store.splice(i, 1, &[Row::new(spec)]),
            None => {
                store.remove(i);
                continue;
            }
        }
        i += 1;
    }
    let new: Vec<Row> = specs.into_iter().flatten().map(Row::new).collect();
    store.extend_from_slice(&new);
}

/// Keeps rows that match, parents of rows that match, and headers that still have rows below them.
pub fn filter(specs: Vec<Spec>, query: &str) -> Vec<Spec> {
    if query.is_empty() {
        return specs;
    }
    let kept: Vec<Spec> = specs
        .into_iter()
        .filter_map(|mut s| {
            if s.section || s.search.contains(query) {
                return Some(s);
            }
            s.children = filter(s.children, query);
            (!s.children.is_empty()).then_some(s)
        })
        .collect();
    let ranks: Vec<u8> = kept.iter().filter(|s| !s.section).map(|s| s.rank).collect();
    kept.into_iter().filter(|s| !s.section || ranks.contains(&(s.rank + 1))).collect()
}

fn compare(a: &Row, b: &Row, column: usize, numeric: bool) -> Ordering {
    let (a, b) = (a.spec(), b.spec());
    let empty = Cell::default();
    let (x, y) = (a.cells.get(column).unwrap_or(&empty), b.cells.get(column).unwrap_or(&empty));
    if numeric {
        x.num.total_cmp(&y.num)
    } else {
        x.text.to_lowercase().cmp(&y.text.to_lowercase())
    }
}

type Bindings = Rc<RefCell<HashMap<gtk::ListItem, (Row, glib::SignalHandlerId)>>>;

pub struct Table {
    pub root: gtk::ScrolledWindow,
    view: gtk::ColumnView,
    store: gio::ListStore,
    tree: gtk::TreeListModel,
    selection: gtk::SingleSelection,
    sorter: gtk::CustomSorter,
    columns: Vec<(&'static str, &'static str, gtk::ColumnViewColumn)>,
    popover: Rc<RefCell<Option<gtk::PopoverMenu>>>,
}

fn row_of(item: &gtk::ListItem) -> Option<(gtk::TreeListRow, Row)> {
    let tree = item.item().and_downcast::<gtk::TreeListRow>()?;
    let row = tree.item().and_downcast::<Row>()?;
    Some((tree, row))
}

/// The label and sort arrow inside a column header, which GTK keeps to itself.
fn header_parts(widget: &gtk::Widget, found: &mut Vec<gtk::Widget>) {
    let mut child = widget.first_child();
    while let Some(w) = child {
        if w.is::<gtk::Label>() || w.css_name() == "sort-indicator" {
            found.push(w.clone());
        } else {
            header_parts(&w, found);
        }
        child = w.next_sibling();
    }
}

impl Table {
    /// `name` keeps this table's sorting and column choice apart from the others' in the settings.
    pub fn new(name: &'static str, columns: &[Column], default_sort: (&str, bool), settings: &Settings) -> Self {
        let store = gio::ListStore::new::<Row>();
        let tree = gtk::TreeListModel::new(store.clone(), false, false, |item| {
            item.downcast_ref::<Row>()?.imp().children.borrow().clone().map(|c| c.upcast())
        });
        let view = gtk::ColumnView::builder().css_classes(["tm-table", name]).build();
        let popover: Rc<RefCell<Option<gtk::PopoverMenu>>> = Rc::default();
        let selection = gtk::SingleSelection::builder().autoselect(false).can_unselect(true).build();

        let hidden: Option<String> = settings.get(&format!("{name}.hidden"));
        let mut built = Vec::new();
        for (index, spec) in columns.iter().enumerate() {
            let column = gtk::ColumnViewColumn::new(
                Some(spec.title),
                Some(factory(index, spec, &view, &selection, &popover)),
            );
            let numeric = spec.numeric;
            column.set_sorter(Some(&gtk::CustomSorter::new(move |a, b| {
                match (a.downcast_ref::<Row>(), b.downcast_ref::<Row>()) {
                    (Some(a), Some(b)) => compare(a, b, index, numeric).into(),
                    _ => gtk::Ordering::Equal,
                }
            })));
            column.set_resizable(true);
            column.set_fixed_width(spec.width);
            column.set_expand(spec.expand);
            column.set_visible(match &hidden {
                Some(list) => !list.split(',').any(|h| h == spec.id),
                None => !spec.hidden,
            });
            view.append_column(&column);
            built.push((spec.id, spec.title, column));
        }

        // Header: arrow above the title, title on the side its values are on, and room for a second line.
        if let Some(header) = view.first_child() {
            let mut title = header.first_child();
            for spec in columns {
                let Some(widget) = title else { break };
                let mut parts = Vec::new();
                header_parts(&widget, &mut parts);
                for part in &parts {
                    if let Some(label) = part.downcast_ref::<gtk::Label>() {
                        label.set_use_markup(true);
                        label.set_hexpand(true);
                        label.set_xalign(if spec.numeric { 1.0 } else { 0.0 });
                        label.set_justify(if spec.numeric { gtk::Justification::Right } else { gtk::Justification::Left });
                    } else if let Some(row) = part.parent().and_downcast::<gtk::Box>() {
                        row.set_orientation(gtk::Orientation::Vertical);
                        row.set_valign(gtk::Align::End);
                        row.reorder_child_after(part, None::<&gtk::Widget>);
                        part.set_halign(gtk::Align::Center);
                    }
                }
                title = widget.next_sibling();
            }
        }

        // Right-clicking a header chooses the visible columns; the first one always stays.
        let actions = gio::SimpleActionGroup::new();
        let menu = gio::Menu::new();
        for (id, title, column) in built.iter().skip(1) {
            let action = gio::SimpleAction::new_stateful(id, None, &column.is_visible().to_variant());
            let all: Vec<_> = built.iter().map(|(id, _, c)| (*id, c.clone())).collect();
            let (column, settings) = (column.clone(), settings.clone());
            action.connect_activate(move |action, _| {
                column.set_visible(!column.is_visible());
                action.set_state(&column.is_visible().to_variant());
                let hidden: Vec<&str> = all.iter().filter(|(_, c)| !c.is_visible()).map(|(id, _)| *id).collect();
                settings.set(&format!("{name}.hidden"), hidden.join(","));
            });
            actions.add_action(&action);
            menu.append(Some(title), Some(&format!("columns.{id}")));
        }
        view.insert_action_group("columns", Some(&actions));
        built.iter().for_each(|(_, _, c)| c.set_header_menu(Some(&menu)));

        let column_sorter = view.sorter().expect("a column view always has a sorter");
        let sorter = gtk::CustomSorter::new({
            let column_sorter = column_sorter.clone();
            move |a, b| {
                let (Some(x), Some(y)) = (a.downcast_ref::<Row>(), b.downcast_ref::<Row>()) else {
                    return gtk::Ordering::Equal;
                };
                let rank = x.spec().rank.cmp(&y.spec().rank);
                match rank {
                    Ordering::Equal => match column_sorter.compare(a, b) {
                        // Without a tie-break, equal rows would trade places at every refresh.
                        gtk::Ordering::Equal => compare(x, y, 0, false).then_with(|| x.spec().key.cmp(&y.spec().key)).into(),
                        other => other,
                    },
                    other => other.into(),
                }
            }
        });

        let sort: String = settings.get(&format!("{name}.sort")).unwrap_or_default();
        let (id, descending) = sort.split_once(',').map_or(default_sort, |(id, d)| (id, d == "desc"));
        if let Some((_, _, column)) = built.iter().find(|(i, ..)| *i == id).or(built.first()) {
            let order = if descending { gtk::SortType::Descending } else { gtk::SortType::Ascending };
            view.sort_by_column(Some(column), order);
        }
        column_sorter.connect_changed({
            let (sorter, settings) = (sorter.clone(), settings.clone());
            let ids: Vec<_> = built.iter().map(|(id, _, c)| (*id, c.clone())).collect();
            move |column_sorter, change| {
                sorter.changed(change);
                let Some(s) = column_sorter.downcast_ref::<gtk::ColumnViewSorter>() else { return };
                if let Some((id, _)) = ids.iter().find(|(_, c)| Some(c) == s.primary_sort_column().as_ref()) {
                    let order = if s.primary_sort_order() == gtk::SortType::Descending { "desc" } else { "asc" };
                    settings.set(&format!("{name}.sort"), format!("{id},{order}"));
                }
            }
        });

        let sorted =
            gtk::SortListModel::new(Some(tree.clone()), Some(gtk::TreeListRowSorter::new(Some(sorter.clone()))));
        selection.set_model(Some(&sorted));
        view.set_model(Some(&selection));

        // Section headers are not something one can select.
        let rows = gtk::SignalListItemFactory::new();
        rows.connect_bind(|_, item| {
            let Some(item) = item.downcast_ref::<gtk::ColumnViewRow>() else { return };
            let section = item
                .item()
                .and_downcast::<gtk::TreeListRow>()
                .and_then(|t| t.item())
                .and_downcast::<Row>()
                .is_some_and(|r| r.spec().section);
            item.set_selectable(!section);
            item.set_activatable(!section);
        });
        view.set_row_factory(Some(&rows));

        let root = gtk::ScrolledWindow::builder().child(&view).vexpand(true).hexpand(true).build();
        Self { root, view, store, tree, selection, sorter, columns: built, popover }
    }

    pub fn set_menu(&self, menu: &gio::Menu) {
        let popover = gtk::PopoverMenu::from_model(Some(menu));
        popover.set_has_arrow(false);
        popover.set_halign(gtk::Align::Start);
        popover.set_parent(&self.view);
        self.popover.replace(Some(popover));
    }

    /// Popovers have to be detached by hand before their parent goes away.
    pub fn drop_menu(&self) {
        if let Some(popover) = self.popover.take() {
            popover.unparent();
        }
    }

    pub fn set_autoexpand(&self, autoexpand: bool) {
        if self.tree.is_autoexpand() != autoexpand {
            self.tree.set_autoexpand(autoexpand);
            self.store.remove_all();
        }
    }

    pub fn update(&self, specs: Vec<Spec>) {
        let at_top = self.root.vadjustment().value() < 1.0;
        sync(&self.store, specs);
        // Rows must not move away from under an open context menu.
        if !self.popover.borrow().as_ref().is_some_and(|p| p.is_visible()) {
            self.sorter.changed(gtk::SorterChange::Different);
        }
        // The view follows its first row wherever that is sorted to; at the top, show the new first row instead.
        if at_top && self.selection.n_items() > 0 {
            self.view.scroll_to(0, None, gtk::ListScrollFlags::NONE, None);
        }
    }

    /// Puts a large total above a column's title.
    pub fn set_total(&self, id: &str, total: &str) {
        if let Some((_, title, column)) = self.columns.iter().find(|(i, ..)| *i == id) {
            let text = format!("<span size=\"11.5pt\" line_height=\"1.1\">{total}</span>\n{title}");
            if column.title().as_deref() != Some(text.as_str()) {
                column.set_title(Some(&text));
            }
        }
    }

    pub fn selected(&self) -> Option<Row> {
        self.selection.selected_item().and_downcast::<gtk::TreeListRow>()?.item().and_downcast()
    }

    pub fn connect_selected(&self, f: impl Fn() + 'static) {
        self.selection.connect_selected_item_notify(move |_| f());
    }

    pub fn select_pid(&self, pid: u32) {
        let position = (0..self.selection.n_items()).find(|&i| {
            self.selection
                .item(i)
                .and_downcast::<gtk::TreeListRow>()
                .and_then(|t| t.item())
                .and_downcast::<Row>()
                .is_some_and(|r| r.spec().pids.first().is_some_and(|p| p.0 == pid))
        });
        if let Some(position) = position {
            self.view.scroll_to(position, None, gtk::ListScrollFlags::SELECT | gtk::ListScrollFlags::FOCUS, None);
        }
    }
}

fn factory(
    index: usize,
    column: &Column,
    view: &gtk::ColumnView,
    selection: &gtk::SingleSelection,
    popover: &Rc<RefCell<Option<gtk::PopoverMenu>>>,
) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    let (numeric, heat) = (column.numeric, column.heat);

    let (view, selection, popover) = (view.downgrade(), selection.downgrade(), Rc::downgrade(popover));
    factory.connect_setup(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
        let label = gtk::Label::builder()
            .xalign(if numeric { 1.0 } else { 0.0 })
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["tm-cell"])
            .build();
        let child: gtk::Widget = if index == 0 {
            let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            content.append(&gtk::Image::builder().pixel_size(16).build());
            content.append(&label);
            let expander = gtk::TreeExpander::builder().child(&content).css_classes(["tm-name"]).build();
            expander.upcast()
        } else {
            label.upcast()
        };
        let gesture = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
        let (view, selection, popover) = (view.clone(), selection.clone(), popover.clone());
        let item_ref = item.downgrade();
        gesture.connect_pressed(move |gesture, _, x, y| {
            let (Some(item), Some(view), Some(selection), Some(popover), Some(widget)) =
                (item_ref.upgrade(), view.upgrade(), selection.upgrade(), popover.upgrade(), gesture.widget())
            else {
                return;
            };
            if row_of(&item).is_none_or(|(_, row)| row.spec().section) {
                return;
            }
            selection.set_selected(item.position());
            let point = widget.compute_point(&view, &graphene::Point::new(x as f32, y as f32));
            if let (Some(p), Some(popover)) = (point, popover.borrow().as_ref()) {
                popover.set_pointing_to(Some(&gdk::Rectangle::new(p.x() as i32, p.y() as i32, 1, 1)));
                popover.popup();
            };
        });
        child.add_controller(gesture);
        item.set_child(Some(&child));
    });

    let show = move |item: &gtk::ListItem, row: &Row| {
        let spec = row.spec();
        let empty = Cell::default();
        let cell = spec.cells.get(index).unwrap_or(&empty);
        let label = if index == 0 {
            let Some(content) = item.child().and_downcast::<gtk::TreeExpander>().and_then(|e| e.child()) else { return };
            if let Some(image) = content.first_child().and_downcast::<gtk::Image>() {
                image.set_visible(spec.icon.is_some());
                if let Some(icon) = &spec.icon {
                    image.set_from_gicon(icon);
                }
            }
            content.last_child()
        } else {
            item.child()
        };
        let Some(label) = label.and_downcast::<gtk::Label>() else { return };
        label.set_text(&cell.text);
        if spec.section {
            label.set_css_classes(&["tm-cell", "tm-section"]);
        } else if heat {
            label.set_css_classes(&["tm-cell", ["heat0", "heat1", "heat2", "heat3", "heat4"][cell.heat.min(4)]]);
        } else {
            label.set_css_classes(&["tm-cell"]);
        }
    };
    let bindings: Bindings = Rc::default();
    factory.connect_bind({
        let bindings = bindings.clone();
        move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            let Some((tree, row)) = row_of(item) else { return };
            if let Some(expander) = item.child().and_downcast::<gtk::TreeExpander>() {
                expander.set_list_row(Some(&tree));
                expander.set_hide_expander(row.spec().section);
                expander.set_indent_for_icon(!row.spec().section);
            }
            show(item, &row);
            let weak = item.downgrade();
            let handler = row.connect_revision_notify(move |row| {
                if let Some(item) = weak.upgrade() {
                    show(&item, row);
                }
            });
            bindings.borrow_mut().insert(item.clone(), (row, handler));
        }
    });
    factory.connect_unbind(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
        if let Some((row, handler)) = bindings.borrow_mut().remove(item) {
            row.disconnect(handler);
        }
        if let Some(expander) = item.child().and_downcast::<gtk::TreeExpander>() {
            expander.set_list_row(None);
        }
    });
    factory
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(key: &str, children: Vec<Spec>) -> Spec {
        Spec { key: key.into(), search: key.into(), cells: vec![Cell::text(key)], children, rank: 1, ..Spec::default() }
    }

    fn keys(store: &gio::ListStore) -> Vec<String> {
        (0..store.n_items()).map(|i| store.item(i).and_downcast::<Row>().unwrap().spec().key.clone()).collect()
    }

    #[test]
    fn sync_keeps_rows_that_stay() {
        let store = gio::ListStore::new::<Row>();
        sync(&store, vec![spec("a", vec![]), spec("b", vec![spec("b1", vec![])]), spec("c", vec![])]);
        let (b, c) = (store.item(1).unwrap(), store.item(2).unwrap());
        sync(&store, vec![spec("d", vec![]), spec("c", vec![spec("c1", vec![])]), spec("b", vec![spec("b2", vec![])])]);
        assert_eq!(keys(&store), ["b", "c", "d"]);
        assert_eq!(store.item(0).unwrap(), b);
        // c became expandable, which needs a new row.
        assert_ne!(store.item(1).unwrap(), c);
        let kids = b.downcast::<Row>().unwrap().imp().children.borrow().clone().unwrap();
        assert_eq!(keys(&kids), ["b2"]);
    }

    #[test]
    fn filter_keeps_parents_and_used_headers() {
        let header = |rank| Spec { section: true, rank, key: format!("h{rank}"), ..Spec::default() };
        let specs = vec![header(0), spec("app", vec![spec("worker", vec![]), spec("other", vec![])]), header(2)];
        let out = filter(specs, "work");
        assert_eq!(out.iter().map(|s| s.key.as_str()).collect::<Vec<_>>(), ["h0", "app"]);
        assert_eq!(out[1].children.len(), 1);
    }
}
