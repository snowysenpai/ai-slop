//! The Start menu: search, pinned programs, recent files, and everything by category.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::{Rc, Weak};

use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};

use crate::apps::App;
use crate::config::toggle;
use crate::flyout::{menu, on_right_click, Flyout};
use snowy_ui::glyph::{Glyph, LEFT, PERSON, POWER, SEARCH};
use crate::link::{send, Request};
use snowy_ui::run;
use crate::Shell;

const COLUMNS: i32 = 8;
/// How many recent files are shown.
const RECENT: usize = 6;

/// The places of the first few files that exist, without asking about more than needed.
fn newest(paths: &[Option<PathBuf>], count: usize, exists: impl Fn(&PathBuf) -> bool) -> Vec<usize> {
    let there = |(index, path): (usize, &Option<PathBuf>)| path.as_ref().filter(|path| exists(path)).map(|_| index);
    paths.iter().enumerate().filter_map(there).take(count).collect()
}

pub struct Start {
    pub flyout: Rc<Flyout>,
    parts: Rc<Parts>,
}

struct Parts {
    shell: Weak<Shell>,
    entry: gtk::Entry,
    pages: gtk::Stack,
    pinned: gtk::Grid,
    recent: gtk::Box,
    all: gtk::Box,
    category: gtk::Box,
    results: gtk::ListBox,
    detail: gtk::Box,
    /// Recent files are being looked for.
    looking: Cell<bool>,
}

fn heading(text: &str) -> gtk::Label {
    gtk::Label::builder().label(text).xalign(0.0).hexpand(true).css_classes(["heading"]).build()
}

fn clear(container: &gtk::Box) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

fn scroller(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(child).build()
}

impl Start {
    pub fn new(app: &gtk::Application, shell: &Rc<Shell>) -> Self {
        let entry = gtk::Entry::builder().placeholder_text("Search for apps and documents").hexpand(true).build();
        let search = gtk::Box::builder().css_classes(["search"]).spacing(12).build();
        search.append(&Glyph::with_width(SEARCH, 16, 1.5).area);
        search.append(&entry);
        let header = gtk::Box::builder().css_classes(["start-header"]).build();
        header.append(&search);

        let vertical = |class: &str| {
            gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes([class]).build()
        };
        let pinned = gtk::Grid::builder().column_homogeneous(true).css_classes(["pinned"]).build();
        let (recent, all) = (vertical("recent"), vertical("all"));
        let home = vertical("home");
        home.append(&heading("Pinned"));
        home.append(&pinned);
        home.append(&recent);
        home.append(&heading("All"));
        home.append(&all);

        let category = vertical("home");
        let results = gtk::ListBox::builder().css_classes(["results"]).selection_mode(gtk::SelectionMode::Browse).build();
        let results_scroller = scroller(&results);
        results_scroller.set_width_request(376);
        let detail = vertical("detail");
        detail.set_hexpand(true);
        let found = gtk::Box::builder().css_classes(["found"]).spacing(18).build();
        found.append(&results_scroller);
        found.append(&detail);

        let pages = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).transition_duration(120).build();
        pages.add_named(&scroller(&home), Some("home"));
        pages.add_named(&scroller(&category), Some("category"));
        pages.add_named(&found, Some("search"));

        let panel = vertical("start-menu");
        panel.set_overflow(gtk::Overflow::Hidden);
        panel.set_halign(gtk::Align::Center);
        panel.set_valign(gtk::Align::End);
        panel.set_size_request(834, 700);
        panel.append(&header);
        panel.append(&pages);
        panel.append(&footer(shell));

