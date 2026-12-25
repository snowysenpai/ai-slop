//! The pages, how they hang together, and the search over them.

pub mod accounts;
mod apps;
mod bluetooth;
mod devices;
mod display;
mod home;
mod network;
mod night;
mod personalization;
mod pins;
mod power;
mod sound;
mod system;
mod time;
mod update;

use std::rc::Rc;

use snowy_ui::glyph::{BLUETOOTH, ETHERNET, GEAR, MOON, PERSON, POWER, SPEAKER_HIGH, TOUCHPAD, WIFI};
use snowy_ui::plain;

use crate::glyphs::*;
use crate::ui::View;
use crate::widgets::{link, Row};

pub struct Page {
    pub id: &'static str,
    pub title: &'static str,
    pub parent: Option<&'static str>,
    pub glyph: &'static str,
    /// Text of the card that leads here.
    pub about: &'static str,
    /// Settings on the page, for the search.
    pub settings: &'static [&'static str],
    pub build: fn(&Rc<View>),
}

const fn page(
    id: &'static str, parent: &'static str, title: &'static str, glyph: &'static str, about: &'static str,
    settings: &'static [&'static str], build: fn(&Rc<View>),
) -> Page {
    Page { id, title, parent: if parent.is_empty() { None } else { Some(parent) }, glyph, about, settings, build }
}

pub static PAGES: &[Page] = &[
    page("home", "", "Home", GEAR, "", &["Device name"], home::build),
    page("system", "", "System", DISPLAY, "", &[], system::build),
    page("bluetooth", "", "Bluetooth & devices", BLUETOOTH, "", &["Add a Bluetooth device", "Pair headphones, mouse or keyboard"], bluetooth::build),
    page("network", "", "Network & internet", WIFI, "", &["Internet connection"], network::build),
    page("personalization", "", "Personalization", PALETTE, "", &[], personalization::build),
    page("apps", "", "Apps", LIST, "", &[], children),
    page("accounts", "", "Accounts", PERSON, "", &[], accounts::build),
    page("time", "", "Time & language", CLOCK, "", &[], time::build),
    page("accessibility", "", "Accessibility", INFO, "", &["Mouse pointer size", "Animation effects"], devices::accessibility),
    page("update", "", "System update", SYNC, "", &["Check for updates", "Install updates"], update::build),
    page("display", "system", "Display", DISPLAY, "Monitors, brightness, resolution", &["Brightness", "Screen resolution", "Arrange or duplicate displays", "Main display", "Refresh rate", "Scale", "Display orientation", "Color profile", "HDR"], display::build),
    page("nightlight", "display", "Night light", MOON, "Warmer colors in the evening", &["Night light schedule", "Blue light", "Warmer colors"], night::build),
    page("sound", "system", "Sound", SPEAKER_HIGH, "Volume levels, output, input, sound devices", &["Volume", "Mute", "Microphone", "Speakers and headphones"], sound::build),
    page("notifications", "system", "Notifications", BELL_RING, "Alerts from apps and system, do not disturb", &["Do not disturb", "Dismiss notifications after"], devices::notifications),
    page("power", "system", "Power & battery", POWER, "Battery level, power mode", &["Power mode", "Battery health"], power::build),
    page("storage", "system", "Storage", STORAGE, "Storage space, drives", &["Free disk space"], system::storage),
    page("multitasking", "system", "Multitasking", WINDOWS, "Alt + Tab", &["Alt + Tab on each display"], system::multitasking),
    page("about", "system", "About", INFO, "Device specifications, rename PC, system specifications", &["Rename this PC", "Processor, memory and graphics", "Kernel version"], system::about),
    page("mouse", "bluetooth", "Mouse", MOUSE, "Buttons, mouse pointer speed, scrolling", &["Mouse pointer speed", "Primary mouse button", "Pointer acceleration"], devices::mouse),
    page("touchpad", "bluetooth", "Touchpad", TOUCHPAD, "Taps, gestures, cursor speed", &["Tap to click", "Natural scrolling"], devices::touchpad),
    page("keyboard", "bluetooth", "Keyboard", KEYBOARD, "Key repeat", &["Key repeat speed", "Key repeat delay"], devices::keyboard),
    page("wifi", "network", "Wi-Fi", WIFI, "Connect, available networks, properties", &["Available networks", "Wi-Fi password"], network::wifi),
    page("known", "wifi", "Manage known networks", LIST, "Forget networks, connect automatically", &["Forget a network"], network::known),
    page("ethernet", "network", "Ethernet", ETHERNET, "Connection state, IP and DNS details", &["IP address", "DNS server"], network::ethernet),
    page("vpn", "network", "VPN", SHIELD, "Add, connect, details", &["Add a VPN"], network::vpn),
    page("background", "personalization", "Background", PICTURE, "Background picture or theme", &["Wallpaper", "Desktop picture"], personalization::background),
    page("colors", "personalization", "Colors", PALETTE, "Accent color, transparency effects", &["Accent color", "Transparency effects"], personalization::colors),
    page("themes", "personalization", "Themes", BRUSH, "Background and accent color together", &["Change the theme"], personalization::themes),
    page("lockscreen", "personalization", "Lock screen", LOCK_SCREEN, "Lock screen picture", &["Lock screen picture"], personalization::lock_screen),
    page("start", "personalization", "Start", START, "Pinned apps, recent items", &["Show recent items in Start", "Apps pinned to Start"], personalization::start),
    page("taskbar", "personalization", "Taskbar", TASKBAR, "Alignment, transparency, clock, pinned apps", &["Taskbar alignment", "Taskbar transparency and blur", "Show seconds in the clock", "Apps pinned to the taskbar"], personalization::taskbar),
    page("installed", "apps", "Installed apps", LIST, "Find, open and uninstall apps on this PC", &["Uninstall an app"], apps::installed),
    page("defaults", "apps", "Default apps", DEFAULTS, "Defaults for the web, mail, pictures and other files", &["Default browser", "Default mail app", "Default video player"], apps::defaults),
    page("startup", "apps", "Startup", STARTUP, "Apps that start automatically when you sign in", &["Autostart"], apps::startup),
    page("info", "accounts", "Your info", PERSON, "Name and profile photo", &["Profile photo", "Your name"], accounts::info),
    page("signin", "accounts", "Sign-in options", KEY, "How you sign in to this PC", &["Password", "Automatic sign-in"], accounts::signin),
    page("datetime", "time", "Date & time", CLOCK, "Time zone, automatic clock, clock format", &["Time zone", "Set time automatically", "24-hour clock"], time::datetime),
    page("language", "time", "Language & region", GLOBE, "Display language, regional format", &["Regional format"], time::language),
    page("typing", "time", "Typing", KEYBOARD, "Keyboard languages and layouts", &["Keyboard layout", "Add a keyboard language"], time::typing),
];

