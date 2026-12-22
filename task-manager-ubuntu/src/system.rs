//! Machine-wide readings: CPU times, memory, disks and network adapters, straight from /proc and /sys.

use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

pub fn read(path: impl AsRef<Path>) -> Option<String> {
    Some(fs::read_to_string(path).ok()?.trim().to_owned())
}

fn number(path: impl AsRef<Path>) -> Option<u64> {
    read(path)?.parse().ok()
}

fn output(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).env("LC_ALL", "C").output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Properties udev knows about a device, such as its model name.
fn udev(path: &str) -> HashMap<String, String> {
    output("udevadm", &["info", "-q", "property", "-p", path])
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

// ---- CPU ----

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct CpuTimes {
    pub total: u64,
    idle: u64,
    kernel: u64,
}

/// Share of the time spent on anything, and on the kernel alone, in percent.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Load {
    pub total: f64,
    pub kernel: f64,
}

/// The `cpu…` lines of /proc/stat: the whole machine first, then every logical processor.
/// Clock ticks all processors together have counted since boot, idle ones included.
pub fn total_ticks() -> u64 {
    parse_stat(&read("/proc/stat").unwrap_or_default()).first().map_or(0, |t| t.total)
}

fn parse_stat(text: &str) -> Vec<CpuTimes> {
    text.lines()
        .take_while(|l| l.starts_with("cpu"))
        .map(|l| {
            // user nice system idle iowait irq softirq steal; guest time is already part of user.
            let f: Vec<u64> = l.split_whitespace().skip(1).take(8).map(|v| v.parse().unwrap_or(0)).collect();
            let at = |i: usize| f.get(i).copied().unwrap_or(0);
            CpuTimes { total: f.iter().sum(), idle: at(3) + at(4), kernel: at(2) + at(5) + at(6) }
        })
        .collect()
}

fn load(old: CpuTimes, new: CpuTimes) -> Load {
    let total = new.total.saturating_sub(old.total);
    if total == 0 {
        return Load::default();
    }
    let idle = new.idle.saturating_sub(old.idle).min(total);
    let busy = total - idle;
    let kernel = new.kernel.saturating_sub(old.kernel).min(busy);
    let pct = |v: u64| v as f64 * 100.0 / total as f64;
    Load { total: pct(busy), kernel: pct(kernel) }
}

// ---- Memory ----

#[derive(Clone, Default)]
pub struct Memory {
    pub total: u64,
    pub available: u64,
    pub free: u64,
    pub dirty: u64,
    pub committed: u64,
    pub commit_limit: u64,
    pub slab_reclaimable: u64,
    pub slab_fixed: u64,
    pub swap_total: u64,
    pub swap_free: u64,
    /// RAM taken by compressed swap (zram).
    pub compressed: u64,
}

impl Memory {
    pub fn used(&self) -> u64 {
        self.total.saturating_sub(self.available)
    }

    pub fn percent(&self) -> f64 {
        self.used() as f64 * 100.0 / self.total.max(1) as f64
    }
}

fn parse_meminfo(text: &str) -> Memory {
    let map: HashMap<&str, u64> = text
        .lines()
        .filter_map(|l| l.split_once(':'))
        .filter_map(|(k, v)| Some((k, v.split_whitespace().next()?.parse::<u64>().ok()? * 1024)))
        .collect();
    let at = |k: &str| map.get(k).copied().unwrap_or(0);
    Memory {
        total: at("MemTotal"),
        available: at("MemAvailable"),
        free: at("MemFree"),
        dirty: at("Dirty") + at("Writeback"),
        committed: at("Committed_AS"),
        commit_limit: at("CommitLimit"),
        slab_reclaimable: at("SReclaimable"),
        slab_fixed: at("SUnreclaim"),
        swap_total: at("SwapTotal"),
        swap_free: at("SwapFree"),
        compressed: 0,
    }
}

/// RAM the kernel can use.
pub fn mem_total() -> u64 {
    parse_meminfo(&read("/proc/meminfo").unwrap_or_default()).total
}

// ---- Disks ----

