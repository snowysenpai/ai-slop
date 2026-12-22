use std::collections::HashMap;

use gtk::gio;
use gtk::prelude::*;

/// Which top-level section a process belongs to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Membership {
    #[default]
    Unplaced,
    Background,
    /// Part of the desktop application with this id (e.g. `com.anthropic.Claude`).
    App(String),
}

/// Systemd places every launched desktop application in a unit named `app-<id>-<n>.scope` or
/// `app-<id>@<hash>.service`; everything else (system services, session daemons, kernel threads)
/// counts as background.
pub fn classify_cgroup(path: &str) -> Membership {
    let Some(unit) = path.split('/').find(|c| c.starts_with("app-")) else {
        return Membership::Background;
    };
    let name = unit["app-".len()..]
        .trim_end_matches(".scope")
        .trim_end_matches(".service")
        .trim_end_matches(".slice");

    let id = match name.split_once('@') {
        // Autostarted tray helpers and the like are not something the user opened.
        Some((_, "autostart")) => return Membership::Background,
        Some((id, _)) => id,
        None => match name.rsplit_once('-') {
            Some((id, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => id,
            _ => name,
        },
    };
    // Real dashes are escaped as \x2d, so any plain one separates the launcher from the id.
    let id = ["gnome-", "flatpak-"]
        .iter()
        .find_map(|p| id.strip_prefix(p).filter(|rest| !rest.is_empty()))
        .unwrap_or(id);
    let id = unescape(id);
    if id.is_empty() {
        Membership::Background
    } else {
        Membership::App(id)
    }
}

/// Reverses systemd's `\xNN` escaping of unit names.
fn unescape(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && bytes.get(i + 1) == Some(&b'x') {
            if let Some(b) = s.get(i + 2..i + 4).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(b);
                i += 4;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// How an application is shown: its name and icon, taken from its desktop entry when there is one.
#[derive(Clone)]
pub struct AppInfo {
    pub name: String,
    pub icon: gio::Icon,
}

#[derive(Default)]
pub struct AppNames {
    cache: HashMap<String, AppInfo>,
}

impl AppNames {
    pub fn lookup(&mut self, id: &str) -> AppInfo {
        self.cache.entry(id.to_owned()).or_insert_with(|| find_app(id)).clone()
    }
}

fn find_app(id: &str) -> AppInfo {
    let short = id.rsplit('.').next().unwrap_or(id);
    let exact = [id.to_owned(), id.to_lowercase(), short.to_lowercase()]
        .iter()
        .find_map(|candidate| gio::DesktopAppInfo::new(&format!("{candidate}.desktop")));
    let info = exact.or_else(|| {
        gio::DesktopAppInfo::search(short)
            .into_iter()
            .flatten()
            .find_map(|desktop_id| gio::DesktopAppInfo::new(&desktop_id))
    });
    match info {
        Some(info) => AppInfo {
            name: info.name().to_string(),
            icon: info
                .icon()
                .unwrap_or_else(|| gio::ThemedIcon::new("application-x-executable").upcast()),
        },
        None => AppInfo {
            name: short.to_owned(),
            icon: gio::ThemedIcon::new("application-x-executable").upcast(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const USER: &str = "/user.slice/user-1000.slice/user@1000.service";

    fn app(id: &str) -> Membership {
        Membership::App(id.into())
    }

    #[test]
    fn scope_with_instance_number() {
        let p = format!("{USER}/app.slice/app-com.anthropic.Claude-12345.scope");
        assert_eq!(classify_cgroup(&p), app("com.anthropic.Claude"));
    }

    #[test]
    fn service_with_hash_and_escaped_dash() {
        let p = format!("{USER}/app.slice/app-brave\\x2dbrowser@2acd1dd7a72cacdf46c1dfca.service");
        assert_eq!(classify_cgroup(&p), app("brave-browser"));
    }

    #[test]
    fn scope_and_service_of_one_app_share_an_id() {
        let a = classify_cgroup(&format!("{USER}/app.slice/app-com.microsoft.VSCode-4242.scope"));
        let b = classify_cgroup(&format!("{USER}/app.slice/app-com.microsoft.VSCode@ed4d.service"));
        assert_eq!(a, b);
    }

    #[test]
    fn launcher_prefix_is_dropped() {
        let p = format!("{USER}/app.slice/app-gnome-firefox-4242.scope");
        assert_eq!(classify_cgroup(&p), app("firefox"));
    }

    #[test]
    fn autostart_helpers_are_background() {
        let p = format!("{USER}/app.slice/app-anydesk_global_tray@autostart.service");
        assert_eq!(classify_cgroup(&p), Membership::Background);
    }

    #[test]
    fn services_and_kernel_threads_are_background() {
        for p in [
            format!("{USER}/app.slice/ssh-agent.service"),
            format!("{USER}/session.slice/plasma-kwin_wayland.service"),
            "/system.slice/auditd.service".to_owned(),
            "/".to_owned(),
        ] {
            assert_eq!(classify_cgroup(&p), Membership::Background, "{p}");
        }
    }
}
