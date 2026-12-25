//! System: brightness and screens, storage, and what this computer is.

use std::path::PathBuf;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gio, glib, Align};

use super::children;
use crate::dbus;
use crate::glyphs::{DISPLAY, STORAGE, WINDOWS};
use crate::run::command;
use crate::ui::{Ui, View};
use crate::widgets::{self, column, combo, details, icon_button, label, note, Expander, Row};

pub fn build(view: &Rc<View>) {
    view.add(&hero(view));
    children(view);
}

/// The top of Home and System: a small desktop with the name and model of the computer.
pub fn hero(view: &Rc<View>) -> gtk::Box {
    let hero = gtk::Box::builder().spacing(16).css_classes(["hero"]).build();
    hero.append(&widgets::preview(view, 120));
    let texts = gtk::Box::builder().orientation(gtk::Orientation::Vertical).valign(Align::Center).hexpand(true).build();
    let (name, model) = (label("", "device"), label("", ""));
    let rename = gtk::Button::builder().label("Rename").css_classes(["text-link"]).halign(Align::Start).build();
    texts.append(&name);
    texts.append(&model);
    texts.append(&rename);
    hero.append(&texts);
    let (ui, current) = (Rc::downgrade(&view.ui), name.clone());
    rename.connect_clicked(move |_| {
        if let Some(ui) = ui.upgrade() {
            rename_dialog(&ui, &current.label());
        }
    });
    let weak = Rc::downgrade(view);
    view.spawn(async move {
        match device().await {
            Ok(device) => {
                name.set_label(&device.name);
                model.set_label(&device.model);
            }
            Err(err) => show(&weak, &err),
        }
    });
    hero
}

fn show(view: &std::rc::Weak<View>, error: &str) {
    if let Some(view) = view.upgrade() {
        view.show_error(error);
    }
}

#[derive(Debug, Default, PartialEq)]
struct Device {
    name: String,
    model: String,
    system: String,
    kernel: String,
    firmware: String,
}

async fn device() -> Result<Device, String> {
    parse_device(&command(&["hostnamectl", "--json=short", "status"]).await?)
}

fn parse_device(json: &str) -> Result<Device, String> {
    let all: serde_json::Value = serde_json::from_str(json).map_err(|err| format!("hostnamectl gave an unexpected answer: {err}"))?;
    let text = |key: &str| all[key].as_str().unwrap_or_default().to_owned();
    let both = |a: &str, b: &str| format!("{} {}", text(a), text(b)).trim().to_owned();
    Ok(Device {
        name: text("Hostname"),
        model: both("HardwareVendor", "HardwareModel"),
        system: text("OperatingSystemPrettyName"),
        kernel: both("KernelName", "KernelRelease"),
        firmware: text("FirmwareVersion"),
    })
}

/// A name that is also valid on a network.
fn valid_name(name: &str) -> bool {
    (1..=63).contains(&name.len())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        && !name.starts_with('-')
        && !name.ends_with('-')
}

fn rename_dialog(ui: &Rc<Ui>, current: &str) {
    let content = column(8);
    content.append(&label("You can use letters, hyphens and numbers. The new name is used at once; some apps show it after a restart.", ""));
    content.append(&label(&format!("Current PC name: {current}"), "small"));
    let entry = gtk::Entry::builder().text(current).activates_default(true).build();
    let wrong = label("Use 1 to 63 letters a to z, numbers or hyphens, with no hyphen at either end.", "wrong");
    wrong.set_visible(false);
    content.append(&entry);
    content.append(&wrong);
    let weak = Rc::downgrade(ui);
    let field = entry.clone();
    widgets::dialog(&ui.window, "Rename your PC", &content, "Rename", move |_| {
        let name = field.text().trim().to_owned();
        wrong.set_visible(!valid_name(&name));
        let (true, Some(ui)) = (valid_name(&name), weak.upgrade()) else { return false };
        ui.clone().act(async move {
            command(&["hostnamectl", "set-hostname", &name]).await?;
            for page in ["home", "system", "about"] {
                ui.reload(page);
            }
            Ok(())
        });
        true
    });
    entry.grab_focus();
}