#[derive(Clone, Default)]
pub struct Disk {
    pub name: String,
    pub model: String,
    pub kind: String,
    pub capacity: u64,
    pub formatted: u64,
    pub mount: String,
    pub system: bool,
    pub swap: bool,
    /// Percent of the time the disk was busy.
    pub active: f64,
    /// Average milliseconds per request, when there were any.
    pub response: Option<f64>,
    pub read: f64,
    pub write: f64,
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct DiskCounters {
    requests: u64,
    wait_ms: u64,
    read_sectors: u64,
    written_sectors: u64,
    busy_ms: u64,
}

fn parse_diskstats(text: &str) -> HashMap<String, DiskCounters> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let n = |i: usize| f.get(i).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
            Some((
                (*f.get(2)?).to_owned(),
                DiskCounters {
                    requests: n(3) + n(7),
                    wait_ms: n(6) + n(10),
                    read_sectors: n(5),
                    written_sectors: n(9),
                    busy_ms: n(12),
                },
            ))
        })
        .collect()
}

fn apply_disk(disk: &mut Disk, old: DiskCounters, new: DiskCounters, secs: f64) {
    let delta = |a: u64, b: u64| b.saturating_sub(a) as f64;
    disk.active = (delta(old.busy_ms, new.busy_ms) / (secs * 10.0)).min(100.0);
    let requests = delta(old.requests, new.requests);
    disk.response = (requests > 0.0).then(|| delta(old.wait_ms, new.wait_ms) / requests);
    // /proc/diskstats always counts 512-byte sectors.
    disk.read = delta(old.read_sectors, new.read_sectors) * 512.0 / secs;
    disk.write = delta(old.written_sectors, new.written_sectors) * 512.0 / secs;
}

