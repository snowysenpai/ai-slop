//! Per-process readings from /proc, taken on a worker thread.

use std::collections::HashMap;
use std::ffi::CStr;
use std::fs;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::Instant;

use crate::grouping::{classify_cgroup, Membership};
use crate::memory::read_pss;
use crate::system::{total_ticks, SystemSample, SystemSampler};

/// What stays the same for the life of a process (until it runs another program).
pub struct Identity {
    comm: String,
    pub name: String,
    pub command: String,
    pub uid: u32,
    pub user: String,
    pub exe: Option<PathBuf>,
    pub arch: &'static str,
    pub kernel: bool,
}

#[derive(Clone)]
pub struct Proc {
    pub pid: u32,
    pub ppid: u32,
    /// Clock ticks after boot; together with the PID this names a process for good.
    pub start: u64,
    pub id: Arc<Identity>,
    pub state: char,
    /// Percent of the whole machine.
    pub cpu: f64,
    /// CPU time since the process started, in clock ticks.
    pub cpu_ticks: u64,
    pub memory: u64,
    /// Bytes per second; `None` when the kernel does not let us see it (other users' processes).
    pub disk: Option<f64>,
    pub net: Option<f64>,
    /// TCP bytes moved since the previous sample.
    pub net_bytes: u64,
    pub membership: Membership,
    /// The systemd user unit of the application, if any.
    pub unit: Option<String>,
    pub efficient: bool,
}

pub struct Snapshot {
    pub system: SystemSample,
    pub procs: Vec<Proc>,
}

struct Previous {
    ticks: u64,
    io: Option<u64>,
    id: Arc<Identity>,
    cgroup: String,
    /// Samples this process has been in.
    seen: u32,
}

/// A PSS reading, which costs the kernel far more than everything else here together.
struct Pss {
    bytes: u64,
    /// Resident pages at the time, to follow small changes without asking again.
    rss_pages: u64,
    at: Instant,
}

impl Pss {
    /// Worth reading again once the process has clearly grown or shrunk, and otherwise about once a minute, since
    /// other processes sharing its pages change it too. The PID spreads those out over time.
    fn stale(&self, pid: u32, rss_pages: u64, now: Instant) -> bool {
        let age = (now - self.at).as_secs();
        let moved = self.rss_pages.abs_diff(rss_pages);
        age >= 45 + u64::from(pid % 30) || (age >= 5 && moved > 256 && moved * 20 > self.rss_pages)
    }

    fn estimate(&self, rss_pages: u64) -> u64 {
        (self.bytes as f64 * rss_pages as f64 / self.rss_pages.max(1) as f64) as u64
    }
}

/// Seconds between looks at the sockets; finding their owners makes `ss` go through every open file.
const NETWORK_EVERY: f64 = 3.0;


#[derive(Default)]
pub struct Sampler {
    system: SystemSampler,
    previous: HashMap<(u32, u64), Previous>,
    pss: HashMap<(u32, u64), Pss>,
    sockets: Option<HashMap<String, u64>>,
    sockets_at: Option<Instant>,
    /// Bytes per second by process, from the last two looks at the sockets.
    net_rates: HashMap<u32, f64>,
    users: HashMap<u32, String>,
    last: Option<Instant>,
    /// `total_ticks` when the processes were last read.
    ticks: u64,
}

struct Stat {
    comm: String,
    state: char,
    ppid: u32,
    ticks: u64,
    start: u64,
    rss_pages: u64,
}

fn parse_stat(text: &str) -> Option<Stat> {
    // The command name may itself contain spaces and parentheses.
    let (open, close) = (text.find('(')?, text.rfind(')')?);
    let f: Vec<&str> = text[close + 1..].split_whitespace().collect();
    let n = |i: usize| f.get(i).and_then(|v| v.parse::<u64>().ok());
    Some(Stat {
        comm: text.get(open + 1..close)?.to_owned(),
        state: f.first()?.chars().next()?,
        ppid: n(1)? as u32,
        ticks: n(11)? + n(12)?,
        start: n(19)?,
        rss_pages: n(21)?,
    })
}

