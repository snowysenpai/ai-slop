//! Turns process readings into the rows of the Processes, Users and Details pages.

use std::collections::{BTreeMap, HashMap, HashSet};

use gtk::gio;
use gtk::prelude::*;

use crate::fmt;
use crate::grouping::{AppNames, Membership};
use crate::procs::{Proc, Snapshot};
use crate::table::{Cell, Column, Spec};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum View {
    /// Apps (grouped per application) and background processes.
    Groups,
    /// Every process under its parent process.
    Tree,
    /// Every process in one list.
    Flat,
}

impl View {
    pub fn parse(s: &str) -> Self {
        match s {
            "tree" => View::Tree,
            "flat" => View::Flat,
            _ => View::Groups,
        }
    }
}

pub const PROCESS_COLUMNS: &[Column] = &[
    Column::text("name", "Name", 300),
    Column::text("status", "Status", 120),
    Column::heat("cpu", "CPU", 74),
    Column::heat("memory", "Memory", 84),
    Column::heat("disk", "Disk", 80),
    Column::heat("network", "Network", 80),
    Column::num("pid", "PID", 74).hidden(),
    Column::text("user", "User", 100).hidden(),
    Column::text("command", "Command line", 500).hidden(),
];

pub const USER_COLUMNS: &[Column] = &[
    Column::text("name", "User", 300),
    Column::text("status", "Status", 120),
    Column::heat("cpu", "CPU", 74),
    Column::heat("memory", "Memory", 84),
    Column::heat("disk", "Disk", 80),
    Column::heat("network", "Network", 80),
];

pub const DETAIL_COLUMNS: &[Column] = &[
    Column::text("name", "Name", 220),
    Column::num("pid", "PID", 70),
    Column::text("status", "Status", 90),
    Column::text("user", "User name", 100),
    Column::num("cpu", "CPU", 50),
    Column::num("memory", "Memory", 90),
    Column::text("arch", "Architecture", 90),
    Column::num("time", "CPU time", 80).hidden(),
    Column::text("description", "Command line", 400).expand(),
];

/// Shade of a heat-map cell: how many of the limits the value reaches.
fn heat(value: f64, limits: [f64; 4]) -> usize {
    limits.iter().filter(|l| value >= **l).count()
}

const MIB: f64 = 1024.0 * 1024.0;

#[derive(Clone, Copy, Default)]
struct Usage {
    cpu: f64,
    memory: u64,
    disk: Option<f64>,
    net: Option<f64>,
}

impl Usage {
    fn sum<'a>(procs: impl IntoIterator<Item = &'a Proc>) -> Self {
        let add = |a: Option<f64>, b: Option<f64>| match (a, b) {
            (None, None) => None,
            _ => Some(a.unwrap_or(0.0) + b.unwrap_or(0.0)),
        };
        procs.into_iter().fold(Self::default(), |s, p| Self {
            cpu: s.cpu + p.cpu,
            memory: s.memory + p.memory,
            disk: add(s.disk, p.disk),
            net: add(s.net, p.net),
        })
    }

    /// CPU, memory, disk and network. What the kernel hides shows as a dash, never as zero.
    fn cells(&self, mem_total: u64) -> [Cell; 4] {
        let optional = |v: Option<f64>, text: fn(f64) -> String, limits: [f64; 4]| match v {
            Some(v) => Cell { text: text(v), num: v, heat: heat(v, limits) },
            None => Cell { text: "—".into(), num: -1.0, heat: 0 },
        };
        let share = self.memory as f64 * 100.0 / mem_total.max(1) as f64;
        [
            Cell { text: fmt::percent(self.cpu), num: self.cpu, heat: heat(self.cpu, [1.0, 10.0, 25.0, 50.0]) },
            Cell { text: fmt::mb(self.memory), num: self.memory as f64, heat: heat(share, [1.0, 5.0, 10.0, 20.0]) },
            optional(self.disk, fmt::disk_rate, [2.0 * MIB, 20.0 * MIB, 100.0 * MIB, 300.0 * MIB]),
            optional(self.net, fmt::net_rate, [125e3, 1.25e6, 6.25e6, 25e6]),
        ]
    }
}