/// What GTK knows of the screens, for desktops that tell nothing else.
pub fn monitor_list(view: &Rc<View>) -> gtk::Box {
    let list = column(4);
    let monitors = gtk::prelude::WidgetExt::display(&view.ui.window).monitors();
    let fill = {
        let list = list.downgrade();
        move |monitors: &gio::ListModel| {
            let Some(list) = list.upgrade() else { return };
            widgets::clear(&list);
            list.append(&label("Displays", "heading"));
            for monitor in monitors.iter::<gtk::gdk::Monitor>().flatten() {
                list.append(&screen(&monitor).area);
            }
        }
    };
    fill(&monitors);
    let id = monitors.connect_items_changed(move |monitors, _, _, _| fill(monitors));
    view.on_close(move || monitors.disconnect(id));
    list
}

pub fn built_in(connector: &str) -> bool {
    connector.starts_with("eDP") || connector.starts_with("LVDS")
}

fn screen(monitor: &gtk::gdk::Monitor) -> Row {
    let connector = monitor.connector().unwrap_or_default();
    let name = [monitor.manufacturer(), monitor.model()].into_iter().flatten().filter(|n| !n.is_empty()).collect::<Vec<_>>().join(" ");
    let title = match (built_in(&connector), name.is_empty()) {
        (true, _) => "Built-in display".into(),
        (_, false) => name,
        _ => format!("Display {connector}"),
    };
    let (size, scale) = (monitor.geometry(), monitor.scale());
    let pixels = |length: i32| (f64::from(length) * scale).round();
    let mut about = format!("{} × {}", pixels(size.width()), pixels(size.height()));
    if monitor.refresh_rate() > 0 {
        about += &format!(", {:.0} Hz", f64::from(monitor.refresh_rate()) / 1000.0);
    }
    about += &format!(", scale {:.0}%", scale * 100.0);
    Row::new(Some(DISPLAY), &title, &about).with(&note(&connector, "small")).card()
}

pub struct Backlight {
    path: PathBuf,
    max: f64,
}

impl Backlight {
    pub fn find() -> Option<Self> {
        let path = std::fs::read_dir("/sys/class/backlight").ok()?.flatten().next()?.path();
        let max = std::fs::read_to_string(path.join("max_brightness")).ok()?.trim().parse().ok()?;
        Some(Self { path, max })
    }

    pub fn get(&self) -> f64 {
        let value = std::fs::read_to_string(self.path.join("brightness")).ok().and_then(|v| v.trim().parse::<f64>().ok());
        value.map_or(100.0, |v| v / self.max * 100.0)
    }

    /// The file belongs to root; logind changes it for the user of the running session.
    pub async fn set(&self, percent: f64) -> Result<(), String> {
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        let arguments = ("backlight", &*name, self.raw(percent)).to_variant();
        let (service, session) = ("org.freedesktop.login1", "/org/freedesktop/login1/session/auto");
        dbus::call(service, session, "org.freedesktop.login1.Session", "SetBrightness", Some(arguments)).await.map(drop)
    }

    fn raw(&self, percent: f64) -> u32 {
        (percent / 100.0 * self.max).round().max(1.0) as u32
    }
}

pub fn storage(view: &Rc<View>) {
    let weak = Rc::downgrade(view);
    view.spawn(async move {
        let result = command(&[
            "df", "-l", "-B1", "--output=source,fstype,size,used,avail,target", "-x", "tmpfs", "-x", "devtmpfs", "-x", "efivarfs",
            "-x", "overlay", "-x", "squashfs", "-x", "fuse.portal",
        ])
        .await;
        let Some(view) = weak.upgrade() else { return };
        match result {
            Ok(text) => {
                for disk in parse_disks(&text) {
                    view.add(&disk_card(&view, &disk));
                }
            }
            Err(err) => view.show_error(&err),
        }
    });
}

#[derive(Debug, PartialEq)]
struct Disk {
    source: String,
    kind: String,
    size: u64,
    used: u64,
    free: u64,
    /// Everywhere it is mounted; one btrfs shows up once for each subvolume.
    places: Vec<String>,
}

