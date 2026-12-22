//! NVIDIA GPU readings through `nvidia-smi`. Other GPUs are not covered: reading their utilization needs root.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::str::FromStr;

use gtk::{gio, glib};

pub struct Static {
    pub name: String,
    pub driver: String,
    pub location: String,
}

#[derive(Clone)]
pub struct Sample {
    pub utilization: f32,
    pub mem_used_mib: f64,
    pub mem_total_mib: f64,
    pub temperature: Option<f32>,
    pub power_draw: Option<f32>,
    pub power_limit: Option<f32>,
    pub core_clock: Option<u32>,
    pub mem_clock: Option<u32>,
    pub encoder: f32,
    pub decoder: f32,
    pub mem_controller: f32,
}

/// The card's PCI directory in sysfs.
fn device() -> Option<PathBuf> {
    fs::read_dir("/sys/bus/pci/drivers/nvidia").ok()?.flatten().map(|e| e.path()).find(|p| p.join("class").exists())
}

/// Asking a sleeping laptop GPU for its state would wake it up.
fn asleep() -> bool {
    device()
        .and_then(|d| fs::read_to_string(d.join("power/runtime_status")).ok())
        .is_some_and(|s| s.trim() == "suspended")
}

/// Name, driver and location, read without touching the card.
pub fn detect() -> Option<Static> {
    let location = device()?.file_name()?.to_string_lossy().into_owned();
    let info = fs::read_to_string(format!("/proc/driver/nvidia/gpus/{location}/information")).ok()?;
    let name = info.lines().find_map(|l| l.strip_prefix("Model:"))?.trim().to_owned();
    let driver = fs::read_to_string("/sys/module/nvidia/version").unwrap_or_default().trim().to_owned();
    Some(Static { name, driver, location })
}

/// Fields nvidia-smi cannot report come back as `[N/A]`, which simply fails to parse.
fn field<T: FromStr>(s: &str) -> Option<T> {
    s.trim().parse().ok()
}

fn query() -> Option<Sample> {
    let out = Command::new("nvidia-smi")
        .args([
            "--query-gpu=utilization.gpu,memory.used,memory.total,temperature.gpu,\
             power.draw,power.limit,clocks.gr,clocks.mem,\
             utilization.encoder,utilization.decoder,utilization.memory",
            "--format=csv,noheader,nounits",
        ])
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let text = String::from_utf8(out.stdout).ok()?;
    let f: Vec<&str> = text.lines().next()?.split(',').map(str::trim).collect();
    let at = |i: usize| f.get(i).copied().unwrap_or("");
    Some(Sample {
        utilization: field(at(0))?,
        mem_used_mib: field(at(1))?,
        mem_total_mib: field(at(2))?,
        temperature: field(at(3)),
        power_draw: field(at(4)),
        power_limit: field(at(5)),
        core_clock: field(at(6)),
        mem_clock: field(at(7)),
        encoder: field(at(8)).unwrap_or(0.0),
        decoder: field(at(9)).unwrap_or(0.0),
        mem_controller: field(at(10)).unwrap_or(0.0),
    })
}

/// Runs the query off the main thread, so a slow nvidia-smi never stalls the window.
/// `None` means the card is asleep or could not be read.
pub fn poll(on_done: impl FnOnce(Option<Sample>) + 'static) {
    let task = gio::spawn_blocking(|| if asleep() { None } else { query() });
    glib::spawn_future_local(async move {
        on_done(task.await.ok().flatten());
    });
}