        let flyout = Rc::new(Flyout::new(app, "start", &panel, Some(&entry)));
        let parts = Rc::new(Parts {
            shell: Rc::downgrade(shell),
            entry,
            pages,
            pinned,
            recent,
            all,
            category,
            results,
            detail,
            looking: Cell::new(false),
        });
        parts.connect();
        parts.fill();
        parts.look_for_recent();
        // So that the menu opens with the right files instead of changing under the pointer.
        let weak = Rc::downgrade(&parts);
        gtk::RecentManager::default().connect_changed(move |_| {
            if let Some(parts) = weak.upgrade() {
                parts.look_for_recent();
            }
        });
        let (weak, aligned) = (Rc::downgrade(shell), panel.clone());
        flyout.on_open(move || {
            let left = weak.upgrade().is_some_and(|s| s.config.borrow().taskbar_align.as_deref() == Some("left"));
            aligned.set_halign(if left { gtk::Align::Start } else { gtk::Align::Center });
        });
        flyout.on_open(glib::clone!(
            #[strong]
            parts,
            move || {
                // As tall as the screen allows, up to the size Windows uses.
                let screen = gdk::Display::default().and_then(|d| d.monitors().item(0)).and_downcast::<gdk::Monitor>();
                let height = screen.map_or(1080, |m| m.geometry().height());
                panel.set_height_request((height - 48 - 24).clamp(300, 866));
                parts.reset();
            }
        ));
        Self { flyout, parts }
    }

    pub fn refresh(&self) {
        self.parts.fill();
    }
}

impl Parts {
    fn connect(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.entry.connect_changed(move |entry| {
            if let Some(parts) = weak.upgrade() {
                parts.search(&entry.text());
            }
        });
        // Enter starts the selected result while the cursor stays in the search box.
        let results = self.results.clone();
        self.entry.connect_activate(move |_| {
            if let Some(row) = results.selected_row() {
                row.emit_activate();
            }
        });
        let results = self.results.clone();
        let keys = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        keys.connect_key_pressed(move |_, key, _, _| {
            let step = match key {
                gdk::Key::Down => 1,
                gdk::Key::Up => -1,
                _ => return glib::Propagation::Proceed,
            };
            let mut index = results.selected_row().map_or(0, |r| r.index() + step);
            while let Some(row) = results.row_at_index(index) {
                if row.is_selectable() {
                    results.select_row(Some(&row));
                    break;
                }
                index += step;
            }
            glib::Propagation::Stop
        });
        self.entry.add_controller(keys);
    }

    fn reset(self: &Rc<Self>) {
        self.entry.set_text("");
        self.pages.set_visible_child_name("home");
        self.look_for_recent();
    }

    fn fill(self: &Rc<Self>) {
        let Some(shell) = self.shell.upgrade() else { return };
        while let Some(child) = self.pinned.first_child() {
            self.pinned.remove(&child);
        }
        let apps = shell.apps.borrow();
        let ids = shell.config.borrow().start.clone();
        for (index, app) in ids.iter().filter_map(|id| apps.get(id)).enumerate() {
            let index = index as i32;
            self.pinned.attach(&self.tile(app), index % COLUMNS, index / COLUMNS, 1, 1);
        }
        clear(&self.all);
        self.all.append(&self.categories(&apps.categories()));
    }

    /// A program as an icon with its name below.
    fn tile(&self, app: &App) -> gtk::Button {
        let name = gtk::Label::builder()
            .label(&app.name)
            .justify(gtk::Justification::Center)
            .wrap(true)
            .wrap_mode(pango::WrapMode::WordChar)
            .lines(2)
            .ellipsize(pango::EllipsizeMode::End)
            .max_width_chars(11)
            .valign(gtk::Align::Start)
            .build();
        let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
        content.append(&app.icon(32));
        content.append(&name);
        let button = gtk::Button::builder().child(&content).css_classes(["tile"]).tooltip_text(&app.name).build();
        self.make_launcher(&button, app);
        button
    }

    /// Left click starts the program, right click offers to pin it.
    fn make_launcher(&self, button: &gtk::Button, app: &App) {
        let (weak, launched) = (self.shell.clone(), app.clone());
        button.connect_clicked(move |_| {
            if let Some(shell) = weak.upgrade() {
                shell.launch(&launched);
            }
        });
        let (weak, id) = (self.shell.clone(), app.id.clone());
        on_right_click(button, glib::clone!(
            #[weak]
            button,
            move || {
                let Some(shell) = weak.upgrade() else { return };
                let config = shell.config.borrow();
                let label = |pinned: bool, place: &str| {
                    if pinned { format!("Unpin from {place}") } else { format!("Pin to {place}") }
                };
                let entries = [(config.start.contains(&id), "Start", true), (config.taskbar.contains(&id), "taskbar", false)];
                let entries = entries.map(|(pinned, place, in_start)| {
                    let (weak, id) = (weak.clone(), id.clone());
                    let action = move || {
                        // The clicked tile may go away with this change, so its click has to end first.
                        let (weak, id) = (weak.clone(), id.clone());
                        glib::idle_add_local_once(move || {
                            if let Some(shell) = weak.upgrade() {
                                shell.change_config(|c| toggle(if in_start { &mut c.start } else { &mut c.taskbar }, &id));
                            }
                        });
                    };
                    (label(pinned, place), Box::new(action) as Box<dyn Fn()>)
                });
                menu(&button, entries.into());
            }
        ));
    }