fn parse_disks(text: &str) -> Vec<Disk> {
    let mut disks: Vec<Disk> = Vec::new();
    for line in text.lines().skip(1) {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let [source, kind, size, used, free, place @ ..] = &fields[..] else { continue };
        let (Ok(size), Ok(used), Ok(free)) = (size.parse(), used.parse(), free.parse()) else { continue };
        let place = place.join(" ");
        match disks.iter_mut().find(|disk| disk.source == *source) {
            Some(disk) => disk.places.push(place),
            None => disks.push(Disk { source: source.to_string(), kind: kind.to_string(), size, used, free, places: vec![place] }),
        }
    }
    disks
}

fn disk_card(view: &View, disk: &Disk) -> gtk::Box {
    let place = disk.places.first().cloned().unwrap_or_default();
    let name = match &*place {
        "/" => "System".to_owned(),
        "/home" => "Home".to_owned(),
        "/boot" => "Boot".to_owned(),
        "/boot/efi" => "Firmware (EFI)".to_owned(),
        other => other.rsplit('/').next().unwrap_or(other).to_owned(),
    };
    let about = format!("{}  |  {}  |  {}", disk.places.join(", "), disk.source, disk.kind);
    let ui = Rc::downgrade(&view.ui);
    let open = icon_button(snowy_ui::glyph::FOLDER, "Open in the file manager", move |_| {
        let uri = gio::File::for_path(&place).uri();
        if let (Err(err), Some(ui)) = (gio::AppInfo::launch_default_for_uri(&uri, gio::AppLaunchContext::NONE), ui.upgrade()) {
            ui.show_error(&format!("Could not open {place}: {}", err.message()));
        }
    });
    let row = Row::new(Some(STORAGE), &name, &about).with(&open);
    let bar = gtk::ProgressBar::builder().fraction(disk.used as f64 / (disk.used + disk.free).max(1) as f64).build();
    let numbers = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    let used = label(&format!("{} used of {}", glib::format_size(disk.used), glib::format_size(disk.size)), "small");
    used.set_hexpand(true);
    numbers.append(&used);
    numbers.append(&label(&format!("{} free", glib::format_size(disk.free)), "small"));
    let usage = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).css_classes(["usage"]).build();
    usage.append(&bar);
    usage.append(&numbers);
    let card = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["card"]).build();
    card.append(&row.area);
    card.append(&usage);
    card
}

pub fn about(view: &Rc<View>) {
    let weak = Rc::downgrade(view);
    view.add(&hero(view));
    view.spawn(async move {
        let device = device().await;
        // Missing on systems without a PCI bus.
        let graphics = command(&["lspci", "-mm"]).await.map(|text| parse_graphics(&text).join("\n")).unwrap_or_default();
        let Some(view) = weak.upgrade() else { return };
        // The top of the page has already shown the error.
        let device = device.unwrap_or_default();
        let read = |path| std::fs::read_to_string(path).unwrap_or_default();
        let memory = parse_memory(&read("/proc/meminfo")).map(|bytes| format!("{} usable", glib::format_size_full(bytes, glib::FormatSizeFlags::IEC_UNITS)));
        let hardware = [
            ("Device name", device.name.clone()),
            ("Model", device.model),
            ("Processor", parse_processor(&read("/proc/cpuinfo"))),
            ("Installed RAM", memory.unwrap_or_default()),
            ("Graphics", graphics),
            ("Firmware", device.firmware),
        ];
        let system = [
            ("Operating system", device.system),
            ("Kernel", device.kernel),
            ("Architecture", std::env::consts::ARCH.into()),
            ("Desktop", format!("Snowy {}", env!("CARGO_PKG_VERSION"))),
        ];
        let expander = Expander::new(Row::new(Some(crate::glyphs::INFO), "Device specifications", ""), true);
        expander.add(&details(&hardware));
        expander.add_to(&view);
        let expander = Expander::new(Row::new(Some(snowy_ui::glyph::SNOWFLAKE), "System specifications", ""), true);
        expander.add(&details(&system));
        expander.add_to(&view);
    });
}

fn parse_processor(text: &str) -> String {
    let model = text.lines().find(|l| l.starts_with("model name")).and_then(|l| l.split_once(": ")).map_or("", |(_, name)| name);
    let threads = text.lines().filter(|l| l.starts_with("processor")).count();
    if model.is_empty() { String::new() } else { format!("{model}, {threads} threads") }
}

