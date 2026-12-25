//! System updates: dnf lists them here. Installing them is the work of a system service, so closing this window or
//! signing out does not stop it halfway; this page only follows what the service writes.

use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gio, glib, Align};

use crate::glyphs::{CHECK, LIST, SYNC};
use crate::ui::View;
use crate::widgets::{button, column, label, Expander, Row};
use snowy_ui::glyph::Glyph;
use snowy_ui::update;

#[derive(Debug, PartialEq)]
struct Update {
    name: String,
    version: String,
}

pub fn build(view: &Rc<View>) {
    let hero = gtk::Box::builder().spacing(20).css_classes(["hero"]).build();
    let sign = Glyph::new(SYNC, 56);
    sign.area.add_css_class("accent-icon");
    sign.area.set_valign(Align::Center);
    let texts = column(4);
    texts.set_valign(Align::Center);
    texts.set_hexpand(true);
    let (state, about) = (label("Looking for updates…", "device"), label("", "small"));
    texts.append(&state);
    texts.append(&about);
    let check = button("Check for updates", "normal", |_| {});
    let install = button("Install all", "accent", |_| {});
    install.set_visible(false);
    for widget in [sign.area.upcast_ref::<gtk::Widget>(), texts.upcast_ref(), install.upcast_ref(), check.upcast_ref()] {
        hero.append(widget);
    }
    view.add(&hero);
    let work = Work::new();
    view.add(&work.area);
    let list = column(4);
    view.add(&list);

    let look = {
        let (check, list, install) = (check.clone(), list.clone(), install.clone());
        let weak = Rc::downgrade(view);
        Rc::new(move |refresh: bool| {
            let Some(view) = weak.upgrade() else { return };
            check.set_sensitive(false);
            state.set_label("Looking for updates…");
            about.set_label("");
            let (check, install, list, state, about, sign) =
                (check.clone(), install.clone(), list.clone(), state.clone(), about.clone(), sign.clone());
            let weak = weak.clone();
            view.spawn(async move {
                let found = updates(refresh).await;
                check.set_sensitive(true);
                crate::widgets::clear(&list);
                let found = match found {
                    Ok(found) => found,
                    Err(err) => {
                        state.set_label("Could not look for updates");
                        if let Some(view) = weak.upgrade() {
                            view.show_error(&err);
                        }
                        return;
                    }
                };
                install.set_visible(!found.is_empty());
                sign.set(if found.is_empty() { CHECK } else { SYNC });
                let when = glib::DateTime::now_local().and_then(|t| t.format("%H:%M")).map(|t| t.to_string()).unwrap_or_default();
                about.set_label(&if refresh { format!("Last checked: today, {when}") } else { "From what this PC already knows".into() });
                state.set_label(&match found.len() {
                    0 => "You're up to date".into(),
                    1 => "1 update is available".to_owned(),
                    count => format!("{count} updates are available"),
                });
                if !found.is_empty() {
                    let all = Expander::new(Row::new(Some(LIST), "Available updates", "Programs and parts of the system"), found.len() < 12);
                    for update in &found {
                        all.add(&Row::new(None, &update.name, &update.version).area);
                    }
                    list.append(&all.area);
                }
            });
        })
    };
    let again = look.clone();
    check.connect_clicked(move |_| again(true));

    let follow = {
        let (weak, look, check, install) = (Rc::downgrade(view), look.clone(), check.clone(), install.clone());
        Rc::new(move || {
            let Some(view) = weak.upgrade() else { return };
            let (weak, look, work, check, install) = (weak.clone(), look.clone(), work.clone(), check.clone(), install.clone());
            check.set_sensitive(false);
            install.set_sensitive(false);
            view.spawn(async move {
                let result = work.follow().await;
                check.set_sensitive(true);
                install.set_sensitive(true);
                match result {
                    Ok(()) => {
                        look(false);
                        work.done().await;
                    }
                    Err(err) => {
                        work.area.set_visible(false);
                        if let Some(view) = weak.upgrade() {
                            view.show_error(&err);
                        }
                    }
                }
            });
        })
    };
    let (weak, started) = (Rc::downgrade(view), follow.clone());
    install.connect_clicked(move |install| {
        let Some(view) = weak.upgrade() else { return };
        install.set_sensitive(false);
        let (weak, install, started) = (weak.clone(), install.clone(), started.clone());
        view.spawn(async move {
            match start().await {
                Ok(true) => started(),
                Ok(false) => install.set_sensitive(true),
                Err(err) => {
                    install.set_sensitive(true);
                    if let Some(view) = weak.upgrade() {
                        view.show_error(&err);
                    }
                }
            }
        });
    });
    // One may be running since before this page was opened.
    view.spawn(async move {
        if is_running().await {
            follow();
        } else {
            look(false);
        }
    });
}

