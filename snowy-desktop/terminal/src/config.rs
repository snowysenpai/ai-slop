//! What the user chose, kept in ~/.config/snowy/terminal.json, and the colours to choose from.

use std::path::PathBuf;

use gtk::{gdk, glib};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Profile {
    pub name: String,
    pub command: String,
    /// The home folder if empty.
    pub directory: String,
    /// The one from the defaults if empty.
    pub scheme: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Config {
    pub default_profile: usize,
    pub profiles: Vec<Profile>,
    pub columns: i64,
    pub rows: i64,
    pub font: String,
    pub font_size: i32,
    pub scheme: String,
    pub cursor: Cursor,
    pub cursor_blinks: bool,
    pub scrollback: i64,
    pub copy_on_select: bool,
    pub warn_before_closing: bool,
    pub warn_before_pasting_lines: bool,
    pub new_tab_after_current: bool,
    pub compact_tabs: bool,
    pub wide_ambiguous: bool,
    pub software_rendering: bool,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Cursor {
    #[default]
    Bar,
    Underscore,
    Box,
}

impl Default for Config {
    fn default() -> Self {
        let profile = |name: &str, command: &str| Profile { name: name.into(), command: command.into(), ..Profile::default() };
        Self {
            default_profile: 0,
            profiles: vec![profile("PowerShell", "pwsh -NoLogo"), profile("Bash", "bash")],
            columns: 120,
            rows: 30,
            font: "Cascadia Mono".into(),
            font_size: 12,
            scheme: SCHEMES[0].name.into(),
            cursor: Cursor::Bar,
            cursor_blinks: true,
            scrollback: 9001,
            copy_on_select: false,
            warn_before_closing: true,
            warn_before_pasting_lines: true,
            new_tab_after_current: false,
            compact_tabs: false,
            wide_ambiguous: false,
            software_rendering: false,
        }
    }
}

pub fn path() -> PathBuf {
    glib::user_config_dir().join("snowy/terminal.json")
}

impl Config {
    pub fn load() -> Self {
        match std::fs::read(path()) {
            Ok(bytes) => serde_json::from_slice(&bytes).map(Self::checked).unwrap_or_else(|err| {
                eprintln!("{} is damaged, using the defaults: {err}", path().display());
                Self::default()
            }),
            Err(err) => {
                if err.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("could not read {}: {err}", path().display());
                }
                Self::default()
            }
        }
    }

    /// The file can be edited by hand, so nothing in it may lead to a terminal that cannot be used.
    pub fn checked(mut self) -> Self {
        self.profiles.retain(|p| !p.command.trim().is_empty());
        if self.profiles.is_empty() {
            self.profiles = Self::default().profiles;
        }
        self.default_profile = self.default_profile.min(self.profiles.len() - 1);
        self.columns = self.columns.clamp(20, 500);
        self.rows = self.rows.clamp(5, 200);
        self.font_size = self.font_size.clamp(5, 72);
        self.scrollback = self.scrollback.clamp(0, 1_000_000);
        self
    }

    pub fn save(&self) -> Result<(), String> {
        let path = path();
        let write = || {
            path.parent().map_or(Ok(()), std::fs::create_dir_all)?;
            // Something edited by hand with a mistake in it is worth keeping.
            if std::fs::read(&path).is_ok_and(|old| serde_json::from_slice::<Self>(&old).is_err()) {
                std::fs::rename(&path, path.with_extension("damaged.json"))?;
            }
            let new = path.with_extension("new");
            std::fs::write(&new, serde_json::to_vec_pretty(self)?)?;
            std::fs::rename(&new, &path)
        };
        write().map_err(|err: std::io::Error| format!("Could not save {}: {err}", path.display()))
    }

    pub fn remove_profile(&mut self, index: usize) {
        if self.profiles.len() > 1 && index < self.profiles.len() {
            self.profiles.remove(index);
            if self.default_profile > index || self.default_profile == self.profiles.len() {
                self.default_profile -= 1;
            }
        }
    }

    pub fn scheme_of(&self, profile: &Profile) -> &'static Scheme {
        let find = |name: &str| SCHEMES.iter().find(|s| s.name == name);
        find(&profile.scheme).or_else(|| find(&self.scheme)).unwrap_or(&SCHEMES[0])
    }
}

