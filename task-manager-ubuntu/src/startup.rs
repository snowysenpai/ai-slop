//! Startup apps: XDG autostart entries of the system and the user.
//!
//! System entries are switched off with a user entry of the same name that says `Hidden=true`. Entries the user
//! already has are edited in place, and only overrides written by this app are ever removed.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use gtk::prelude::*;
use gtk::{gio, glib};

use crate::table::{Cell, Column, Spec};

pub const COLUMNS: &[Column] = &[
    Column::text("name", "Name", 260),
    Column::text("source", "Source", 110),
    Column::text("status", "Status", 100),
    Column::text("command", "Command", 420),
];

const GROUP: &str = "[Desktop Entry]";
const MARKER: &str = "X-TaskManager-Override";

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Entry {
    pub file: String,
    pub path: PathBuf,
    pub name: String,
    pub command: String,
    pub icon: String,
    pub enabled: bool,
    pub user: bool,
}

/// Value of a key in the main group.
fn get<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines()
        .skip_while(|l| l.trim() != GROUP)
        .skip(1)
        .take_while(|l| !l.starts_with('['))
        .filter_map(|l| l.split_once('='))
        .find(|(k, _)| k.trim() == key)
        .map(|(_, v)| v.trim())
}

/// Sets a key in the main group and leaves everything else as it is.
fn set(text: &str, key: &str, value: &str) -> String {
    let mut out = Vec::new();
    let (mut inside, mut done) = (false, false);
    for line in text.lines() {
        if line.starts_with('[') {
            inside = line.trim() == GROUP;
            out.push(line.to_owned());
            if inside && !done && get(text, key).is_none() {
                out.push(format!("{key}={value}"));
                done = true;
            }
        } else if inside && !done && line.split_once('=').is_some_and(|(k, _)| k.trim() == key) {
            out.push(format!("{key}={value}"));
            done = true;
        } else {
            out.push(line.to_owned());
        }
    }
    out.join("\n") + "\n"
}

fn is_true(text: &str, key: &str) -> bool {
    get(text, key) == Some("true")
}

/// Parts of the desktop itself (panel, polkit agent…) hide from settings; switching them off breaks the session.
fn is_plumbing(text: &str) -> bool {
    is_true(text, "NoDisplay") || is_true(text, "X-systemd-skip") || get(text, "X-KDE-autostart-phase").is_some()
}

fn runs_on(text: &str, desktops: &[&str]) -> bool {
    let listed = |key: &str| get(text, key).map(|v| v.split(';').any(|d| desktops.contains(&d)));
    listed("OnlyShowIn").unwrap_or(true) && !listed("NotShowIn").unwrap_or(false)
}

fn enabled(text: &str) -> bool {
    !is_true(text, "Hidden") && get(text, "X-GNOME-Autostart-enabled") != Some("false")
}

fn localized<'a>(text: &'a str, key: &str, languages: &[glib::GString]) -> &'a str {
    languages
        .iter()
        .find_map(|l| get(text, &format!("{key}[{l}]")))
        .or_else(|| get(text, key))
        .unwrap_or_default()
}

fn scan(system: &[PathBuf], user: &Path, desktops: &[&str]) -> Vec<Entry> {
    // Later directories win: least important system directory first, the user's last.
    let mut texts: BTreeMap<String, (PathBuf, String, Option<String>)> = BTreeMap::new();
    for dir in system.iter().rev().map(PathBuf::as_path).chain([user]) {
        for path in fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()) {
            if path.extension().is_none_or(|e| e != "desktop") {
                continue;
            }
            let (Some(file), Ok(text)) = (path.file_name().map(|f| f.to_string_lossy().into_owned()), fs::read_to_string(&path))
            else {
                continue;
            };
            let below = texts.remove(&file).filter(|_| dir == user).map(|(_, text, _)| text);
            texts.insert(file, (path, text, below));
        }
    }
    let languages = glib::language_names();
    texts
        .into_iter()
        .filter_map(|(file, (path, text, below))| {
            // An override may be as short as "Hidden=true"; the entry below it still has the details.
            let details = below.as_deref().filter(|_| get(&text, "Exec").is_none()).unwrap_or(&text);
            if is_plumbing(details) || is_plumbing(&text) || !runs_on(details, desktops) {
                return None;
            }
            let name = localized(details, "Name", &languages);
            Some(Entry {
                name: if name.is_empty() { file.trim_end_matches(".desktop").to_owned() } else { name.to_owned() },
                command: get(details, "Exec").unwrap_or_default().to_owned(),
                icon: get(details, "Icon").unwrap_or_default().to_owned(),
                enabled: enabled(&text),
                user: path.starts_with(user) && below.is_none(),
                file,
                path,
            })
        })
        .collect()
}

fn directories() -> (Vec<PathBuf>, PathBuf) {
    let system = glib::system_config_dirs().into_iter().map(|d| d.join("autostart")).collect();
    (system, glib::user_config_dir().join("autostart"))
}

pub fn list() -> Vec<Entry> {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let (system, user) = directories();
    scan(&system, &user, &desktop.split(':').collect::<Vec<_>>())
}