fn read_stats() -> Vec<(u32, Stat)> {
    fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let pid = entry.file_name().to_str()?.parse::<u32>().ok()?;
            let text = fs::read(format!("/proc/{pid}/stat")).ok()?;
            Some((pid, parse_stat(&String::from_utf8_lossy(&text))?))
        })
        .collect()
}

/// Start time of a running process, to make sure a PID still means the process that was on screen.
pub fn start_time(pid: u32) -> Option<u64> {
    parse_stat(&fs::read_to_string(format!("/proc/{pid}/stat")).ok()?).map(|s| s.start)
}

fn parse_io(text: &str) -> Option<u64> {
    let n = |key: &str| text.lines().find_map(|l| l.strip_prefix(key)?.trim().parse::<u64>().ok());
    Some(n("read_bytes:")? + n("write_bytes:")?)
}

/// One TCP socket per line of `ss -tinpOH`: (local and remote address, owning PID, bytes moved).
fn parse_sockets(text: &str) -> Vec<(String, u32, u64)> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let pid = l.split("pid=").nth(1)?.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()?;
            let bytes = |key: &str| f.iter().find_map(|w| w.strip_prefix(key)?.parse::<u64>().ok()).unwrap_or(0);
            Some((format!("{} {}", f.get(3)?, f.get(4)?), pid, bytes("bytes_sent:") + bytes("bytes_received:")))
        })
        .collect()
}

fn user_name(uid: u32) -> String {
    let mut buf = vec![0 as libc::c_char; 4096];
    // SAFETY: getpwuid_r fills `pwd` with pointers into `buf`, which outlives every use below.
    unsafe {
        let mut pwd: libc::passwd = std::mem::zeroed();
        let mut result = std::ptr::null_mut();
        if libc::getpwuid_r(uid, &mut pwd, buf.as_mut_ptr(), buf.len(), &mut result) == 0 && !result.is_null() {
            return CStr::from_ptr(pwd.pw_name).to_string_lossy().into_owned();
        }
    }
    uid.to_string()
}

fn identify(pid: u32, comm: String, users: &mut HashMap<u32, String>) -> Option<Identity> {
    let uid = fs::metadata(format!("/proc/{pid}")).ok()?.uid();
    let raw = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    let raw = String::from_utf8_lossy(&raw);
    let args: Vec<&str> = raw.split('\0').filter(|a| !a.is_empty()).collect();
    // The kernel cuts names at 15 characters; the command line often has the rest.
    let name = args
        .first()
        .and_then(|a| a.split_whitespace().next()?.rsplit('/').next())
        .filter(|full| full.starts_with(&comm))
        .unwrap_or(&comm)
        .to_owned();
    let exe = fs::read_link(format!("/proc/{pid}/exe")).ok();
    let mut elf = [0u8; 5];
    let arch = match fs::File::open(format!("/proc/{pid}/exe")).and_then(|mut f| f.read_exact(&mut elf)) {
        Ok(()) if elf[4] == 1 => "x86",
        Ok(()) if elf[4] == 2 => "x64",
        _ => "",
    };
    Some(Identity {
        name,
        command: args.join(" "),
        uid,
        user: users.entry(uid).or_insert_with(|| user_name(uid)).clone(),
        exe,
        arch,
        kernel: args.is_empty() && uid == 0,
        comm,
    })
}

/// The application's own systemd user unit inside a cgroup path.
fn app_unit(cgroup: &str) -> Option<(&str, &str)> {
    let unit = cgroup.split('/').find(|c| {
        c.starts_with("app-") && (c.ends_with(".scope") || c.ends_with(".service"))
    })?;
    let end = cgroup.find(unit)? + unit.len();
    Some((unit, &cgroup[..end]))
}

/// CPU weight below which an application counts as running in efficiency mode (the default is 100).
const EFFICIENT_BELOW: u32 = 50;

