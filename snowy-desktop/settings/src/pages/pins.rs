//! The programs pinned to the taskbar or to Start, and the window that picks a program.

use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gio, Align};

use crate::glyphs::PIN;
use crate::store;
use crate::ui::{Ui, View};
use crate::widgets::{self, button, column, icon_button, label, Row};
use snowy_ui::glyph::{CLOSE, DOWN, UP};
use snowy_ui::plain;

/// What the shell pins when shell.json has no list yet; the same as in shell/src/config.rs.
const TASKBAR: [&str; 4] = ["google-chrome.desktop", "firefox.desktop", "org.mozilla.firefox.desktop", "org.snowytr.SnowyExplorer.desktop"];
const START: [&str; 19] = [
    "google-chrome.desktop",
    "org.mozilla.firefox.desktop",
    "org.snowytr.SnowyExplorer.desktop",
    "org.snowytr.SnowySettings.desktop",
    "org.snowytr.SnowyTerminal.desktop",
    "discord.desktop",
    "steam.desktop",
    "org.kde.kate.desktop",
    "org.kde.kcalc.desktop",
    "org.kde.gwenview.desktop",
    "org.kde.okular.desktop",
    "org.kde.spectacle.desktop",
    "org.kde.discover.desktop",
    "org.gnome.TextEditor.desktop",
    "org.gnome.Calculator.desktop",
    "org.gnome.Loupe.desktop",
    "org.gnome.Papers.desktop",
    "org.gnome.Software.desktop",
    "org.snowytr.TaskManagerUbuntu.desktop",
];

pub fn icon(info: &gio::AppInfo, size: i32) -> gtk::Widget {
    let icon = info.icon().unwrap_or_else(|| gio::ThemedIcon::new("application-x-executable").upcast());
    let image = gtk::Image::from_gicon(&icon);
    image.set_pixel_size(size);
    image.upcast()
}

/// Programs that belong in a menu, by name.
pub fn programs() -> Vec<gio::AppInfo> {
    let mut all: Vec<_> = gio::AppInfo::all().into_iter().filter(|info| info.should_show() && info.id().is_some()).collect();
    all.sort_by_key(|info| info.name().to_lowercase());
    all
}

fn list(key: &str, installed: &[gio::AppInfo]) -> Vec<String> {
    let saved = store::read().ok().and_then(|all| {
        let list = all.get(key)?.as_array()?;
        Some(list.iter().filter_map(|id| id.as_str().map(str::to_owned)).collect())
    });
    let defaults: &[&str] = if key == "taskbar" { &TASKBAR } else { &START };
    let there = |id: &&&str| installed.iter().any(|info| info.id().as_deref() == Some(**id));
    saved.unwrap_or_else(|| defaults.iter().filter(there).map(|id| id.to_string()).collect())
}

pub fn editor(view: &Rc<View>, key: &'static str) {
    view.heading("Pinned apps");
    let ui = Rc::downgrade(&view.ui);
    let add = button("Add app", "accent", move |_| {
        let Some(ui) = ui.upgrade() else { return };
        let weak = Rc::downgrade(&ui);
        pick(&ui, "Pin an app", move |info| {
            let (Some(ui), Some(id)) = (weak.upgrade(), info.id()) else { return };
            change(&ui, key, |list| {
                if !list.iter().any(|old| *old == id) {
                    list.push(id.to_string());
                }
            });
        });
    });
    let place = if key == "taskbar" { "the taskbar" } else { "Start" };
    Row::new(Some(PIN), "Pinned", &format!("Apps you've pinned to {place}, in their order")).with(&add).card().add_to(view);
    let installed = programs();
    let pins = list(key, &installed);
    for (index, id) in pins.iter().enumerate() {
        let info = installed.iter().find(|info| info.id().as_deref() == Some(id));
        let row = match info {
            Some(info) => Row::with_icon(Some(icon(info, 24)), &info.name(), ""),
            None => Row::new(Some(PIN), id, "Not installed"),
        };
        let control = |glyph, tip: &str, able: bool, step: Option<isize>| {
            let (ui, id) = (Rc::downgrade(&view.ui), id.clone());
            let button = icon_button(glyph, tip, move |_| {
                if let Some(ui) = ui.upgrade() {
                    change(&ui, key, |list| shift(list, &id, step));
                }
            });
            button.set_sensitive(able);
            row.area.append(&button);
        };
        control(UP, "Move up", index > 0, Some(-1));
        control(DOWN, "Move down", index + 1 < pins.len(), Some(1));
        control(CLOSE, "Unpin", true, None);
        row.card().add_to(view);
    }
}