/// The physical disks below a block device, looking through partitions, LVM and encryption.
fn parents(device: &str, out: &mut HashSet<String>) {
    let node = Path::new("/sys/class/block").join(device);
    let slaves: Vec<String> = fs::read_dir(node.join("slaves"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    if !slaves.is_empty() {
        slaves.iter().for_each(|s| parents(s, out));
    } else if node.join("partition").exists() {
        let parent = fs::canonicalize(&node)
            .ok()
            .and_then(|p| Some(p.parent()?.file_name()?.to_string_lossy().into_owned()));
        out.extend(parent);
    } else {
        out.insert(device.to_owned());
    }
}

fn disks_below(source: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    if let Some(name) = fs::canonicalize(source).ok().and_then(|p| Some(p.file_name()?.to_string_lossy().into_owned())) {
        parents(&name, &mut out);
    }
    out
}

fn filesystem_size(mount: &str) -> u64 {
    let Ok(path) = CString::new(mount) else { return 0 };
    // SAFETY: statvfs only writes into the zeroed struct we pass and reads a NUL-terminated path.
    unsafe {
        let mut s: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(path.as_ptr(), &mut s) == 0 {
            s.f_blocks as u64 * s.f_frsize as u64
        } else {
            0
        }
    }
}

fn list_disks() -> Vec<Disk> {
    let mut names: Vec<String> = fs::read_dir("/sys/block")
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !["loop", "zram", "ram", "dm-", "md", "sr", "fd"].iter().any(|p| n.starts_with(p)))
        .collect();
    names.sort();

    let mut mounts: Vec<(String, u64, HashSet<String>)> = Vec::new();
    let mut seen = HashSet::new();
    for line in read("/proc/mounts").unwrap_or_default().lines() {
        let mut f = line.split_whitespace();
        let (Some(source), Some(target)) = (f.next(), f.next()) else { continue };
        // A btrfs volume is mounted once per subvolume; count it once.
        if source.starts_with("/dev/") && seen.insert(source.to_owned()) {
            mounts.push((target.to_owned(), filesystem_size(target), disks_below(source)));
        }
    }
    let swaps = read("/proc/swaps").unwrap_or_default();

    names
        .into_iter()
        .filter_map(|name| {
            let sys = Path::new("/sys/block").join(&name);
            let capacity = number(sys.join("size"))? * 512;
            if capacity == 0 {
                return None;
            }
            let on_disk: Vec<_> = mounts.iter().filter(|(_, _, disks)| disks.contains(&name)).collect();
            let system = on_disk.iter().any(|(m, ..)| m == "/");
            let swap = swaps.lines().skip(1).filter_map(|l| {
                let mut f = l.split_whitespace();
                Some((f.next()?, f.next()?))
            });
            let swap = swap.into_iter().any(|(path, kind)| match kind {
                "partition" => disks_below(path).contains(&name),
                // A swap file lives on some mounted filesystem; in practice that is the system disk.
                _ => system,
            });
            let kind = if name.starts_with("nvme") {
                "SSD (NVMe)"
            } else if fs::canonicalize(&sys).is_ok_and(|p| p.to_string_lossy().contains("/usb")) {
                "Removable (USB)"
            } else if read(sys.join("queue/rotational")).as_deref() == Some("1") {
                "HDD"
            } else {
                "SSD"
            };
            Some(Disk {
                model: read(sys.join("device/model")).unwrap_or_else(|| name.clone()),
                kind: kind.into(),
                capacity,
                formatted: on_disk.iter().map(|(_, size, _)| size).sum(),
                mount: on_disk.iter().map(|(m, ..)| m.clone()).min_by_key(String::len).unwrap_or_default(),
                system,
                swap,
                name,
                ..Disk::default()
            })
        })
        .collect()
}

// ---- Network ----

#[derive(Clone, Default)]
pub struct Net {
    pub name: String,
    pub model: String,
    pub wireless: bool,
    pub up: bool,
    /// Link speed in bytes per second, when the driver reports one.
    pub speed: Option<f64>,
    pub connection: String,
    pub ipv4: String,
    pub ipv6: String,
    pub send: f64,
    pub receive: f64,
}

/// First address of a family from `ip -o addr` output.
fn address(text: &str, family: &str) -> String {
    text.lines()
        .find_map(|l| {
            let mut f = l.split_whitespace().skip_while(|w| *w != family);
            f.next()?;
            Some(f.next()?.split('/').next()?.to_owned())
        })
        .unwrap_or_default()
}

/// Adapters backed by real hardware; tunnels and virtual bridges would count the same traffic twice.
fn list_nets(models: &mut HashMap<String, String>) -> Vec<Net> {
    let connections = output("nmcli", &["-t", "-f", "DEVICE,NAME", "connection", "show", "--active"]).unwrap_or_default();
    let mut names: Vec<String> = fs::read_dir("/sys/class/net")
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join("device").exists())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
        .into_iter()
        .map(|name| {
            let sys = Path::new("/sys/class/net").join(&name);
            let model = models
                .entry(name.clone())
                .or_insert_with(|| {
                    let p = udev(&format!("/sys/class/net/{name}"));
                    let get = |k: &str| p.get(k).cloned().unwrap_or_default();
                    format!("{} {}", get("ID_VENDOR_FROM_DATABASE"), get("ID_MODEL_FROM_DATABASE")).trim().to_owned()
                })
                .clone();
            let ip = output("ip", &["-o", "addr", "show", "dev", &name]).unwrap_or_default();
            Net {
                model: if model.is_empty() { name.clone() } else { model },
                wireless: sys.join("wireless").exists(),
                up: read(sys.join("operstate")).as_deref() == Some("up"),
                speed: number(sys.join("speed")).map(|mbit| mbit as f64 * 1e6 / 8.0),
                connection: connections
                    .lines()
                    .find_map(|l| l.strip_prefix(&format!("{name}:")))
                    .unwrap_or_default()
                    .to_owned(),
                ipv4: address(&ip, "inet"),
                ipv6: address(&ip, "inet6"),
                name,
                ..Net::default()
            }
        })
        .collect()
}

// ---- Fixed facts ----

/// Things that do not change while the machine runs.
#[derive(Default)]
pub struct Hardware {
    pub cpu: String,
    pub sockets: usize,
    pub cores: usize,
    pub logical: usize,
    pub base_mhz: Option<f64>,
    pub virtualization: bool,
    pub caches: Vec<(u32, u64)>,
    pub installed: u64,
    pub mem_modules: usize,
    pub mem_speed: String,
    pub mem_form: String,
}

