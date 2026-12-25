//! The Properties and "Open with" windows.

use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gio, glib, pango};

use crate::dialogs::{self, column};
use crate::files::{self, Meta};
use crate::places::Location;

pub fn show(parent: &gtk::Window, files: Vec<Rc<Meta>>) {
    let Some(first) = files.first().cloned() else { return };
    let body = column(0);
    body.add_css_class("dialog-body");
    body.add_css_class("properties");
    let title = if files.len() == 1 { first.name.clone() } else { files::items(files.len() as u32) };
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    let image = gtk::Image::new();
    // Kept so that the picture is still wanted while the window is open.
    let ticket = crate::thumbs::fill(&image, &first, 48);
    head.append(&image);
    head.append(&gtk::Label::builder().label(&title).xalign(0.0).wrap(true).wrap_mode(pango::WrapMode::WordChar).width_chars(30).max_width_chars(36).hexpand(true).build());
    body.append(&head);
    body.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    let table = gtk::Grid::builder().column_spacing(20).row_spacing(9).build();
    body.append(&table);
    let mut line = 0;
    let mut add = |name: &str, value: &str| {
        table.attach(&gtk::Label::builder().label(name).xalign(0.0).yalign(0.0).css_classes(["below"]).build(), 0, line, 1, 1);
        let value = gtk::Label::builder().label(value).xalign(0.0).wrap(true).wrap_mode(pango::WrapMode::WordChar).width_chars(38).max_width_chars(38).hexpand(true).selectable(true).build();
        // Otherwise the window opens with a text selected.
        value.set_focusable(false);
        table.attach(&value, 1, line, 1, 1);
        line += 1;
        value
    };
    let same = files.iter().all(|f| f.kind == first.kind);
    let kind = if !same {
        "Several types".to_owned()
    } else if first.is_dir || first.content.is_empty() {
        first.kind.clone()
    } else {
        format!("{} ({})", first.kind, first.content)
    };
    add("Type:", &kind);
    if let Some(folder) = first.file.0.parent() {
        add("Location:", &folder.parse_name());
    }
    let size = add("Size:", "Counting…");
    let contents = files.iter().any(|f| f.is_dir).then(|| add("Contains:", "Counting…"));
    if files.len() == 1 {
        if let Some(origin) = &first.origin {
            add("Original location:", &origin.display().to_string());
        }
        let wanted = "time::*,unix::mode,owner::user,owner::group,standard::symlink-target,standard::is-symlink";
        match first.file.0.query_info(wanted, gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS, gio::Cancellable::NONE) {
            Ok(info) => {
                if let Some(target) = info.has_attribute("standard::symlink-target").then(|| info.symlink_target()).flatten() {
                    add("Link to:", &target.display().to_string());
                }
                for (name, attribute) in [("Created:", "time::created"), ("Modified:", "time::modified"), ("Accessed:", "time::access")] {
                    if info.has_attribute(attribute) {
                        add(name, &files::date(info.attribute_uint64(attribute) as i64));
                    }
                }
                if let (Some(user), Some(group)) = (info.attribute_string("owner::user"), info.attribute_string("owner::group")) {
                    add("Owner:", &format!("{user}, group {group}"));
                }
                if info.has_attribute("unix::mode") {
                    add("Permissions:", &rights(info.attribute_uint32("unix::mode")));
                }
            }
            Err(err) => drop(add("Error:", err.message())),
        }
    }
    let window = dialogs::window(Some(parent), &format!("{title} Properties"), &body);
    let cancel = gio::Cancellable::new();
    window.connect_destroy(glib::clone!(#[strong] cancel, move |_| {
        // Moved in here to live as long as the window.
        let _ = &ticket;
        cancel.cancel();
    }));
    window.present();

    let all: Vec<_> = files.iter().map(|f| f.file.0.clone()).collect();
    glib::spawn_future_local(async move {
        let counted = gio::spawn_blocking(move || {
            let mut sum = Sum::default();
            all.iter().for_each(|f| sum.add(f, &cancel));
            sum
        });
        let Ok(sum) = counted.await else { return size.set_label("Unknown") };
        let more = if sum.unread > 0 { format!(", without {} that cannot be read", files::items(sum.unread)) } else { String::new() };
        size.set_label(&format!("{} ({} bytes{more})", files::size(sum.bytes), sum.bytes));
        if let Some(contents) = contents {
            // A folder that was chosen is not inside itself.
            let inside = sum.folders.saturating_sub(files.iter().filter(|f| f.is_dir).count() as u32);
            contents.set_label(&format!("Files: {}, folders: {inside}", sum.files));
        }
    });
}

