//! Services: systemd's system services, read and controlled through `systemctl` (polkit asks for the password).

use std::collections::BTreeMap;
use std::process::Command;

use gtk::prelude::*;
use gtk::{gio, glib};

use crate::table::{Cell, Column, Spec};

pub const COLUMNS: &[Column] = &[
    Column::text("name", "Name", 260),
    Column::num("pid", "PID", 70),
    Column::text("description", "Description", 400).expand(),
    Column::text("status", "Status", 90),
    Column::text("group", "Group", 140),
];

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Service {
    pub name: String,
    pub pid: u32,
    pub description: String,
    pub status: &'static str,
    pub group: String,
}

/// Runs a command off the main thread; the error is what it printed.
pub fn run(command: Vec<String>, on_done: impl FnOnce(Result<String, String>) + 'static) {
    let task = gio::spawn_blocking(move || {
        let out = Command::new(&command[0]).args(&command[1..]).env("LC_ALL", "C").output().map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            let text = String::from_utf8_lossy(&out.stderr).trim().to_owned();
            Err(if text.is_empty() { format!("{} failed ({})", command[0], out.status) } else { text })
        }
    });
    glib::spawn_future_local(async move {
        on_done(task.await.unwrap_or_else(|_| Err("the command could not be run".into())));
    });
}

fn parse_loaded(text: &str) -> BTreeMap<String, Service> {
    text.split("\n\n")
        .filter_map(|block| {
            let get = |key: &str| {
                block.lines().find_map(|l| l.split_once('=').filter(|(k, _)| *k == key).map(|(_, v)| v)).unwrap_or_default()
            };
            let name = get("Id").strip_suffix(".service")?.to_owned();
            if get("LoadState") == "not-found" {
                return None;
            }
            Some((
                name.clone(),
                Service {
                    name,
                    pid: get("MainPID").parse().unwrap_or(0),
                    description: get("Description").to_owned(),
                    status: match (get("ActiveState"), get("SubState")) {
                        ("active", "exited") => "Completed",
                        ("active" | "reloading", _) => "Running",
                        ("activating", _) => "Starting",
                        ("deactivating", _) => "Stopping",
                        ("failed", _) => "Failed",
                        _ => "Stopped",
                    },
                    group: get("Slice").trim_end_matches(".slice").replace("\\x2d", "-"),
                },
            ))
        })
        .collect()
}

/// Adds installed services systemd has not loaded; templates (`foo@`) cannot run on their own.
fn add_installed(services: &mut BTreeMap<String, Service>, text: &str) {
    for name in text.lines().filter_map(|l| l.split_whitespace().next()?.strip_suffix(".service")) {
        if !name.ends_with('@') {
            services
                .entry(name.to_owned())
                .or_insert_with(|| Service { name: name.to_owned(), status: "Stopped", ..Service::default() });
        }
    }
}

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

/// Names of all installed services, for [`load`]. This takes systemd about a second, so it is asked for only once.
pub fn installed(on_done: impl FnOnce(Result<String, String>) + 'static) {
    run(args(&["systemctl", "list-unit-files", "--type=service", "--no-legend", "--no-pager", "--plain"]), on_done);
}

pub fn load(installed: String, on_done: impl FnOnce(Result<Vec<Service>, String>) + 'static) {
    let show = args(&[
        "systemctl",
        "show",
        "*.service",
        "--all",
        "--property=Id,LoadState,MainPID,Description,ActiveState,SubState,Slice",
    ]);
    run(show, move |shown| {
        on_done(shown.map(|shown| {
            let mut services = parse_loaded(&shown);
            add_installed(&mut services, &installed);
            services.into_values().collect()
        }));
    });
}

pub fn rows(services: &[Service]) -> Vec<Spec> {
    let icon: gio::Icon = gio::ThemedIcon::new("applications-system").upcast();
    services
        .iter()
        .map(|s| Spec {
            key: s.name.clone(),
            icon: Some(icon.clone()),
            search: format!("{}\n{}\n{}", s.name.to_lowercase(), s.description.to_lowercase(), s.pid),
            pids: if s.pid > 0 { vec![(s.pid, 0)] } else { Vec::new() },
            cells: vec![
                Cell::text(&s.name),
                Cell::num(if s.pid > 0 { s.pid.to_string() } else { String::new() }, s.pid as f64),
                Cell::text(&s.description),
                Cell::text(s.status),
                Cell::text(&s.group),
            ],
            ..Spec::default()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loaded_and_installed_services_are_merged() {
        let text = "Id=a.service\nDescription=A = B\nLoadState=loaded\nActiveState=active\nSubState=running\nMainPID=7\nSlice=system.slice\n\n\
                    Id=gone.service\nLoadState=not-found\nActiveState=inactive\nMainPID=0\n";
        let mut s = parse_loaded(text);
        add_installed(&mut s, "a.service enabled enabled\nb.service disabled disabled\nt@.service static -\n");
        assert_eq!(s.keys().collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!((s["a"].pid, s["a"].status, s["a"].description.as_str()), (7, "Running", "A = B"));
        assert_eq!(s["b"].status, "Stopped");
    }
}