pub struct Scheme {
    pub name: &'static str,
    pub text: u32,
    pub back: u32,
    pub cursor: u32,
    /// Black, red, green, yellow, blue, purple, cyan, white, then the same again brighter.
    pub palette: [u32; 16],
}

pub fn color(rgb: u32) -> gdk::RGBA {
    let part = |shift: u32| ((rgb >> shift) & 0xff) as f32 / 255.0;
    gdk::RGBA::new(part(16), part(8), part(0), 1.0)
}

const CAMPBELL: [u32; 16] = [
    0x0c0c0c, 0xc50f1f, 0x13a10e, 0xc19c00, 0x0037da, 0x881798, 0x3a96dd, 0xcccccc, 0x767676, 0xe74856, 0x16c60c, 0xf9f1a5, 0x3b78ff,
    0xb4009e, 0x61d6d6, 0xf2f2f2,
];

pub const SCHEMES: [Scheme; 6] = [
    Scheme { name: "Campbell", text: 0xcccccc, back: 0x0c0c0c, cursor: 0xffffff, palette: CAMPBELL },
    Scheme { name: "Campbell Powershell", text: 0xcccccc, back: 0x012456, cursor: 0xffffff, palette: CAMPBELL },
    Scheme {
        name: "One Half Dark",
        text: 0xdcdfe4,
        back: 0x282c34,
        cursor: 0xffffff,
        palette: [
            0x282c34, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xdcdfe4, 0x5a6374, 0xe06c75, 0x98c379, 0xe5c07b,
            0x61afef, 0xc678dd, 0x56b6c2, 0xdcdfe4,
        ],
    },
    Scheme {
        name: "Solarized Dark",
        text: 0x839496,
        back: 0x002b36,
        cursor: 0xffffff,
        palette: [
            0x002b36, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5, 0x073642, 0xcb4b16, 0x586e75, 0x657b83,
            0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3,
        ],
    },
    Scheme {
        name: "Tango Dark",
        text: 0xd3d7cf,
        back: 0x000000,
        cursor: 0xffffff,
        palette: [
            0x000000, 0xcc0000, 0x4e9a06, 0xc4a000, 0x3465a4, 0x75507b, 0x06989a, 0xd3d7cf, 0x555753, 0xef2929, 0x8ae234, 0xfce94f,
            0x729fcf, 0xad7fa8, 0x34e2e2, 0xeeeeec,
        ],
    },
    Scheme {
        name: "One Half Light",
        text: 0x383a42,
        back: 0xfafafa,
        cursor: 0x4f525d,
        palette: [
            0x383a42, 0xe45649, 0x50a14f, 0xc18301, 0x0184bc, 0xa626a4, 0x0997b3, 0xfafafa, 0x4f525d, 0xdf6c75, 0x98c379, 0xe4c07a,
            0x61afef, 0xc577dd, 0x56b5c1, 0xffffff,
        ],
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn powershell_comes_first() {
        let config = Config::default().checked();
        assert!(config.profiles[config.default_profile].command.starts_with("pwsh"));
    }

    #[test]
    fn a_file_edited_by_hand_stays_usable() {
        let config: Config = serde_json::from_str(r#"{"default_profile": 9, "font_size": 0, "profiles": [{"name": "x"}]}"#).unwrap();
        let config = config.checked();
        assert_eq!((config.profiles.len(), config.default_profile, config.font_size, config.rows), (2, 1, 5, 30));
    }

    #[test]
    fn the_default_profile_stays_the_same_one() {
        let mut config = Config { default_profile: 1, ..Config::default() };
        config.remove_profile(0);
        assert_eq!((config.default_profile, config.profiles[0].name.as_str()), (0, "Bash"));
        config.remove_profile(0);
        assert_eq!(config.profiles.len(), 1);
    }
}