fn state(c: char) -> &'static str {
    match c {
        'R' => "Running",
        'S' => "Sleeping",
        'D' => "Waiting",
        'T' | 't' => "Suspended",
        'Z' => "Zombie",
        'I' => "Idle",
        _ => "",
    }
}

pub struct Lists {
    names: AppNames,
    generic: gio::Icon,
    system: gio::Icon,
    user: gio::Icon,
}

impl Lists {
    pub fn new() -> Self {
        let icon = |n: &str| gio::ThemedIcon::new(n).upcast();
        Self {
            names: AppNames::default(),
            generic: icon("application-x-executable"),
            system: icon("applications-system"),
            user: icon("avatar-default"),
        }
    }

    fn icon(&mut self, p: &Proc) -> gio::Icon {
        match &p.membership {
            Membership::App(id) => self.names.lookup(id).icon,
            _ if p.id.kernel => self.system.clone(),
            _ => self.generic.clone(),
        }
    }

    pub fn app_name(&mut self, id: &str) -> crate::grouping::AppInfo {
        self.names.lookup(id)
    }

    fn row(&mut self, name: String, icon: gio::Icon, procs: &[&Proc], mem_total: u64) -> Spec {
        let efficient = procs.iter().any(|p| p.efficient);
        // An application counts as suspended only when all of it is.
        let status = if procs.iter().all(|p| matches!(p.state, 'T' | 't')) {
            "Suspended"
        } else if efficient {
            "Efficiency mode"
        } else {
            ""
        };
        let mut cells = vec![Cell::text(name.clone()), Cell::text(status)];
        cells.extend(Usage::sum(procs.iter().copied()).cells(mem_total));
        let mut search = name.to_lowercase();
        if let [p] = procs {
            cells.push(Cell::num(p.pid.to_string(), p.pid as f64));
            cells.push(Cell::text(&p.id.user));
            cells.push(Cell::text(&p.id.command));
            search = format!("{search}\n{}\n{}\n{}", p.id.name.to_lowercase(), p.pid, p.id.command.to_lowercase());
        }
        let units: HashSet<&String> = procs.iter().filter_map(|p| p.unit.as_ref()).collect();
        Spec {
            icon: Some(icon),
            cells,
            pids: procs.iter().map(|p| (p.pid, p.start)).collect(),
            units: units.into_iter().cloned().collect(),
            efficient,
            search,
            ..Spec::default()
        }
    }

    fn process(&mut self, p: &Proc, mem_total: u64) -> Spec {
        let icon = self.icon(p);
        Spec { key: format!("p{}:{}", p.pid, p.start), ..self.row(p.id.name.clone(), icon, &[p], mem_total) }
    }

    pub fn processes(&mut self, snap: &Snapshot, view: View) -> Vec<Spec> {
        let total = snap.system.memory.total;
        match view {
            View::Groups => self.groups(snap),
            View::Flat => snap.procs.iter().map(|p| self.process(p, total)).collect(),
            View::Tree => {
                let known: HashSet<u32> = snap.procs.iter().map(|p| p.pid).collect();
                let mut below: HashMap<u32, Vec<&Proc>> = HashMap::new();
                for p in &snap.procs {
                    let parent = if known.contains(&p.ppid) && p.ppid != p.pid { p.ppid } else { 0 };
                    below.entry(parent).or_default().push(p);
                }
                self.branch(0, &below, total)
            }
        }
    }

    fn branch(&mut self, parent: u32, below: &HashMap<u32, Vec<&Proc>>, total: u64) -> Vec<Spec> {
        let Some(procs) = below.get(&parent) else { return Vec::new() };
        procs
            .iter()
            .map(|p| Spec { children: self.branch(p.pid, below, total), ..self.process(p, total) })
            .collect()
    }

