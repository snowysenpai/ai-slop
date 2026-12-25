//! Where a tab can be, and the names and icons of the places everyone knows.

use std::path::{Path, PathBuf};

use gtk::prelude::*;
use gtk::{gio, glib};

use crate::glyphs;
use crate::ops::name_of;

#[derive(Clone, Debug)]
pub enum Location {
    Home,
    ThisPc,
    Folder(gio::File),
}

impl PartialEq for Location {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Home, Self::Home) | (Self::ThisPc, Self::ThisPc) => true,
            // Two objects for the same file are equal.
            (Self::Folder(a), Self::Folder(b)) => a.equal(b),
            _ => false,
        }
    }
}

/// A folder of the user that every desktop has.
#[derive(Clone)]
pub struct Known {
    pub name: &'static str,
    pub icon: &'static str,
    pub file: gio::File,
}

/// The pinned folders. Their real names depend on the language, the shown ones are those of Windows.
pub fn known() -> Vec<Known> {
    use glib::UserDirectory as Dir;
    let all = [
        ("Desktop", "user-desktop", Dir::Desktop),
        ("Downloads", "folder-download", Dir::Downloads),
        ("Documents", "folder-documents", Dir::Documents),
        ("Pictures", "folder-pictures", Dir::Pictures),
        ("Music", "folder-music", Dir::Music),
        ("Videos", "folder-videos", Dir::Videos),
    ];
    let home = glib::home_dir();
    all.into_iter()
        .filter_map(|(name, icon, dir)| {
            let path = glib::user_special_dir(dir).unwrap_or_else(|| home.join(name));
            // A folder that was deleted is set to the home folder.
            (path != home && path.is_dir()).then(|| Known { name, icon, file: gio::File::for_path(path) })
        })
        .collect()
}

pub fn trash() -> gio::File {
    gio::File::for_uri("trash:///")
}

pub fn network() -> gio::File {
    gio::File::for_uri("network:///")
}

pub fn in_trash(file: &gio::File) -> bool {
    file.has_uri_scheme("trash")
}

pub fn themed(names: &[&str]) -> gio::Icon {
    gio::ThemedIcon::from_names(names).upcast()
}

impl Location {
    pub fn title(&self) -> String {
        match self {
            Self::Home => "Home".into(),
            Self::ThisPc => "This PC".into(),
            Self::Folder(file) => folder_title(file),
        }
    }

    pub fn icon(&self) -> gio::Icon {
        let file = match self {
            Self::Home => return themed(&["user-home", "go-home"]),
            Self::ThisPc => return themed(&["computer"]),
            Self::Folder(file) => file,
        };
        if let Some(known) = known().iter().find(|k| k.file.equal(file)) {
            return themed(&[known.icon, "folder"]);
        }
        let is_root = file.parent().is_none();
        match file.uri_scheme().as_deref() {
            Some("trash") if is_root => themed(&["user-trash"]),
            Some("network") if is_root => themed(&["network-workgroup", "network-server"]),
            Some("file") if is_root => themed(&["drive-harddisk"]),
            Some("file" | "trash") => themed(&["folder"]),
            _ => themed(&["folder-remote", "folder"]),
        }
    }

    pub fn file(&self) -> Option<&gio::File> {
        match self {
            Self::Folder(file) => Some(file),
            _ => None,
        }
    }

    pub fn parent(&self) -> Option<Self> {
        match self {
            Self::Home => None,
            Self::ThisPc => Some(Self::Home),
            Self::Folder(file) => Some(file.parent().map_or(Self::ThisPc, Self::Folder)),
        }
    }

    /// What the address bar shows as text.
    pub fn address(&self) -> String {
        match self {
            Self::Folder(file) => file.parse_name().into(),
            other => other.title(),
        }
    }

