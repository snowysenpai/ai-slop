//! How the user likes the lists, kept in ~/.config/snowy/explorer.json.

use std::cell::RefCell;
use std::path::PathBuf;

use gtk::glib;
use serde::{Deserialize, Serialize};

use crate::view::Mode;

#[derive(Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Settings {
    pub hidden_files: bool,
    pub details_pane: bool,
    pub mode: Mode,
    /// Where other programs last opened or saved something.
    pub picker_folder: Option<String>,
    /// Speed and time in the window that shows a copy.
    pub copy_details: bool,
    /// Folders that were pinned to Quick access, as URIs.
    pub pinned: Vec<String>,
    /// The folders of the user that were taken out of it, by their Windows names.
    pub unpinned: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self { hidden_files: false, details_pane: false, mode: Mode::Details, picker_folder: None, copy_details: true, pinned: Vec::new(), unpinned: Vec::new() }
    }
}

fn path() -> PathBuf {
    glib::user_config_dir().join("snowy/explorer.json")
}

fn load() -> Settings {
    match std::fs::read(path()) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|err| {
            eprintln!("{} is damaged, using the defaults: {err}", path().display());
            Settings::default()
        }),
        Err(err) => {
            if err.kind() != std::io::ErrorKind::NotFound {
                eprintln!("could not read {}: {err}", path().display());
            }
            Settings::default()
        }
    }
}

thread_local!(static CURRENT: RefCell<Settings> = RefCell::new(load()));

pub fn get() -> Settings {
    CURRENT.with_borrow(Clone::clone)
}

/// The window for other programs is a process of its own, so the pins may have changed in the file.
pub fn pins() -> (Vec<String>, Vec<String>) {
    CURRENT.with_borrow_mut(|s| {
        read_pins(s);
        (s.pinned.clone(), s.unpinned.clone())
    })
}

fn read_pins(settings: &mut Settings) {
    if let Some(now) = std::fs::read(path()).ok().and_then(|bytes| serde_json::from_slice::<Settings>(&bytes).ok()) {
        (settings.pinned, settings.unpinned) = (now.pinned, now.unpinned);
    }
}

pub fn change(change: impl FnOnce(&mut Settings)) {
    let settings = CURRENT.with_borrow_mut(|s| {
        read_pins(s);
        change(s);
        s.clone()
    });
    let path = path();
    let written = serde_json::to_vec_pretty(&settings).map_err(std::io::Error::from).and_then(|bytes| {
        path.parent().map_or(Ok(()), std::fs::create_dir_all)?;
        // Renamed into place, so a crash cannot leave half a file.
        let new = path.with_extension("new");
        std::fs::write(&new, bytes)?;
        std::fs::rename(&new, &path)
    });
    if let Err(err) = written {
        eprintln!("could not save {}: {err}", path.display());
    }
}