/// Asks for permission and starts the service. `false` if the user said no.
async fn start() -> Result<bool, String> {
    let args: Vec<&std::ffi::OsStr> = ["pkexec"].iter().chain(&update::COMMAND).map(std::ffi::OsStr::new).collect();
    let failed = |err: glib::Error| format!("pkexec: {}", err.message());
    let process = gio::Subprocess::newv(&args, gio::SubprocessFlags::STDERR_PIPE).map_err(failed)?;
    let (_, errors) = process.communicate_utf8_future(None).await.map_err(failed)?;
    match process.has_exited().then(|| process.exit_status()) {
        Some(0) => Ok(true),
        // The window was closed, or the password was wrong too often.
        Some(126 | 127) => Ok(false),
        _ => Err(errors.map(|e| e.trim().to_owned()).filter(|e| !e.is_empty()).unwrap_or_else(|| "The update could not be started.".into())),
    }
}

async fn is_running() -> bool {
    crate::run::command(&["systemctl", "show", "--property=ActiveState", "--value", update::UNIT])
        .await
        .is_ok_and(|state| matches!(state.trim(), "active" | "activating" | "deactivating"))
}

/// The bar that shows how far an update is.
#[derive(Clone)]
struct Work {
    area: gtk::Box,
    title: gtk::Label,
    now: gtk::Label,
    bar: gtk::ProgressBar,
}

impl Work {
    fn new() -> Self {
        let area = column(8);
        area.set_css_classes(&["card", "work"]);
        let title = label("", "strong");
        let bar = gtk::ProgressBar::new();
        let now = label("", "small");
        now.set_ellipsize(gtk::pango::EllipsizeMode::End);
        for widget in [title.upcast_ref::<gtk::Widget>(), bar.upcast_ref(), now.upcast_ref()] {
            area.append(widget);
        }
        area.set_visible(false);
        Self { area, title, now, bar }
    }

    /// Shows what the service does until it has ended.
    async fn follow(&self) -> Result<(), String> {
        self.title.set_label("Preparing the update…");
        self.now.set_label("You can close this window, the update goes on.");
        self.bar.set_visible(true);
        self.bar.set_fraction(0.0);
        self.area.set_visible(true);
        loop {
            // Asked first, so that the last lines are there when it says no.
            let running = is_running().await;
            let log = gio::spawn_blocking(|| std::fs::read(update::LOG)).await;
            let log = log.ok().and_then(Result::ok).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default();
            let state = progress(&log);
            if let Some(code) = state.ended {
                return if code == 0 { Ok(()) } else { Err(complaint(&log)) };
            }
            if !running {
                return Err("The update stopped before it was finished. Try it again.".into());
            }
            if let Some((done, all)) = state.step {
                self.title.set_label(if state.installing { "Installing updates…" } else { "Downloading updates…" });
                self.bar.set_fraction(f64::from(done) / f64::from(all.max(1)));
                self.now.set_label(&format!("{done} of {all}: {}", state.now));
            }
            glib::timeout_future(std::time::Duration::from_millis(700)).await;
        }
    }

    async fn done(&self) {
        self.bar.set_visible(false);
        self.title.set_label("The update is finished");
        // Says so by failing.
        let restart = crate::run::command(&["dnf", "needs-restarting", "--reboothint"]).await.is_err();
        self.now.set_label(if restart { "Restart the PC to use the new parts of the system." } else { "Nothing else to do." });
    }
}

#[derive(Debug, Default, PartialEq)]
struct State<'a> {
    step: Option<(u32, u32)>,
    now: &'a str,
    installing: bool,
    ended: Option<i32>,
}