    fn categories(self: &Rc<Self>, categories: &[(&'static str, Vec<App>)]) -> gtk::Grid {
        let grid = gtk::Grid::builder().column_spacing(29).row_spacing(20).build();
        for (index, (name, apps)) in categories.iter().enumerate() {
            let icons = gtk::Grid::builder().row_homogeneous(true).column_homogeneous(true).css_classes(["group"]).build();
            for (place, app) in apps.iter().take(4).enumerate() {
                let place = place as i32;
                if place == 3 && apps.len() > 4 {
                    // The last corner stands for all the others.
                    let more = gtk::Grid::builder().halign(gtk::Align::Center).valign(gtk::Align::Center).row_spacing(3).column_spacing(3).build();
                    for (small, app) in apps[3..].iter().take(4).enumerate() {
                        more.attach(&app.icon(16), small as i32 % 2, small as i32 / 2, 1, 1);
                    }
                    icons.attach(&more, 1, 1, 1, 1);
                } else {
                    let button = gtk::Button::builder().child(&app.icon(32)).css_classes(["tile"]).tooltip_text(&app.name).build();
                    self.make_launcher(&button, app);
                    icons.attach(&button, place % 2, place / 2, 1, 1);
                }
            }
            let open = gtk::GestureClick::new();
            let (weak, name, apps) = (Rc::downgrade(self), *name, apps.clone());
            open.connect_released(move |_, _, _, _| {
                if let Some(parts) = weak.upgrade() {
                    parts.show_category(name, &apps);
                }
            });
            icons.add_controller(open);
            let cell = gtk::Box::new(gtk::Orientation::Vertical, 12);
            cell.append(&icons);
            cell.append(&gtk::Label::new(Some(name)));
            grid.attach(&cell, index as i32 % 4, index as i32 / 4, 1, 1);
        }
        grid
    }

    fn show_category(&self, name: &str, apps: &[App]) {
        clear(&self.category);
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        content.append(&Glyph::new(LEFT, 16).area);
        content.append(&heading(name));
        let back = gtk::Button::builder().child(&content).css_classes(["back"]).build();
        let pages = self.pages.clone();
        back.connect_clicked(move |_| pages.set_visible_child_name("home"));
        self.category.append(&back);
        let grid = gtk::Grid::builder().column_homogeneous(true).css_classes(["pinned"]).build();
        for column in 0..COLUMNS {
            // Keeps every column in place when there are few programs.
            grid.attach(&gtk::Box::builder().width_request(96).build(), column, 0, 1, 1);
        }
        for (index, app) in apps.iter().enumerate() {
            let index = index as i32;
            grid.attach(&self.tile(app), index % COLUMNS, index / COLUMNS + 1, 1, 1);
        }
        self.category.append(&grid);
        self.pages.set_visible_child_name("category");
    }

    /// Looks for the newest files again. Whether they still exist is asked elsewhere, since a busy or sleeping disk may
    /// take seconds to answer; until then the menu shows what it knew before.
    fn look_for_recent(self: &Rc<Self>) {
        if self.shell.upgrade().is_some_and(|s| s.config.borrow().show_recent == Some(false)) {
            clear(&self.recent);
            return;
        }
        if self.looking.replace(true) {
            return;
        }
        let mut items: Vec<gtk::RecentInfo> = gtk::RecentManager::default().items().into_iter().filter(|i| i.is_local()).collect();
        items.sort_by_key(|i| std::cmp::Reverse(i.modified().to_unix()));
        let paths: Vec<_> = items.iter().map(|i| gio::File::for_uri(&i.uri()).path()).collect();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let there = gio::spawn_blocking(move || newest(&paths, RECENT, |path| path.exists())).await;
            let Some(parts) = weak.upgrade() else { return };
            parts.looking.set(false);
            if let Ok(there) = there {
                parts.show_recent(&there.into_iter().map(|index| &items[index]).collect::<Vec<_>>());
            }
        });
    }