/// Bytes of memory in /proc/meminfo.
fn parse_memory(text: &str) -> Option<u64> {
    let line = text.lines().find(|l| l.starts_with("MemTotal:"))?;
    line.split_whitespace().nth(1)?.parse::<u64>().ok().map(|kib| kib * 1024)
}

/// Graphics cards in `lspci -mm`, whose fields stand in quotes: class, vendor, device.
fn parse_graphics(text: &str) -> Vec<String> {
    let cards = text.lines().filter_map(|line| {
        let mut fields = line.split('"').skip(1).step_by(2);
        let (class, vendor, device) = (fields.next()?, fields.next()?, fields.next()?);
        let graphics = ["VGA compatible controller", "3D controller", "Display controller"].contains(&class);
        // The name people know stands in brackets behind the name of the chip.
        let name = device.split_once('[').and_then(|(_, rest)| rest.split_once(']')).map_or(device, |(name, _)| name);
        graphics.then(|| format!("{} {name}", vendor.trim_end_matches(" Corporation")))
    });
    cards.collect()
}

/// What Alt+Tab shows.
pub fn multitasking(view: &Rc<View>) {
    let everywhere = crate::store::flag("alt_tab_everywhere", true);
    let ui = Rc::downgrade(&view.ui);
    let which = combo(&["All displays", "The display I'm using"], Some(usize::from(!everywhere)), move |index| {
        if let Some(ui) = ui.upgrade() {
            ui.save("alt_tab_everywhere", Some((index == 0).into()));
        }
    });
    Row::new(Some(WINDOWS), "Alt + Tab shows windows on", "The display in use is the one with the mouse pointer").with(&which).card().add_to(view);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graphics_cards() {
        let text = "00:02.0 \"VGA compatible controller\" \"Intel Corporation\" \"CometLake-H GT2 [UHD Graphics]\" -r05 \"A\" \"Device 1\"\n\
            00:1f.3 \"Audio device\" \"Intel Corporation\" \"Audio\" \"\" \"\"\n\
            01:00.0 \"3D controller\" \"NVIDIA Corporation\" \"TU117M\" -ra1 \"A\" \"Device 1\"\n";
        assert_eq!(parse_graphics(text), ["Intel UHD Graphics", "NVIDIA TU117M"]);
    }

    #[test]
    fn processor_and_memory() {
        let text = "processor\t: 0\nmodel name\t: Fast CPU\nprocessor\t: 1\nmodel name\t: Fast CPU\n";
        assert_eq!(parse_processor(text), "Fast CPU, 2 threads");
        assert_eq!(parse_memory("MemTotal:       16000000 kB\nMemFree: 1 kB\n"), Some(16_384_000_000));
    }

    #[test]
    fn disks_are_listed_once() {
        let text = "Filesystem Type 1B-blocks Used Avail Mounted on\n/dev/a3 btrfs 100 60 40 /\n/dev/a3 btrfs 100 60 40 /home\n\
            /dev/b1 vfat 10 1 9 /mnt/My disk\n";
        let disks = parse_disks(text);
        assert_eq!(disks.len(), 2);
        assert_eq!(disks[0].places, ["/", "/home"]);
        assert_eq!((&*disks[1].places[0], disks[1].used, disks[1].free), ("/mnt/My disk", 1, 9));
    }

    #[test]
    fn device_and_its_name() {
        let json = r#"{"Hostname":"snowy","HardwareVendor":"MONSTER","HardwareModel":"ABRA","KernelName":"Linux","KernelRelease":"7","PrettyHostname":null}"#;
        let device = parse_device(json).unwrap();
        assert_eq!((&*device.name, &*device.model, &*device.kernel), ("snowy", "MONSTER ABRA", "Linux 7"));
        assert!(parse_device("no").is_err());
        for good in ["snowy", "PC-2", "a"] {
            assert!(valid_name(good), "{good}");
        }
        for bad in ["", "-x", "x-", "a b", "ğ", "a.b", &"a".repeat(64)] {
            assert!(!valid_name(bad), "{bad}");
        }
    }

    #[test]
    fn brightness_never_reaches_zero() {
        let light = Backlight { path: PathBuf::new(), max: 24000.0 };
        assert_eq!((light.raw(100.0), light.raw(50.0), light.raw(0.0)), (24000, 12000, 1));
    }
}