/// Reads how far dnf is from what it has printed: lines like "[ 12/575] Upgrading a-1.2 100% | …".
fn progress(log: &str) -> State<'_> {
    let ended = log.trim_end().lines().last().and_then(|line| line.trim().strip_prefix(update::ENDED)?.trim().parse().ok());
    let (installing, part) = match log.rfind("Running transaction") {
        Some(start) => (true, &log[start..]),
        None => (false, log),
    };
    let step = part.lines().rev().find_map(|line| {
        let (numbers, rest) = line.trim().strip_prefix('[')?.split_once(']')?;
        let (done, all) = numbers.split_once('/')?;
        let name = rest.split(" 100% ").next().unwrap_or(rest).split(" | ").next().unwrap_or(rest).trim();
        Some(((done.trim().parse().ok()?, all.trim().parse().ok()?), name))
    });
    State { step: step.map(|(step, _)| step), now: step.map_or("", |(_, now)| now), installing, ended }
}

/// The last thing dnf said, without its progress.
fn complaint(log: &str) -> String {
    let lines: Vec<&str> =
        log.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('[') && !l.starts_with(update::ENDED)).collect();
    let text = lines[lines.len().saturating_sub(4)..].join("\n");
    if text.is_empty() { "dnf failed.".into() } else { text }
}

/// Without `refresh` nothing is downloaded.
async fn updates(refresh: bool) -> Result<Vec<Update>, String> {
    if glib::find_program_in_path("dnf").is_none() {
        return Err("Snowy can only update systems that use dnf, such as Fedora. Use the package manager of this one.".into());
    }
    let launcher = gio::SubprocessLauncher::new(gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_PIPE);
    launcher.setenv("LC_ALL", "C.UTF-8", true);
    let how = if refresh { "--refresh" } else { "--cacheonly" };
    let args = ["dnf", how, "--quiet", "check-upgrade", "--json"].map(std::ffi::OsStr::new);
    let failed = |err: glib::Error| format!("dnf: {}", err.message());
    let process = launcher.spawn(&args).map_err(failed)?;
    let (out, errors) = process.communicate_utf8_future(None).await.map_err(failed)?;
    // 100 says that there are updates.
    if process.has_exited() && [0, 100].contains(&process.exit_status()) {
        return parse(&out.unwrap_or_default());
    }
    let errors = errors.unwrap_or_default();
    Err(if errors.trim().is_empty() { "dnf failed.".into() } else { errors.trim().to_owned() })
}

fn parse(json: &str) -> Result<Vec<Update>, String> {
    if json.trim().is_empty() {
        return Ok(Vec::new());
    }
    let all: serde_json::Value = serde_json::from_str(json).map_err(|err| format!("dnf gave an unexpected answer: {err}"))?;
    let text = |value: &serde_json::Value| value.as_str().unwrap_or_default().to_owned();
    let mut found: Vec<Update> = all["upgrades"]
        .as_array()
        .into_iter()
        .flatten()
        // The epoch before the colon means nothing to a reader.
        .map(|u| Update { name: text(&u["name"]), version: text(&u["evr"]).rsplit(':').next().unwrap_or_default().to_owned() })
        .filter(|u| !u.name.is_empty())
        .collect();
    // The same program for two kinds of processor is one update.
    found.dedup();
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_from_dnf() {
        let log = "Total size\n[  3/575] kernel-0:7.3-1.x86_64  100% |   2.0 MiB/s |  1 MiB |  00m01s\n";
        assert_eq!(progress(log), State { step: Some((3, 575)), now: "kernel-0:7.3-1.x86_64", installing: false, ended: None });
        let log = format!("{log}Running transaction\n[  9/1265] Upgrading a-1 100% | 1 MiB/s\n>>> Running scriptlet\n");
        assert_eq!(progress(&log), State { step: Some((9, 1265)), now: "Upgrading a-1", installing: true, ended: None });
        assert_eq!(progress(&format!("{log}{}0\n", update::ENDED)).ended, Some(0));
        assert_eq!(complaint(&format!("[1/2] x\nNo space left\n{}1\n", update::ENDED)), "No space left");
        assert_eq!(progress(""), State::default());
    }

    #[test]
    fn updates_from_dnf() {
        let json = r#"{"upgrades":[{"name":"a","arch":"x86_64","evr":"1:7.1-2.fc45","repository":"updates"},
            {"name":"a","arch":"i686","evr":"1:7.1-2.fc45","repository":"updates"},{"name":"b","arch":"noarch","evr":"2-1"}]}"#;
        let found = parse(json).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found[0], Update { name: "a".into(), version: "7.1-2.fc45".into() });
        assert_eq!(parse("").unwrap(), []);
        assert!(parse("no").is_err());
    }
}
