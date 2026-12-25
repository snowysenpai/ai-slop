//! Pinned programs and the wallpaper, kept in ~/.config/snowy/shell.json.

use std::path::PathBuf;

use gtk::glib;
use serde::{Deserialize, Serialize};

use crate::apps::Apps;

#[derive(Clone, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Config {
    pub taskbar: Vec<String>,
    pub start: Vec<String>,
    /// Path of a picture; without one the desktop shows a plain gradient.
    pub wallpaper: Option<String>,
    /// Which of the drawn backgrounds is shown without a picture.
    pub theme: Option<String>,
    pub desktop_icons: Option<bool>,
    pub do_not_disturb: Option<bool>,
    /// How long a notification stays on the screen.
    pub notification_seconds: Option<u32>,
    pub animations: Option<bool>,
    /// "#rrggbb"
    pub accent: Option<String>,
    /// "left" or "center"
    pub taskbar_align: Option<String>,
    /// Whether every screen has a taskbar, not only the main one.
    pub taskbar_everywhere: Option<bool>,
    /// With several screens, whose windows a taskbar shows: "all", "main" (all on the main one) or "own".
    pub taskbar_apps: Option<String>,
    /// Whether panels let what is behind them shine through.
    pub transparency: Option<bool>,
    /// How the taskbar looks: always, with a maximized window and while Start is open. See `snowy_ui::look`.
    pub taskbar_look: Option<serde_json::Value>,
    pub taskbar_look_maximized: Option<serde_json::Value>,
    pub taskbar_look_start: Option<serde_json::Value>,
    pub touchpad: Option<bool>,
    pub clock_seconds: Option<bool>,
    pub clock_24h: Option<bool>,
    pub show_recent: Option<bool>,
    /// Whatever else is in the file belongs to someone else and stays there.
    #[serde(flatten)]
    other: serde_json::Map<String, serde_json::Value>,
}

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

pub fn path() -> PathBuf {
    glib::user_config_dir().join("snowy/shell.json")
}

impl Config {
    pub fn load(apps: &Apps) -> Self {
        let installed = |ids: &[&str]| ids.iter().filter(|id| apps.get(id).is_some()).map(|id| id.to_string()).collect();
        let defaults = Self { taskbar: installed(&TASKBAR), start: installed(&START), ..Self::default() };
        match std::fs::read(path()) {
            Ok(bytes) => match read(&bytes, &defaults) {
                Ok(config) => return config,
                Err(err) => eprintln!("{} is damaged, using the defaults: {err}", path().display()),
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => eprintln!("could not read {}: {err}", path().display()),
        }
        defaults
    }

    /// Everything but how see-through things are.
    pub fn without_looks(&self) -> Self {
        Self { transparency: None, taskbar_look: None, taskbar_look_maximized: None, taskbar_look_start: None, ..self.clone() }
    }

    pub fn save(&self) {
        let path = path();
        let written = serde_json::to_vec_pretty(self).map_err(std::io::Error::from).and_then(|bytes| {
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
}

/// A program may have written the file with only its own setting, which must not empty the lists of pinned programs.
fn read(bytes: &[u8], defaults: &Config) -> serde_json::Result<Config> {
    let mut values: serde_json::Map<String, serde_json::Value> = serde_json::from_slice(bytes)?;
    values.entry("taskbar").or_insert_with(|| defaults.taskbar.clone().into());
    values.entry("start").or_insert_with(|| defaults.start.clone().into());
    serde_json::from_value(values.into())
}

/// Adds an ID to a list, or takes it out if it is there.
pub fn toggle(list: &mut Vec<String>, id: &str) {
    match list.iter().position(|i| i == id) {
        Some(index) => drop(list.remove(index)),
        None => list.push(id.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_lists_and_unknown_keys_survive() {
        let defaults = Config { taskbar: vec!["a".into()], start: vec!["b".into()], ..Config::default() };
        let config = read(br#"{"start": [], "future": 5}"#, &defaults).unwrap();
        assert_eq!((config.taskbar.len(), config.start.len()), (1, 0));
        assert_eq!(serde_json::to_value(&config).unwrap()["future"], 5);
        assert!(read(b"{", &defaults).is_err());
    }
}