impl Sampler {
    pub fn sample(&mut self) -> Snapshot {
        let system = self.system.sample();
        let now = Instant::now();
        let secs = self.last.map_or(1.0, |l| (now - l).as_secs_f64()).max(0.01);
        self.last = Some(now);
        // SAFETY: plain libc calls without arguments that could be invalid.
        let (page, own_uid) = unsafe { (libc::sysconf(libc::_SC_PAGESIZE) as u64, libc::getuid()) };

        let net = self.network(now);
        // The first sample makes do without PSS, so the window fills at once.
        let first = self.previous.is_empty();
        let mut old_pss = std::mem::take(&mut self.pss);

        let mut weights: HashMap<String, bool> = HashMap::new();
        let mut previous = HashMap::new();
        let mut procs = Vec::new();
        // The machine's clock and those of the processes are read back to back. With slower work in between, such as
        // `ss` on a busy machine, processes would be charged for more time than the machine had.
        let ticks = total_ticks();
        let stats = read_stats();
        let elapsed = ticks.saturating_sub(std::mem::replace(&mut self.ticks, ticks));
        let used = stats.iter().map(|(pid, s)| s.ticks.saturating_sub(self.previous.get(&(*pid, s.start)).map_or(s.ticks, |o| o.ticks)));
        // Reading them still takes a moment, so the sum may come out slightly above the total.
        let whole = elapsed.max(used.sum()).max(1) as f64;

        for (pid, stat) in stats {
            let key = (pid, stat.start);
            let old = self.previous.remove(&key);
            let id = match &old {
                Some(o) if o.id.comm == stat.comm => o.id.clone(),
                _ => match identify(pid, stat.comm, &mut self.users) {
                    Some(id) => Arc::new(id),
                    None => continue,
                },
            };
            let io = fs::read_to_string(format!("/proc/{pid}/io")).ok().and_then(|t| parse_io(&t));
            let old_ticks = old.as_ref().map_or(stat.ticks, |o| o.ticks);
            let old_io = old.as_ref().and_then(|o| o.io).or(io);

            // Applications are moved to their own group right after they start, and hardly ever later.
            let seen = old.as_ref().map_or(0, |o| o.seen.wrapping_add(1));
            let cgroup = match old {
                Some(o) if seen > 3 && seen.wrapping_add(pid) % 10 != 0 => o.cgroup,
                _ => {
                    let text = fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap_or_default();
                    text.lines().find_map(|l| l.strip_prefix("0::")).unwrap_or("/").to_owned()
                }
            };
            let unit = app_unit(&cgroup).filter(|_| id.uid == own_uid);
            let efficient = unit.is_some_and(|(_, path)| {
                *weights.entry(path.to_owned()).or_insert_with(|| {
                    fs::read_to_string(format!("/sys/fs/cgroup{path}/cpu.weight"))
                        .ok()
                        .and_then(|w| w.trim().parse::<u32>().ok())
                        .is_some_and(|w| w < EFFICIENT_BELOW)
                })
            });

            let mut pss = old_pss.remove(&key);
            // Readable only for own processes, exactly like io.
            if !first && io.is_some() && pss.as_ref().is_none_or(|p| p.stale(pid, stat.rss_pages, now)) {
                pss = read_pss(pid).map(|bytes| Pss { bytes, rss_pages: stat.rss_pages, at: now });
            }
            let memory = pss.as_ref().map_or(stat.rss_pages * page, |p| p.estimate(stat.rss_pages));
            if let Some(pss) = pss {
                self.pss.insert(key, pss);
            }

            let net_bytes = net.get(&pid).copied().unwrap_or(0);
            procs.push(Proc {
                pid,
                ppid: stat.ppid,
                start: stat.start,
                state: stat.state,
                cpu: stat.ticks.saturating_sub(old_ticks) as f64 * 100.0 / whole,
                cpu_ticks: stat.ticks,
                memory,
                disk: io.map(|io| io.saturating_sub(old_io.unwrap_or(io)) as f64 / secs),
                net: (id.uid == own_uid || own_uid == 0).then(|| self.net_rates.get(&pid).copied().unwrap_or(0.0)),
                net_bytes,
                membership: classify_cgroup(&cgroup),
                unit: unit.map(|(u, _)| u.to_owned()),
                efficient,
                id: id.clone(),
            });
            previous.insert(key, Previous { ticks: stat.ticks, io, id, cgroup, seen });
        }
        self.previous = previous;
        Snapshot { system, procs }
    }