    /// The steps from a well known place to here, and the icon of the kind of place.
    pub fn crumbs(&self) -> (&'static str, Vec<(String, Self)>) {
        let file = match self {
            Self::Home => return (glyphs::HOME, vec![("Home".into(), Self::Home)]),
            Self::ThisPc => return (glyphs::MONITOR, vec![("This PC".into(), Self::ThisPc)]),
            Self::Folder(file) => file,
        };
        let known = known();
        let home = gio::File::for_path(glib::home_dir());
        let (mut steps, mut at) = (Vec::new(), Some(file.clone()));
        while let Some(file) = at {
            steps.push((folder_title(&file), Self::Folder(file.clone())));
            if file.equal(&home) || known.iter().any(|k| k.file.equal(&file)) {
                break;
            }
            at = file.parent();
        }
        steps.reverse();
        let glyph = match file.uri_scheme().as_deref() {
            Some("trash") => glyphs::TRASH,
            Some("file") if file.has_prefix(&home) || file.equal(&home) => glyphs::MONITOR,
            Some("file") => glyphs::DRIVE,
            _ => glyphs::NETWORK,
        };
        (glyph, steps)
    }
}

pub fn folder_title(file: &gio::File) -> String {
    if let Some(known) = known().iter().find(|k| k.file.equal(file)) {
        return known.name.into();
    }
    if file.parent().is_none() {
        return match file.uri_scheme().as_deref() {
            Some("file") => "Local Disk (/)".into(),
            Some("trash") => "Recycle Bin".into(),
            Some("network") => "Network".into(),
            _ => file.parse_name().into(),
        };
    }
    name_of(file)
}

/// Reads what was typed into the address bar.
pub fn parse(text: &str, from: Option<&Path>) -> Option<Location> {
    let text = text.trim();
    match text.to_lowercase().as_str() {
        "" => return None,
        "home" => return Some(Location::Home),
        "this pc" => return Some(Location::ThisPc),
        "network" => return Some(Location::Folder(network())),
        "recycle bin" => return Some(Location::Folder(trash())),
        _ => {}
    }
    if glib::Uri::peek_scheme(text).is_some_and(|s| s.len() > 1) && text.contains(":/") {
        return Some(Location::Folder(gio::File::for_uri(text)));
    }
    let path = match text.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => glib::home_dir().join(rest.trim_start_matches('/')),
        _ => from.map_or_else(|| PathBuf::from("/"), Path::to_owned).join(text),
    };
    Some(Location::Folder(gio::File::for_path(path)))
}

/// A disk or partition, or something like a phone.
#[derive(Clone)]
pub struct Drive {
    pub name: String,
    pub icon: gio::Icon,
    pub mount: Option<gio::Mount>,
    /// Can be mounted if it is not yet.
    pub volume: Option<gio::Volume>,
}

impl Drive {
    pub fn root(&self) -> Option<gio::File> {
        match (&self.mount, &self.volume) {
            (Some(mount), _) => Some(mount.root()),
            // Only the system's own disk has neither.
            (None, None) => Some(gio::File::for_path("/")),
            _ => None,
        }
    }
}

pub fn drives(monitor: &gio::VolumeMonitor) -> Vec<Drive> {
    let mut all = vec![Drive { name: "Local Disk (/)".into(), icon: themed(&["drive-harddisk"]), mount: None, volume: None }];
    for volume in monitor.volumes() {
        let mount = volume.get_mount();
        if mount.as_ref().and_then(|m| m.root().path()).is_some_and(|p| p == Path::new("/")) {
            continue;
        }
        all.push(Drive { name: volume.name().into(), icon: volume.icon(), mount, volume: Some(volume) });
    }
    for mount in monitor.mounts() {
        if mount.volume().is_none() && !mount.is_shadowed() {
            all.push(Drive { name: mount.name().into(), icon: mount.icon(), mount: Some(mount), volume: None });
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_understood() {
        let path = |text: &str| parse(text, Some(Path::new("/usr"))).unwrap().file().unwrap().path().unwrap();
        assert_eq!(path("/etc"), Path::new("/etc"));
        assert_eq!(path("lib"), Path::new("/usr/lib"));
        assert_eq!(path("file:///tmp/a%20b"), Path::new("/tmp/a b"));
        assert_eq!(path("~/x"), glib::home_dir().join("x"));
        assert!(parse(" Home ", None) == Some(Location::Home) && parse("  ", None).is_none());
    }

    #[test]
    fn crumbs_start_at_the_disk() {
        let (_, steps) = Location::Folder(gio::File::for_path("/usr/share/icons")).crumbs();
        let names: Vec<_> = steps.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["Local Disk (/)", "usr", "share", "icons"]);
    }
}