    fn groups(&mut self, snap: &Snapshot) -> Vec<Spec> {
        let total = snap.system.memory.total;
        // By name, because one program may be known to systemd under more than one id.
        let mut apps: BTreeMap<String, (gio::Icon, Vec<&Proc>)> = BTreeMap::new();
        let mut background = Vec::new();
        for p in &snap.procs {
            match &p.membership {
                Membership::App(id) => {
                    let info = self.names.lookup(id);
                    apps.entry(info.name).or_insert_with(|| (info.icon, Vec::new())).1.push(p);
                }
                _ => background.push(p),
            }
        }
        let header = |title: String, rank: u8| Spec {
            key: format!("s{rank}"),
            cells: vec![Cell::text(title)],
            section: true,
            rank,
            ..Spec::default()
        };
        let mut out = vec![
            header(format!("Apps ({})", apps.len()), 0),
            header(format!("Background processes ({})", background.len()), 2),
        ];
        for (app, (icon, procs)) in apps {
            let name = if procs.len() > 1 { format!("{app} ({})", procs.len()) } else { app.clone() };
            let children = if procs.len() > 1 { procs.iter().map(|p| self.process(p, total)).collect() } else { Vec::new() };
            out.push(Spec { key: format!("a{app}"), rank: 1, children, ..self.row(name, icon, &procs, total) });
        }
        out.extend(background.into_iter().map(|p| Spec { rank: 3, ..self.process(p, total) }));
        out
    }

    /// People first, then the accounts system services run under.
    pub fn users(&mut self, snap: &Snapshot) -> Vec<Spec> {
        let total = snap.system.memory.total;
        let mut users: BTreeMap<u32, Vec<&Proc>> = BTreeMap::new();
        for p in &snap.procs {
            users.entry(p.id.uid).or_default().push(p);
        }
        users
            .into_iter()
            .map(|(uid, procs)| {
                let name = &procs[0].id.user;
                let title = format!("{name} ({})", procs.len());
                let children = procs.iter().map(|p| self.process(p, total)).collect();
                let icon = self.user.clone();
                let mut spec = self.row(title, icon, &procs, total);
                spec.cells.truncate(USER_COLUMNS.len());
                spec.cells[1].text.clear();
                // Ending "a user" is what signing out is for.
                Spec { key: format!("u{name}"), rank: !is_person(uid) as u8, children, pids: Vec::new(), units: Vec::new(), ..spec }
            })
            .collect()
    }

    pub fn details(&mut self, snap: &Snapshot, ticks_per_second: u64) -> Vec<Spec> {
        snap.procs
            .iter()
            .map(|p| {
                let secs = p.cpu_ticks / ticks_per_second;
                let cells = vec![
                    Cell::text(&p.id.name),
                    Cell::num(p.pid.to_string(), p.pid as f64),
                    Cell::text(state(p.state)),
                    Cell::text(&p.id.user),
                    Cell::num(format!("{:02.0}", p.cpu), p.cpu),
                    Cell::num(fmt::kb(p.memory), p.memory as f64),
                    Cell::text(p.id.arch),
                    Cell::num(fmt::cpu_time(secs), p.cpu_ticks as f64),
                    Cell::text(&p.id.command),
                ];
                let icon = self.icon(p);
                Spec { cells, ..Spec { key: format!("p{}:{}", p.pid, p.start), ..self.row(p.id.name.clone(), icon, &[p], 0) } }
            })
            .collect()
    }
}

/// Regular accounts start at 1000; 65534 is `nobody`.
pub fn is_person(uid: u32) -> bool {
    (1000..60_000).contains(&uid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_readings_are_not_zero() {
        let [_, _, disk, net] = Usage { net: Some(0.0), ..Usage::default() }.cells(1);
        assert_eq!((disk.text.as_str(), net.text.as_str()), ("—", "0 Mbps"));
        assert!(disk.num < net.num);
    }

    #[test]
    fn heat_counts_limits() {
        assert_eq!([0.0, 1.0, 30.0, 99.0].map(|v| heat(v, [1.0, 10.0, 25.0, 50.0])), [0, 1, 3, 4]);
    }
}