    fn show_recent(&self, items: &[&gtk::RecentInfo]) {
        clear(&self.recent);
        if items.is_empty() {
            return;
        }
        self.recent.append(&heading("Recent"));
        let grid = gtk::Grid::builder().column_homogeneous(true).row_homogeneous(true).css_classes(["recent-grid"]).build();
        let now = glib::DateTime::now_utc().map(|t| t.to_unix()).unwrap_or_default();
        for (index, item) in items.iter().enumerate() {
            let icon = item.gicon().unwrap_or_else(|| gio::ThemedIcon::new("text-x-generic").upcast());
            let image = gtk::Image::builder().gicon(&icon).pixel_size(32).build();
            let button = self.row(&image, &item.display_name(), &age(now - item.modified().to_unix()));
            let (weak, uri) = (self.shell.clone(), item.uri());
            button.connect_clicked(move |_| open_uri(&weak, &uri));
            grid.attach(&button, index as i32 % 3, index as i32 / 3, 1, 1);
        }
        self.recent.append(&grid);
    }

    /// Two lines of text beside an icon.
    fn row(&self, icon: &impl IsA<gtk::Widget>, title: &str, below: &str) -> gtk::Button {
        gtk::Button::builder().child(&two_lines(icon, title, below)).css_classes(["row"]).tooltip_text(title).build()
    }

    fn search(self: &Rc<Self>, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            self.pages.set_visible_child_name("home");
            return;
        }
        let Some(shell) = self.shell.upgrade() else { return };
        self.results.remove_all();
        clear(&self.detail);
        let found = shell.apps.borrow().search(text);
        for (index, app) in found.iter().take(9).enumerate() {
            if index < 2 {
                self.title(if index == 0 { "Best match" } else { "Apps" });
            }
            let below = if index == 0 { "App" } else { "" };
            let row = result(&two_lines(&app.icon(if index == 0 { 32 } else { 24 }), &app.name, below));
            self.results.append(&row);
            let (weak, launched) = (self.shell.clone(), app.clone());
            row.connect_activate(move |_| {
                if let Some(shell) = weak.upgrade() {
                    shell.launch(&launched);
                }
            });
        }
        self.title("Search the web");
        let web = result(&two_lines(&Glyph::new(SEARCH, 20).area, text, "Opens in your browser"));
        let uri = format!("https://www.google.com/search?q={}", glib::Uri::escape_string(text, None, false));
        let weak = self.shell.clone();
        web.connect_activate(move |_| open_uri(&weak, &uri));
        self.results.append(&web);

        if let Some(app) = found.first() {
            self.show_detail(app);
        }
        self.detail.set_visible(!found.is_empty());
        // The first row is a title.
        self.results.select_row(self.results.row_at_index(1).as_ref());
        self.pages.set_visible_child_name("search");
    }

    fn title(&self, text: &str) {
        let row = gtk::ListBoxRow::builder().child(&heading(text)).selectable(false).activatable(false).build();
        row.add_css_class("title");
        self.results.append(&row);
    }

    fn show_detail(&self, app: &App) {
        let icon = app.icon(64);
        icon.set_margin_top(24);
        self.detail.append(&icon);
        let name = gtk::Label::builder().label(&app.name).css_classes(["detail-name"]).wrap(true).justify(gtk::Justification::Center);
        self.detail.append(&name.build());
        self.detail.append(&gtk::Label::builder().label("App").css_classes(["below"]).build());
        let open = gtk::Button::builder().label("Open").halign(gtk::Align::Center).css_classes(["open"]).build();
        self.make_launcher(&open, app);
        self.detail.append(&open);
    }
}

fn result(content: &gtk::Box) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::builder().child(content).build();
    row.add_css_class("result");
    row
}

