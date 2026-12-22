//! The Sensors page: every temperature, fan, voltage and current the kernel exposes through hwmon.

use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use adw::prelude::*;

/// Some of these values come from the laptop's embedded controller, which also handles the keyboard and is slow to
/// answer, so they are read about every 5 seconds whatever the update speed. Slightly less, so that a timer tick that
/// comes a little early still counts.
const READ_EVERY: Duration = Duration::from_millis(4_800);

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Temperature,
    Fan,
    Voltage,
    Current,
}

impl Kind {
    /// File prefix, divisor to turn the raw reading into the displayed unit, and a default label.
    fn spec(self) -> (&'static str, f64, &'static str) {
        match self {
            Kind::Temperature => ("temp", 1000.0, "Temperature"),
            Kind::Fan => ("fan", 1.0, "Fan"),
            Kind::Voltage => ("in", 1000.0, "Voltage"),
            Kind::Current => ("curr", 1000.0, "Current"),
        }
    }

    fn format(self, value: f64) -> String {
        match self {
            Kind::Temperature => format!("{value:.0} °C"),
            Kind::Fan => format!("{value:.0} RPM"),
            Kind::Voltage => format!("{value:.2} V"),
            Kind::Current => format!("{value:.2} A"),
        }
    }
}

struct Reading {
    input: PathBuf,
    kind: Kind,
    max: Option<f64>,
    crit: Option<f64>,
    value: gtk::Label,
}

pub struct Sensors {
    root: gtk::ScrolledWindow,
    readings: Vec<Reading>,
    read_at: Cell<Option<Instant>>,
}

fn read_number(path: &Path) -> Option<f64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn read_text(path: &Path) -> Option<String> {
    Some(fs::read_to_string(path).ok()?.trim().to_owned()).filter(|s| !s.is_empty())
}

fn chip_title(name: &str) -> String {
    match name {
        "coretemp" => "CPU cores (coretemp)".into(),
        "nvme" => "NVMe SSD".into(),
        "acpitz" => "ACPI thermal zones".into(),
        "pch_cometlake" => "Chipset".into(),
        "monster_abra" => "Monster Abra (fans and temperatures)".into(),
        "BAT0" | "BAT1" => "Battery".into(),
        n if n.starts_with("iwlwifi") => "Wi-Fi adapter".into(),
        n => n.to_owned(),
    }
}

impl Sensors {
    pub fn new() -> Self {
        let page = gtk::Box::new(gtk::Orientation::Vertical, 18);
        page.set_margin_top(18);
        page.set_margin_bottom(18);
        page.set_margin_start(16);
        page.set_margin_end(16);

        let mut readings = Vec::new();
        let mut chips: Vec<PathBuf> = fs::read_dir("/sys/class/hwmon")
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .collect();
        chips.sort();

        for chip in chips {
            let name = read_text(&chip.join("name")).unwrap_or_else(|| "hwmon".into());
            let group = adw::PreferencesGroup::builder().title(chip_title(&name)).build();
            let mut any = false;

            for kind in [Kind::Temperature, Kind::Fan, Kind::Voltage, Kind::Current] {
                let (prefix, divisor, default_label) = kind.spec();
                for n in 1..=32 {
                    let input = chip.join(format!("{prefix}{n}_input"));
                    if !input.exists() {
                        continue;
                    }
                    let label = read_text(&chip.join(format!("{prefix}{n}_label")))
                        .unwrap_or_else(|| format!("{default_label} {n}"));
                    let limit = |suffix: &str| read_number(&chip.join(format!("{prefix}{n}_{suffix}"))).map(|v| v / divisor);
                    let (max, crit) = if kind == Kind::Temperature { (limit("max"), limit("crit")) } else { (None, None) };

                    let limits: Vec<String> = [("max", max), ("critical", crit)]
                        .into_iter()
                        .filter_map(|(what, v)| v.map(|v| format!("{what} {}", kind.format(v))))
                        .collect();
                    let row = adw::ActionRow::builder().title(glib_escape(&label)).build();
                    if !limits.is_empty() {
                        row.set_subtitle(&limits.join(" · "));
                    }
                    let value = gtk::Label::builder().css_classes(["title-4"]).build();
                    row.add_suffix(&value);
                    group.add(&row);
                    readings.push(Reading { input, kind, max, crit, value });
                    any = true;
                }
            }
            if any {
                page.append(&group);
            }
        }

        let clamp = adw::Clamp::builder().maximum_size(720).child(&page).build();
        let root = gtk::ScrolledWindow::builder()
            .child(&clamp)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build();
        // Nothing is read until the page is opened.
        Self { root, readings, read_at: Cell::new(None) }
    }

    pub fn widget(&self) -> &gtk::ScrolledWindow {
        &self.root
    }

    /// Refreshes the values, unless they were read less than `READ_EVERY` ago.
    pub fn update(&self) {
        if self.read_at.get().is_some_and(|t| t.elapsed() < READ_EVERY) {
            return;
        }
        self.read_at.set(Some(Instant::now()));
        for r in &self.readings {
            let (_, divisor, _) = r.kind.spec();
            let Some(value) = read_number(&r.input).map(|v| v / divisor) else {
                r.value.set_text("N/A");
                continue;
            };
            r.value.set_text(&r.kind.format(value));

            // Temperatures close to their limits stand out.
            let near = |limit: Option<f64>| limit.is_some_and(|l| value >= l * 0.9);
            r.value.remove_css_class("error");
            r.value.remove_css_class("warning");
            if near(r.crit) {
                r.value.add_css_class("error");
            } else if near(r.max) {
                r.value.add_css_class("warning");
            }
        }
    }
}

fn glib_escape(s: &str) -> String {
    gtk::glib::markup_escape_text(s).to_string()
}