impl Hardware {
    pub fn detect() -> Self {
        let info = read("/proc/cpuinfo").unwrap_or_default();
        let field = |key: &str| -> Vec<&str> {
            info.lines()
                .filter_map(|l| l.split_once(':'))
                .filter(|(k, _)| k.trim() == key)
                .map(|(_, v)| v.trim())
                .collect()
        };
        let packages = field("physical id");
        let cores: HashSet<(&str, &str)> = packages.iter().copied().zip(field("core id")).collect();
        let logical = field("processor").len().max(1);

        let mut seen = HashSet::new();
        let mut caches: std::collections::BTreeMap<u32, u64> = Default::default();
        for cpu in 0..logical {
            for index in 0..8 {
                let dir = format!("/sys/devices/system/cpu/cpu{cpu}/cache/index{index}");
                let Some(level) = number(format!("{dir}/level")) else { break };
                let kind = read(format!("{dir}/type")).unwrap_or_default();
                let shared = read(format!("{dir}/shared_cpu_list")).unwrap_or_default();
                if seen.insert((level, kind, shared)) {
                    let kib = read(format!("{dir}/size")).and_then(|s| s.trim_end_matches('K').parse::<u64>().ok());
                    *caches.entry(level as u32).or_default() += kib.unwrap_or(0) * 1024;
                }
            }
        }

        let dmi = udev("/sys/class/dmi/id");
        let modules: Vec<usize> = (0..32)
            .filter(|i| dmi.get(&format!("MEMORY_DEVICE_{i}_SIZE")).is_some_and(|s| s != "0"))
            .collect();
        let module = |key: &str| {
            modules.first().and_then(|i| dmi.get(&format!("MEMORY_DEVICE_{i}_{key}"))).cloned().unwrap_or_default()
        };
        let speed = Some(module("CONFIGURED_SPEED_MTS")).filter(|s| !s.is_empty()).unwrap_or_else(|| module("SPEED_MTS"));

        Self {
            cpu: field("model name").first().map(|s| s.to_string()).unwrap_or_default(),
            sockets: packages.iter().collect::<HashSet<_>>().len().max(1),
            cores: if cores.is_empty() { logical } else { cores.len() },
            logical,
            base_mhz: number("/sys/devices/system/cpu/cpu0/cpufreq/base_frequency").map(|khz| khz as f64 / 1000.0),
            virtualization: field("flags")
                .first()
                .is_some_and(|f| f.split_whitespace().any(|w| w == "vmx" || w == "svm")),
            caches: caches.into_iter().collect(),
            installed: modules
                .iter()
                .filter_map(|i| dmi.get(&format!("MEMORY_DEVICE_{i}_SIZE"))?.parse::<u64>().ok())
                .sum(),
            mem_modules: modules.len(),
            mem_speed: if speed.is_empty() { speed } else { format!("{speed} MT/s") },
            mem_form: format!("{} {}", module("TYPE"), module("FORM_FACTOR")).trim().to_owned(),
        }
    }
}

// ---- Sampling ----

#[derive(Clone, Default)]
pub struct SystemSample {
    pub cpu: Load,
    pub cores: Vec<Load>,
    pub mhz: f64,
    pub threads: u64,
    pub handles: u64,
    pub uptime: u64,
    pub memory: Memory,
    pub disks: Vec<Disk>,
    pub nets: Vec<Net>,
}

#[derive(Default)]
pub struct SystemSampler {
    cpu: Vec<CpuTimes>,
    disks: Vec<Disk>,
    nets: Vec<Net>,
    disk_counters: HashMap<String, DiskCounters>,
    net_counters: HashMap<String, (u64, u64)>,
    models: HashMap<String, String>,
    last: Option<Instant>,
    details_at: Option<Instant>,
}