    /// TCP bytes each process moved since the last look, and nothing between looks. UDP (and so QUIC) has no
    /// per-socket counters.
    fn network(&mut self, now: Instant) -> HashMap<u32, u64> {
        let secs = self.sockets_at.map(|t| (now - t).as_secs_f64());
        // Slightly early is fine, or a timer tick that comes a moment too soon would cost a whole extra second.
        if secs.is_some_and(|s| s < NETWORK_EVERY - 0.2) {
            return HashMap::new();
        }
        self.sockets_at = Some(now);
        let text = Command::new("ss").arg("-tinpOH").output().map(|o| o.stdout).unwrap_or_default();
        let sockets = parse_sockets(&String::from_utf8_lossy(&text));
        let mut out = HashMap::new();
        if let Some(old) = &self.sockets {
            for (key, pid, bytes) in &sockets {
                *out.entry(*pid).or_default() += bytes.saturating_sub(old.get(key).copied().unwrap_or(0));
            }
        }
        self.sockets = Some(sockets.into_iter().map(|(key, _, bytes)| (key, bytes)).collect());
        self.net_rates = out.iter().map(|(pid, bytes)| (*pid, *bytes as f64 / secs.unwrap_or(1.0))).collect();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat_survives_parentheses_in_the_name() {
        let s = parse_stat("42 (a (b) c) S 1 42 42 0 -1 0 0 0 0 0 7 5 0 0 20 0 3 0 9000 1000 250 0").unwrap();
        assert_eq!((s.comm.as_str(), s.state, s.ppid), ("a (b) c", 'S', 1));
        assert_eq!((s.ticks, s.start, s.rss_pages), (12, 9000, 250));
    }

    #[test]
    fn sockets_without_an_owner_are_skipped() {
        let text = "ESTAB 0 0 10.0.0.1:5 1.1.1.1:443 users:((\"brave\",pid=77,fd=4)) cubic bytes_sent:100 bytes_acked:101 bytes_received:50 x\n\
                    ESTAB 0 0 10.0.0.1:6 1.1.1.1:443 cubic bytes_sent:9";
        assert_eq!(parse_sockets(text), vec![("10.0.0.1:5 1.1.1.1:443".to_owned(), 77, 150)]);
    }

    #[test]
    fn unit_path_ends_at_the_application() {
        let path = "/user.slice/user@1000.service/app.slice/app-foo@1.service/sub";
        assert_eq!(app_unit(path), Some(("app-foo@1.service", "/user.slice/user@1000.service/app.slice/app-foo@1.service")));
        assert_eq!(app_unit("/user.slice/app-x.slice/y"), None);
    }

    #[test]
    fn pss_is_read_again_only_when_it_matters() {
        let at = Instant::now();
        let pss = Pss { bytes: 1_000_000, rss_pages: 10_000, at };
        let after = |secs| at + std::time::Duration::from_secs(secs);
        assert!(!pss.stale(0, 10_100, after(10)), "small change");
        assert!(pss.stale(0, 12_000, after(10)), "grew by a fifth");
        assert!(!pss.stale(0, 12_000, after(2)), "too soon");
        assert!(pss.stale(0, 10_000, after(45)) && !pss.stale(29, 10_000, after(45)), "spread out by PID");
        assert_eq!(pss.estimate(11_000), 1_100_000);
    }

    #[test]
    fn processes_never_use_more_than_the_machine() {
        let mut sampler = Sampler::default();
        for _ in 0..3 {
            let sum: f64 = sampler.sample().procs.iter().map(|p| p.cpu).sum();
            assert!(sum <= 100.01, "{sum}");
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }

    #[test]
    fn samples_this_process() {
        let mut sampler = Sampler::default();
        sampler.sample();
        let snap = sampler.sample();
        let me = snap.procs.iter().find(|p| p.pid == std::process::id()).expect("own process is listed");
        assert!(me.memory > 0 && me.disk.is_some());
        assert_eq!(start_time(me.pid), Some(me.start));
    }
}