#[derive(Default)]
struct Sum {
    bytes: u64,
    files: u32,
    folders: u32,
    unread: u32,
}

impl Sum {
    fn add(&mut self, file: &gio::File, cancel: &gio::Cancellable) {
        let flags = gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS;
        let Ok(info) = file.query_info("standard::type,standard::size", flags, Some(cancel)) else {
            self.unread += 1;
            return;
        };
        if info.file_type() != gio::FileType::Directory {
            self.files += 1;
            self.bytes += info.size().max(0) as u64;
            return;
        }
        self.folders += 1;
        let Ok(all) = file.enumerate_children("standard::name", flags, Some(cancel)) else {
            self.unread += 1;
            return;
        };
        while let Ok(Some(info)) = all.next_file(Some(cancel)) {
            self.add(&all.child(&info), cancel);
        }
    }
}

/// "rw-r--r-- (644)".
fn rights(mode: u32) -> String {
    let letters: String = (0..9).map(|i| if mode & (0o400 >> i) != 0 { ['r', 'w', 'x'][i % 3] } else { '-' }).collect();
    format!("{letters} ({:03o})", mode & 0o777)
}

/// Lets the user choose a program for a file.
pub fn open_with(parent: &gtk::Window, meta: &Rc<Meta>) {
    let body = column(12);
    body.add_css_class("dialog-body");
    body.append(&dialogs::label(&format!("How do you want to open “{}”?", meta.name), "text"));
    let list = gtk::ListBox::builder().activate_on_single_click(false).css_classes(["programs"]).build();
    let mut apps = gio::AppInfo::recommended_for_type(&meta.content);
    let mut others: Vec<_> = gio::AppInfo::all().into_iter().filter(|a| a.should_show() && (a.supports_uris() || a.supports_files())).collect();
    others.sort_by_key(|a| a.display_name().to_lowercase());
    others.retain(|other| !apps.iter().any(|a| a.equal(other)));
    apps.append(&mut others);
    for app in &apps {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let icon = app.icon().unwrap_or_else(|| gio::ThemedIcon::new("application-x-executable").upcast());
        row.append(&gtk::Image::builder().gicon(&icon).pixel_size(24).build());
        row.append(&gtk::Label::builder().label(app.display_name()).xalign(0.0).ellipsize(pango::EllipsizeMode::End).build());
        list.append(&row);
    }
    list.select_row(list.row_at_index(0).as_ref());
    body.append(&gtk::ScrolledWindow::builder().child(&list).height_request(320).width_request(360).hscrollbar_policy(gtk::PolicyType::Never).build());
    let always = gtk::CheckButton::with_label("Always use this app for files of this type");
    always.set_sensitive(!meta.content.is_empty());
    body.append(&always);
    let button = gtk::Button::builder().label("Open").css_classes(["push", "blue"]).build();
    body.append(&button);
    let window = dialogs::window(Some(parent), "Open with", &body);
    window.set_modal(true);
    button.connect_clicked(glib::clone!(#[weak] list, move |_| {
        if let Some(row) = list.selected_row() {
            row.emit_activate();
        }
    }));
    let (meta, parent) = (meta.clone(), parent.clone());
    list.connect_row_activated(glib::clone!(#[weak] window, move |_, row| {
        let Some(app) = apps.get(row.index() as usize) else { return };
        window.close();
        let launched = app.launch_uris(&[&meta.uri()], Some(&WidgetExt::display(&parent).app_launch_context()));
        let kept = if always.is_active() { app.set_as_default_for_type(&meta.content) } else { Ok(()) };
        match launched.and(kept) {
            Ok(()) => crate::commands::remember(&meta),
            Err(err) => dialogs::error(Some(&parent), "Open with", err.message()),
        }
    }));
    window.present();
}

/// Properties of a folder that is not in a list, like the current one.
pub fn show_location(parent: &gtk::Window, location: &Location) {
    let Some(file) = location.file() else { return };
    match files::look(file) {
        Ok(meta) => show(parent, vec![Rc::new(Meta { name: location.title(), ..meta })]),
        Err(err) => dialogs::error(Some(parent), "Properties", err.message()),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn rights_read_like_ls() {
        assert_eq!(super::rights(0o100754), "rwxr-xr-- (754)");
    }
}