fn change(ui: &Rc<Ui>, key: &'static str, change: impl FnOnce(&mut Vec<String>)) {
    let mut new = list(key, &programs());
    change(&mut new);
    if ui.save(key, Some(new.into())) {
        ui.reload(key);
    }
}

/// Moves an ID by one step, or takes it out. The shell may have changed the list since it was shown.
fn shift(list: &mut Vec<String>, id: &str, step: Option<isize>) {
    let Some(index) = list.iter().position(|other| other == id) else { return };
    match step {
        None => drop(list.remove(index)),
        Some(step) => {
            if let Some(other) = index.checked_add_signed(step).filter(|other| *other < list.len()) {
                list.swap(index, other);
            }
        }
    }
}

/// Lets the user pick one of the installed programs.
pub fn pick(ui: &Rc<Ui>, title: &str, action: impl Fn(&gio::AppInfo) + 'static) {
    let search = gtk::Entry::builder().placeholder_text("Search apps").build();
    let list = column(0);
    let scroll = gtk::ScrolledWindow::builder().child(&list).hscrollbar_policy(gtk::PolicyType::Never).height_request(360).build();
    let content = column(8);
    content.append(&search);
    content.append(&scroll);
    let window = gtk::Window::builder()
        .transient_for(&ui.window)
        .modal(true)
        .decorated(false)
        .title(title)
        .default_width(420)
        .css_classes(["dialog"])
        .build();
    let top = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["dialog-top"]).build();
    top.append(&label(title, "dialog-title"));
    top.append(&content);
    let weak = window.downgrade();
    let cancel = button("Cancel", "normal", move |_| {
        if let Some(window) = weak.upgrade() {
            window.destroy();
        }
    });
    cancel.set_halign(Align::End);
    let bottom = gtk::Box::builder().css_classes(["dialog-buttons"]).halign(Align::Fill).build();
    cancel.set_hexpand(true);
    bottom.append(&cancel);
    let all = column(0);
    all.append(&top);
    all.append(&bottom);
    window.set_child(Some(&all));
    let action = Rc::new(action);
    let mut rows = Vec::new();
    for info in programs() {
        let inside = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        inside.append(&icon(&info, 24));
        inside.append(&label(&info.name(), ""));
        let row = gtk::Button::builder().child(&inside).css_classes(["pick"]).build();
        rows.push((plain(&info.name()), row.clone()));
        list.append(&row);
        let (weak, action) = (window.downgrade(), action.clone());
        row.connect_clicked(move |_| {
            action(&info);
            if let Some(window) = weak.upgrade() {
                window.destroy();
            }
        });
    }
    search.connect_changed(move |search| {
        let wanted = plain(search.text().trim());
        rows.iter().for_each(|(name, row)| row.set_visible(name.contains(&wanted)));
    });
    widgets::close_on_escape(&window);
    window.present();
    search.grab_focus();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_move_and_go() {
        let mut list: Vec<String> = ["a", "b", "c"].map(String::from).into();
        shift(&mut list, "c", Some(-1));
        assert_eq!(list, ["a", "c", "b"]);
        shift(&mut list, "a", Some(-1));
        shift(&mut list, "b", Some(1));
        shift(&mut list, "gone", None);
        assert_eq!(list, ["a", "c", "b"]);
        shift(&mut list, "c", None);
        assert_eq!(list, ["a", "b"]);
    }
}
