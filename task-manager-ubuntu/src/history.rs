//! App history. Linux keeps no such record, so the app writes its own: every process counts with all the CPU
//! time it has used since it started, network traffic only while Task Manager is open.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::PathBuf;

use gtk::glib;

use crate::fmt;
use crate::grouping::Membership;
use crate::lists::Lists;
use crate::procs::Proc;
use crate::system::read;
use crate::table::{Cell, Column, Spec};

pub const COLUMNS: &[Column] =
    &[Column::text("name", "Name", 260), Column::heat("time", "CPU time", 108), Column::heat("network", "Network", 108)];

#[derive(Default, Clone, Debug, PartialEq)]
struct Entry {
    ticks: u64,
    net: u64,
}

#[derive(Default)]
struct Record {
    since: String,
    boot: String,
    /// Keyed by `app:<desktop id>` or `bin:<process name>`.
    apps: BTreeMap<String, Entry>,
    /// CPU ticks already counted for each running process.
    counted: HashMap<(u32, u64), u64>,
}

impl Record {
    fn parse(text: &str) -> Self {
        let mut r = Self::default();
        for line in text.lines() {
            let f: Vec<&str> = line.split('\t').collect();
            let n = |i: usize| f.get(i).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
            match f.as_slice() {
                ["since", v] => r.since = v.to_string(),
                ["boot", v] => r.boot = v.to_string(),
                ["app", key, _, _] => {
                    r.apps.insert(key.to_string(), Entry { ticks: n(2), net: n(3) });
                }
                ["process", ..] => {
                    r.counted.insert((n(1) as u32, n(2)), n(3));
                }
                _ => {}
            }
        }
        r
    }

    fn write(&self) -> String {
        let mut out = format!("since\t{}\nboot\t{}\n", self.since, self.boot);
        for (key, e) in &self.apps {
            out += &format!("app\t{key}\t{}\t{}\n", e.ticks, e.net);
        }
        for ((pid, start), ticks) in &self.counted {
            out += &format!("process\t{pid}\t{start}\t{ticks}\n");
        }
        out
    }

    fn count(&mut self, key: String, process: (u32, u64), ticks: u64, net: u64) {
        let before = self.counted.insert(process, ticks).unwrap_or(0);
        let entry = self.apps.entry(key).or_default();
        entry.ticks += ticks.saturating_sub(before);
        entry.net += net;
    }
}

pub struct History {
    record: Record,
    path: PathBuf,
}

fn today() -> String {
    glib::DateTime::now_local().and_then(|d| d.format("%Y-%m-%d")).map(|s| s.to_string()).unwrap_or_default()
}

impl History {
    pub fn load() -> Self {
        let path = glib::user_data_dir().join("task-manager-ubuntu").join("history");
        let mut record = Record::parse(&fs::read_to_string(&path).unwrap_or_default());
        let boot = read("/proc/sys/kernel/random/boot_id").unwrap_or_default();
        if record.boot != boot {
            // PIDs and start times begin anew with every boot.
            record.counted.clear();
            record.boot = boot;
        }
        if record.since.is_empty() {
            record.since = today();
        }
        Self { record, path }
    }

    pub fn since(&self) -> &str {
        &self.record.since
    }

    pub fn add(&mut self, procs: &[Proc]) {
        for p in procs {
            let key = match &p.membership {
                Membership::App(id) => format!("app:{id}"),
                _ if p.id.kernel => "bin:Linux kernel".to_owned(),
                _ => format!("bin:{}", p.id.name.replace(['\t', '\n'], " ")),
            };
            self.record.count(key, (p.pid, p.start), p.cpu_ticks, p.net_bytes);
        }
        let alive: std::collections::HashSet<(u32, u64)> = procs.iter().map(|p| (p.pid, p.start)).collect();
        self.record.counted.retain(|k, _| alive.contains(k));
    }

    pub fn save(&self) {
        if let Some(dir) = self.path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        if let Err(e) = fs::write(&self.path, self.record.write()) {
            eprintln!("could not save app history: {e}");
        }
    }

    /// Starts over; what running processes used so far stays uncounted.
    pub fn clear(&mut self) {
        self.record.apps.clear();
        self.record.since = today();
        self.save();
    }

    pub fn rows(&self, lists: &mut Lists, ticks_per_second: u64) -> Vec<Spec> {
        let generic: gtk::gio::Icon = gtk::prelude::Cast::upcast(gtk::gio::ThemedIcon::new("application-x-executable"));
        // One program may have run under several desktop ids; show it once.
        let mut programs: BTreeMap<String, (gtk::gio::Icon, Entry)> = BTreeMap::new();
        for (key, e) in self.record.apps.iter().filter(|(_, e)| e.ticks > 0 || e.net > 0) {
            let (name, icon) = match key.split_once(':') {
                Some(("app", id)) => {
                    let info = lists.app_name(id);
                    (info.name, info.icon)
                }
                _ => (key.trim_start_matches("bin:").to_owned(), generic.clone()),
            };
            let total = &mut programs.entry(name).or_insert_with(|| (icon, Entry::default())).1;
            total.ticks += e.ticks;
            total.net += e.net;
        }
        let shade = |v: f64, limits: [f64; 4]| limits.iter().filter(|l| v >= **l).count();
        programs
            .into_iter()
            .map(|(name, (icon, e))| {
                let secs = e.ticks / ticks_per_second;
                let time = shade(secs as f64, [10.0, 900.0, 3600.0, 14400.0]);
                let net = shade(e.net as f64 / 1048576.0, [0.1, 100.0, 500.0, 2000.0]);
                Spec {
                    key: name.clone(),
                    icon: Some(icon),
                    search: name.to_lowercase(),
                    cells: vec![
                        Cell::text(name),
                        Cell { text: fmt::cpu_time(secs), num: e.ticks as f64, heat: time },
                        Cell { text: fmt::mb(e.net), num: e.net as f64, heat: net },
                    ],
                    ..Spec::default()
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn processes_count_once_across_restarts_of_the_app() {
        let mut r = Record { since: "2026-01-01".into(), boot: "b".into(), ..Record::default() };
        r.count("bin:x".into(), (1, 10), 500, 7);
        r.count("bin:x".into(), (1, 10), 600, 1);
        let mut r = Record::parse(&r.write());
        assert_eq!((r.since.as_str(), r.boot.as_str()), ("2026-01-01", "b"));
        r.count("bin:x".into(), (1, 10), 650, 0);
        // Same PID, another process.
        r.count("bin:x".into(), (1, 99), 5, 0);
        assert_eq!(r.apps["bin:x"], Entry { ticks: 655, net: 8 });
    }
}