impl SystemSampler {
    pub fn sample(&mut self) -> SystemSample {
        let now = Instant::now();
        let secs = self.last.map_or(1.0, |l| (now - l).as_secs_f64()).max(0.01);
        let first = self.last.replace(now).is_none();

        let times = parse_stat(&read("/proc/stat").unwrap_or_default());
        let old = std::mem::replace(&mut self.cpu, times.clone());
        let loads: Vec<Load> = times
            .iter()
            .enumerate()
            .map(|(i, t)| old.get(i).map_or_else(Load::default, |o| load(*o, *t)))
            .collect();

        // Mounts, addresses and link state rarely change and cost a few process launches.
        if self.details_at.is_none_or(|t| (now - t).as_secs() >= 10) {
            self.details_at = Some(now);
            self.disks = list_disks();
            self.nets = list_nets(&mut self.models);
        }

        let counters = parse_diskstats(&read("/proc/diskstats").unwrap_or_default());
        for disk in &mut self.disks {
            if let (Some(o), Some(n)) = (self.disk_counters.get(&disk.name), counters.get(&disk.name)) {
                apply_disk(disk, *o, *n, secs);
            }
        }
        self.disk_counters = counters;

        for net in &mut self.nets {
            let stat = |f: &str| number(format!("/sys/class/net/{}/statistics/{f}", net.name)).unwrap_or(0);
            let new = (stat("tx_bytes"), stat("rx_bytes"));
            let old = self.net_counters.insert(net.name.clone(), new);
            if let Some(old) = old.filter(|_| !first) {
                net.send = new.0.saturating_sub(old.0) as f64 / secs;
                net.receive = new.1.saturating_sub(old.1) as f64 / secs;
            }
        }

        let mhz: Vec<f64> = read("/proc/cpuinfo")
            .unwrap_or_default()
            .lines()
            .filter(|l| l.starts_with("cpu MHz"))
            .filter_map(|l| l.split_once(':')?.1.trim().parse().ok())
            .collect();
        let mut memory = parse_meminfo(&read("/proc/meminfo").unwrap_or_default());
        memory.compressed = fs::read_dir("/sys/block")
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("zram"))
            .filter_map(|e| read(e.path().join("mm_stat"))?.split_whitespace().nth(2)?.parse::<u64>().ok())
            .sum();

        SystemSample {
            cpu: loads.first().copied().unwrap_or_default(),
            cores: loads.into_iter().skip(1).collect(),
            mhz: mhz.iter().sum::<f64>() / mhz.len().max(1) as f64,
            // "running/total" scheduling entities, i.e. threads.
            threads: read("/proc/loadavg")
                .and_then(|l| l.split_whitespace().nth(3)?.split_once('/')?.1.parse().ok())
                .unwrap_or(0),
            handles: read("/proc/sys/fs/file-nr").and_then(|l| l.split_whitespace().next()?.parse().ok()).unwrap_or(0),
            uptime: read("/proc/uptime").and_then(|l| l.split('.').next()?.parse().ok()).unwrap_or(0),
            memory,
            disks: self.disks.clone(),
            nets: self.nets.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_load_splits_out_kernel_time() {
        let a = parse_stat("cpu  100 0 50 800 50 0 0 0 0 0\ncpu0 100 0 50 800 50 0 0 0 0 0\nintr 1\n");
        let b = parse_stat("cpu  130 0 60 850 50 5 5 0 0 0\ncpu0 100 0 50 900 50 0 0 0 0 0\nintr 1\n");
        assert_eq!(a.len(), 2);
        // 100 ticks passed: 50 idle, 30 user, 20 kernel (system + irq + softirq).
        assert_eq!(load(a[0], b[0]), Load { total: 50.0, kernel: 20.0 });
        assert_eq!(load(a[1], b[1]), Load::default());
        assert_eq!(load(b[0], b[0]), Load::default());
    }

    #[test]
    fn disk_counters_become_rates() {
        let a = parse_diskstats(" 259 0 nvme0n1 100 0 2000 50 10 0 400 30 0 1000 80 0 0 0 0 0 0");
        let b = parse_diskstats(" 259 0 nvme0n1 110 0 4048 80 20 0 2448 50 0 1500 130 0 0 0 0 0 0");
        let mut d = Disk::default();
        apply_disk(&mut d, a["nvme0n1"], b["nvme0n1"], 2.0);
        assert_eq!((d.active, d.response), (25.0, Some(2.5)));
        assert_eq!((d.read, d.write), (524_288.0, 524_288.0));
        apply_disk(&mut d, b["nvme0n1"], b["nvme0n1"], 1.0);
        assert_eq!((d.active, d.response), (0.0, None));
    }

    #[test]
    fn addresses_by_family() {
        let text = "3: wlo1    inet 192.168.0.2/24 brd 1.1.1.1 scope global\n3: wlo1    inet6 fe80::1/64 scope link";
        assert_eq!(address(text, "inet"), "192.168.0.2");
        assert_eq!(address(text, "inet6"), "fe80::1");
        assert_eq!(address("", "inet"), "");
    }

    #[test]
    fn meminfo_used_excludes_cache() {
        let m = parse_meminfo("MemTotal: 1000 kB\nMemFree: 100 kB\nMemAvailable: 600 kB\n");
        assert_eq!((m.used(), m.percent()), (400 * 1024, 40.0));
    }
}