fn change(entry: &Entry, user: &Path, enable: bool) -> io::Result<()> {
    let own = user.join(&entry.file);
    // Writing through a link would change the program's menu entry instead.
    if own.is_symlink() {
        return Err(io::Error::other("the entry is a link to another file; replace it with a copy first"));
    }
    let hidden = if enable { "false" } else { "true" };
    if own.exists() {
        let text = fs::read_to_string(&own)?;
        if enable && is_true(&text, MARKER) {
            return fs::remove_file(own);
        }
        let mut text = set(&text, "Hidden", hidden);
        if enable && get(&text, "X-GNOME-Autostart-enabled") == Some("false") {
            text = set(&text, "X-GNOME-Autostart-enabled", "true");
        }
        fs::write(own, text)
    } else {
        fs::create_dir_all(user)?;
        let text = fs::read_to_string(&entry.path)?;
        fs::write(own, set(&set(&text, "Hidden", hidden), MARKER, "true"))
    }
}

pub fn set_enabled(file: &str, enable: bool) -> Result<(), String> {
    let entry = list().into_iter().find(|e| e.file == file).ok_or("the entry no longer exists")?;
    change(&entry, &directories().1, enable).map_err(|e| e.to_string())
}

pub fn rows(entries: &[Entry]) -> Vec<Spec> {
    entries
        .iter()
        .map(|e| {
            let icon: gio::Icon = if e.icon.starts_with('/') {
                gio::FileIcon::new(&gio::File::for_path(&e.icon)).upcast()
            } else {
                gio::ThemedIcon::from_names(&[e.icon.as_str(), "application-x-executable"]).upcast()
            };
            Spec {
                key: e.file.clone(),
                icon: Some(icon),
                search: format!("{}\n{}", e.name.to_lowercase(), e.command.to_lowercase()),
                cells: vec![
                    Cell::text(&e.name),
                    Cell::text(if e.user { "User" } else { "System" }),
                    Cell::text(if e.enabled { "Enabled" } else { "Disabled" }),
                    Cell::text(&e.command),
                ],
                ..Spec::default()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: &str = "[Desktop Entry]\nName=Foo\nExec=foo\nIcon=foo\n\n[Desktop Action x]\nName=Bar\nHidden=true\n";

    fn dirs(name: &str) -> (PathBuf, PathBuf) {
        let base = std::env::temp_dir().join(format!("tm-autostart-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (system, user) = (base.join("system"), base.join("user"));
        fs::create_dir_all(&system).unwrap();
        fs::create_dir_all(&user).unwrap();
        (system, user)
    }

    #[test]
    fn keys_are_read_and_written_in_the_main_group_only() {
        assert_eq!(get(APP, "Hidden"), None);
        let off = set(APP, "Hidden", "true");
        assert_eq!(get(&off, "Hidden"), Some("true"));
        assert_eq!(off.matches("Hidden=").count(), 2);
        assert_eq!(set(&off, "Hidden", "false").matches("Hidden=").count(), 2);
        assert_eq!(get(&off, "Name"), Some("Foo"));
    }

    #[test]
    fn system_entry_is_overridden_and_restored() {
        let (system, user) = dirs("system");
        fs::write(system.join("foo.desktop"), APP).unwrap();
        let list = || scan(&[system.clone()], &user, &["KDE"]);
        let e = list().remove(0);
        assert!(e.enabled && !e.user);
        change(&e, &user, false).unwrap();
        let e = list().remove(0);
        assert!(!e.enabled && !e.user && e.name == "Foo");
        change(&e, &user, true).unwrap();
        assert!(list()[0].enabled);
        assert!(!user.join("foo.desktop").exists());
        assert_eq!(fs::read_to_string(system.join("foo.desktop")).unwrap(), APP);
    }

    #[test]
    fn user_entry_is_never_deleted() {
        let (system, user) = dirs("user");
        fs::write(user.join("foo.desktop"), APP).unwrap();
        let list = || scan(&[system.clone()], &user, &["KDE"]);
        change(&list()[0], &user, false).unwrap();
        assert!(!list()[0].enabled && list()[0].user);
        change(&list()[0], &user, true).unwrap();
        assert!(list()[0].enabled && user.join("foo.desktop").exists());
    }

    #[test]
    fn linked_entries_are_left_alone() {
        let (system, user) = dirs("link");
        fs::write(system.join("menu.desktop"), APP).unwrap();
        std::os::unix::fs::symlink(system.join("menu.desktop"), user.join("foo.desktop")).unwrap();
        let e = scan(&[], &user, &["KDE"]).remove(0);
        assert!(change(&e, &user, false).is_err());
        assert_eq!(fs::read_to_string(system.join("menu.desktop")).unwrap(), APP);
    }

    #[test]
    fn plumbing_and_other_desktops_are_not_listed() {
        assert!(is_plumbing("[Desktop Entry]\nNoDisplay=true\n"));
        assert!(is_plumbing("[Desktop Entry]\nX-KDE-autostart-phase=1\n"));
        assert!(!runs_on("[Desktop Entry]\nOnlyShowIn=GNOME;\n", &["KDE"]));
        assert!(!runs_on("[Desktop Entry]\nNotShowIn=KDE;\n", &["KDE"]));
        assert!(runs_on(APP, &["KDE"]));
    }
}