impl Page {
    /// This page with everything above it, from the top.
    pub fn line(&'static self) -> Vec<&'static Page> {
        let mut line = vec![self];
        while let Some(parent) = line[0].parent.and_then(|id| PAGES.iter().find(|page| page.id == id)) {
            line.insert(0, parent);
        }
        line
    }
}

/// Finds a page by its ID or by its title in any case.
pub fn find(name: &str) -> Option<&'static Page> {
    let name = name.trim().to_lowercase();
    PAGES.iter().find(|page| page.id == name || page.title.to_lowercase() == name)
}

/// Pages and settings that contain every word of a question, those beginning with it first.
pub fn search(question: &str) -> Vec<(&'static str, &'static Page)> {
    let question = plain(question.trim());
    if question.is_empty() {
        return Vec::new();
    }
    let all = PAGES.iter().flat_map(|page| std::iter::once(page.title).chain(page.settings.iter().copied()).map(move |text| (text, page)));
    let mut found: Vec<_> = all
        .filter_map(|(text, page)| {
            let lower = plain(text);
            let rank = if lower.starts_with(&question) {
                0
            } else if question.split_whitespace().all(|word| lower.contains(word)) {
                1
            } else {
                return None;
            };
            Some((rank, text, page))
        })
        .collect();
    found.sort_by_key(|(rank, ..)| *rank);
    found.into_iter().map(|(_, text, page)| (text, page)).take(8).collect()
}

/// Cards for the pages below this one.
pub fn children(view: &Rc<View>) {
    for page in PAGES.iter().filter(|page| page.parent == Some(view.page.id)) {
        view.add(&card(view, page.id));
    }
}

pub fn card(view: &Rc<View>, id: &str) -> gtk::Button {
    let page = PAGES.iter().find(|page| page.id == id).expect("cards are only made for pages in the table");
    let ui = Rc::downgrade(&view.ui);
    link(Row::new(Some(page.glyph), page.title, page.about), move || {
        if let Some(ui) = ui.upgrade() {
            ui.open(page.id);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_hang_together() {
        for (index, page) in PAGES.iter().enumerate() {
            assert!(PAGES[..index].iter().all(|other| other.id != page.id), "{} twice", page.id);
            assert!(page.parent.is_none_or(|id| PAGES.iter().any(|other| other.id == id)), "{}", page.id);
        }
        let line: Vec<_> = find("known").unwrap().line().iter().map(|page| page.id).collect();
        assert_eq!(line, ["network", "wifi", "known"]);
    }

    #[test]
    fn search_finds_pages_and_settings() {
        assert_eq!(search("Blu")[0].1.id, "bluetooth");
        assert_eq!((search("bright")[0].0, search("bright")[0].1.id), ("Brightness", "display"));
        assert_eq!(search("time zone")[0].1.id, "datetime");
        assert_eq!(search("clock seconds")[0].1.id, "taskbar");
        assert!(search("  ").is_empty() && search("printer").is_empty());
    }

    #[test]
    fn page_names_from_the_command_line() {
        for name in ["display", "network", "bluetooth", "sound", "background", "taskbar", "Wi-Fi", "Date & time"] {
            assert!(find(name).is_some(), "{name}");
        }
        assert!(find("gaming").is_none());
    }
}
