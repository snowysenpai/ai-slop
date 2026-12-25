//! Installed programs: listing, searching, and finding the one a window belongs to.

use gtk::prelude::*;
use gtk::{gio, glib};
use snowy_ui::plain;

#[derive(Clone)]
pub struct App {
    pub id: String,
    pub name: String,
    pub category: &'static str,
    /// The name as it is shown and the English one, for searching.
    names: [String; 2],
    keywords: String,
    window_class: Option<String>,
    info: gio::DesktopAppInfo,
}

impl App {
    pub fn icon(&self, size: i32) -> gtk::Image {
        let icon = self.info.icon().unwrap_or_else(|| gio::ThemedIcon::new("application-x-executable").upcast());
        let image = gtk::Image::from_gicon(&icon);
        image.set_pixel_size(size);
        image
    }

    pub fn launch(&self) {
        if let Err(err) = self.info.launch(&[], gio::AppLaunchContext::NONE) {
            eprintln!("could not start {}: {err}", self.name);
        }
    }
}

/// The groups of the Start menu, by the first freedesktop category that matches.
const CATEGORIES: [(&str, &[&str]); 7] = [
    ("Games", &["Game"]),
    ("Developer tools", &["Development"]),
    ("Creativity", &["Graphics", "AudioVideo", "Audio", "Video"]),
    ("Internet", &["Network"]),
    ("Productivity", &["Office", "Education", "Science"]),
    ("System", &["Settings", "System", "Monitor", "PackageManager"]),
    ("Utilities", &["Utility", "Accessibility"]),
];

fn category(list: &str) -> &'static str {
    let has = |wanted: &&str| list.split(';').any(|c| c == *wanted);
    CATEGORIES.iter().find(|(_, names)| names.iter().any(|n| has(&n))).map_or("Other", |(name, _)| name)
}

#[derive(Clone, Default)]
pub struct Apps(pub Vec<App>);

impl Apps {
    pub fn load() -> Self {
        let mut apps: Vec<App> = gio::AppInfo::all()
            .into_iter()
            .filter(|info| info.should_show())
            .filter_map(|info| {
                let info = info.downcast::<gio::DesktopAppInfo>().ok()?;
                let mut keywords: Vec<String> = info.keywords().iter().map(|k| k.to_string()).collect();
                keywords.extend(info.generic_name().map(|n| n.to_string()));
                keywords.push(info.executable().display().to_string());
                Some(App {
                    id: info.id()?.to_string(),
                    name: info.display_name().to_string(),
                    category: category(&info.categories().unwrap_or_default()),
                    names: [plain(&info.display_name()), plain(&info.string("Name").unwrap_or_default())],
                    keywords: plain(&keywords.join(" ")),
                    window_class: info.startup_wm_class().map(|c| c.to_string()),
                    info,
                })
            })
            .collect();
        apps.sort_by_cached_key(|a| glib::FilenameCollationKey::from(a.name.to_lowercase()));
        Self(apps)
    }

    pub fn get(&self, id: &str) -> Option<&App> {
        self.0.iter().find(|a| a.id == id)
    }

    /// The program a window belongs to, by the ID the window gives.
    pub fn of_window(&self, app_id: &str) -> Option<&App> {
        if app_id.is_empty() {
            return None;
        }
        let same = |name: &str| name.eq_ignore_ascii_case(app_id);
        let stem = |a: &App| a.id.trim_end_matches(".desktop").to_owned();
        self.0
            .iter()
            .find(|a| same(&stem(a)))
            .or_else(|| self.0.iter().find(|a| a.window_class.as_deref().is_some_and(same)))
            .or_else(|| self.0.iter().find(|a| stem(a).rsplit('.').next().is_some_and(same)))
    }

    pub fn search(&self, text: &str) -> Vec<App> {
        let text = plain(text.trim());
        let best = |a: &App| a.names.iter().filter_map(|name| rank(name, &a.keywords, &text)).min();
        let mut found: Vec<(u8, &App)> = self.0.iter().filter_map(|a| Some((best(a)?, a))).collect();
        // Of equally good matches, the programs of this desktop come first, and the others stay in alphabetical order.
        found.sort_by_key(|(rank, a)| (*rank, !a.id.starts_with("org.snowytr.")));
        found.into_iter().map(|(_, a)| a.clone()).collect()
    }

    /// Categories that have programs, in alphabetical order with "Other" last.
    pub fn categories(&self) -> Vec<(&'static str, Vec<App>)> {
        let mut names: Vec<&'static str> = self.0.iter().map(|a| a.category).collect();
        names.sort_unstable_by_key(|n| (*n == "Other", *n));
        names.dedup();
        names.into_iter().map(|n| (n, self.0.iter().filter(|a| a.category == n).cloned().collect())).collect()
    }
}

/// How well a program matches, lower being better.
fn rank(name: &str, keywords: &str, text: &str) -> Option<u8> {
    let word_starts = |s: &str| s.split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with(text));
    if text.is_empty() {
        None
    } else if name.starts_with(text) {
        Some(0)
    } else if word_starts(name) {
        Some(1)
    } else if name.contains(text) {
        Some(2)
    } else if word_starts(keywords) {
        Some(3)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_rank_above_keywords() {
        assert_eq!(rank("google chrome", "web", "goo"), Some(0));
        assert_eq!(rank("google chrome", "web", "chr"), Some(1));
        assert_eq!(rank("google chrome", "web", "rome"), Some(2));
        assert_eq!(rank("google chrome", "web browser", "bro"), Some(3));
        assert_eq!(rank("google chrome", "web", "xyz"), None);
        assert_eq!(rank("google chrome", "web", ""), None);
    }

    #[test]
    fn translated_programs_are_found_by_their_english_name() {
        let place = std::env::temp_dir().join(format!("snowy-apps-test-{}", std::process::id()));
        std::fs::create_dir_all(&place).unwrap();
        let app = |id: &str, name: &str, english: &str, keywords: &str| {
            let file = place.join(id);
            std::fs::write(&file, format!("[Desktop Entry]\nType=Application\nName={english}\nExec=true\n")).unwrap();
            let info = gio::DesktopAppInfo::from_filename(&file).unwrap();
            assert_eq!(info.string("Name").as_deref(), Some(english));
            let names = [plain(name), plain(english)];
            App { id: id.into(), name: name.into(), category: "System", names, keywords: plain(keywords), window_class: None, info }
        };
        let apps = Apps(vec![
            app("org.kde.dolphin.desktop", "Dolphin", "Dolphin", "Explorer Dosya Yöneticisi"),
            app("a.desktop", "Dosya Arama", "Search", ""),
            app("org.snowytr.SnowyExplorer.desktop", "Dosya Gezgini", "File Explorer", ""),
        ]);
        std::fs::remove_dir_all(&place).unwrap();
        let first = |text: &str| apps.search(text).first().map(|a| a.name.clone());
        for text in ["explorer", "File Exp", "dosya", "gezgin"] {
            assert_eq!(first(text).as_deref(), Some("Dosya Gezgini"), "{text}");
        }
        assert_eq!(first("dol").as_deref(), Some("Dolphin"));
    }

    #[test]
    fn categories_come_from_the_desktop_file() {
        assert_eq!(category("Qt;KDE;System;TerminalEmulator;"), "System");
        assert_eq!(category("Network;WebBrowser;"), "Internet");
        assert_eq!(category(""), "Other");
    }
}