fn two_lines(icon: &impl IsA<gtk::Widget>, title: &str, below: &str) -> gtk::Box {
    let line = |text: &str| gtk::Label::builder().label(text).xalign(0.0).ellipsize(pango::EllipsizeMode::End).build();
    let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).valign(gtk::Align::Center).hexpand(true).build();
    text.append(&line(title));
    if !below.is_empty() {
        let below = line(below);
        below.add_css_class("below");
        text.append(&below);
    }
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    content.append(icon);
    content.append(&text);
    content
}

fn open_uri(shell: &Weak<Shell>, uri: &str) {
    if let Some(shell) = shell.upgrade() {
        shell.close_flyouts();
    }
    if let Err(err) = gio::AppInfo::launch_default_for_uri(uri, gio::AppLaunchContext::NONE) {
        eprintln!("could not open {uri}: {err}");
    }
}

fn age(seconds: i64) -> String {
    match seconds {
        ..60 => "Just now".into(),
        60..3600 => format!("{}m ago", seconds / 60),
        3600..86400 => format!("{}h ago", seconds / 3600),
        86400..172800 => "Yesterday".into(),
        _ => format!("{} days ago", seconds / 86400),
    }
}

fn footer(shell: &Rc<Shell>) -> gtk::CenterBox {
    let real = glib::real_name().to_string_lossy().into_owned();
    let name = if real.is_empty() || real == "Unknown" { glib::user_name().to_string_lossy().into_owned() } else { real };
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let picture = gtk::Box::builder().css_classes(["avatar"]).build();
    let person = Glyph::with_width(PERSON, 20, 1.3).area;
    // Fills the circle without making it grow with the row.
    person.set_hexpand(true);
    picture.set_hexpand(false);
    picture.set_valign(gtk::Align::Center);
    picture.append(&person);
    content.append(&picture);
    content.append(&gtk::Label::new(Some(&name)));
    let user = gtk::Button::builder().child(&content).css_classes(["row"]).build();
    user.connect_clicked(|button| menu(button, vec![("Sign out".into(), Box::new(|| send(&Request::Quit)))]));

    let power = gtk::Button::builder().child(&Glyph::new(POWER, 18).area).css_classes(["power"]).tooltip_text("Power").build();
    let weak = Rc::downgrade(shell);
    let weak_too = weak.clone();
    power.connect_clicked(move |button| {
        let weak = weak.clone();
        let sleep = move || {
            if let Some(shell) = weak.upgrade() {
                shell.close_flyouts();
            }
            run(&["systemctl", "suspend"]);
        };
        let weak = weak_too.clone();
        let lock = move || {
            if let Some(shell) = weak.upgrade() {
                shell.close_flyouts();
            }
            send(&Request::Lock);
        };
        menu(button, vec![
            ("Sleep".into(), Box::new(sleep)),
            ("Lock".into(), Box::new(lock)),
            ("Shut down".into(), Box::new(|| run(&["systemctl", "poweroff"]))),
            ("Restart".into(), Box::new(|| run(&["systemctl", "reboot"]))),
            ("Sign out".into(), Box::new(|| send(&Request::Quit))),
        ]);
    });
    let footer = gtk::CenterBox::builder().css_classes(["start-footer"]).build();
    footer.set_start_widget(Some(&user));
    footer.set_end_widget(Some(&power));
    footer
}

#[cfg(test)]
mod tests {
    use super::age;

    #[test]
    fn ages_read_like_in_windows() {
        assert_eq!(age(5), "Just now");
        assert_eq!(age(3700), "1h ago");
        assert_eq!(age(90000), "Yesterday");
        assert_eq!(age(200000), "2 days ago");
    }
}

#[cfg(test)]
mod newest_tests {
    use super::*;

    #[test]
    fn asks_about_no_more_files_than_it_shows() {
        let paths: Vec<_> = (0..300).map(|i| (i != 1).then(|| PathBuf::from(i.to_string()))).collect();
        let asked = Cell::new(0);
        let found = newest(&paths, 3, |path| {
            asked.set(asked.get() + 1);
            path != &PathBuf::from("2")
        });
        assert_eq!((found, asked.get()), (vec![0, 3, 4], 4));
    }
}
