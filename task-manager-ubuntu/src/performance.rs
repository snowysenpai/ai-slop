//! The Performance page: a list of resources on the left, graphs and figures for the selected one on the right.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, gio};

use crate::fmt;
use crate::gpu;
use crate::graph::{self, History, SPAN};
use crate::system::{Disk, Hardware, Memory, Net, SystemSample};

/// How many refreshes in a row may repeat a GPU reading while the page is hidden.
const GPU_REUSE: u32 = 4;

const MIB: f64 = 1024.0 * 1024.0;

fn label(text: &str, class: &str) -> gtk::Label {
    gtk::Label::builder().label(text).xalign(0.0).css_classes([class]).build()
}

/// Text on both ends of one line, as above and below every graph.
fn ends(left: &gtk::Label, right: &gtk::Label) -> gtk::Box {
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    left.set_hexpand(true);
    line.append(left);
    line.append(right);
    line
}

/// Named figures: large ones in rows on the left, a small table of facts on the right.
struct Figures {
    root: gtk::Box,
    values: HashMap<&'static str, gtk::Label>,
}

impl Figures {
    /// A large figure is `(name, extra CSS classes)`.
    fn new(large: &[&[(&'static str, &[&str])]], facts: &[&'static str]) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 24);
        root.set_margin_top(10);
        let mut values = HashMap::new();
        let left = gtk::Box::new(gtk::Orientation::Vertical, 6);
        for row in large {
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 20);
            for (name, classes) in *row {
                let stat = gtk::Box::new(gtk::Orientation::Vertical, 0);
                stat.set_css_classes(classes);
                stat.append(&label(name, "tm-statname"));
                let value = label("", "tm-statvalue");
                stat.append(&value);
                line.append(&stat);
                values.insert(*name, value);
            }
            left.append(&line);
        }
        let right = gtk::Grid::builder().column_spacing(14).row_spacing(2).valign(gtk::Align::Start).build();
        for (i, name) in facts.iter().enumerate() {
            right.attach(&label(&format!("{name}:"), "tm-statname"), 0, i as i32, 1, 1);
            let value = label("", "tm-statname");
            value.set_selectable(true);
            value.set_can_focus(false);
            right.attach(&value, 1, i as i32, 1, 1);
            values.insert(*name, value);
        }
        root.append(&left);
        root.append(&right);
        Self { root, values }
    }

    fn set(&self, name: &str, value: impl AsRef<str>) {
        let value = value.as_ref();
        self.values[name].set_text(if value.is_empty() { "N/A" } else { value });
    }
}

/// A resource's row in the list and its page.
struct Resource {
    row: gtk::ListBoxRow,
    subtitle: gtk::Label,
    page: gtk::Box,
}

struct DiskUi {
    resource: Resource,
    active: History,
    transfer: History,
    transfer_max: gtk::Label,
    figures: Figures,
}

struct NetUi {
    resource: Resource,
    throughput: History,
    max: gtk::Label,
    figures: Figures,
}

struct GpuUi {
    resource: Resource,
    engines: [(History, gtk::Label); 4],
    memory: History,
    memory_max: gtk::Label,
    figures: Figures,
    busy: Cell<bool>,
    /// The last reading and how many refreshes ago it was taken.
    last: RefCell<Option<gpu::Sample>>,
    age: Cell<u32>,
}

pub struct Performance {
    pub root: gtk::Box,
    list: gtk::ListBox,
    stack: gtk::Stack,
    /// Labels that spell out how much time the graphs cover.
    spans: Rc<RefCell<Vec<gtk::Label>>>,
    span_text: RefCell<String>,

    cpu: Resource,
    cpu_total: History,
    cpu_cores: Vec<History>,
    cpu_stack: gtk::Stack,
    cpu_title: gtk::Label,
    cpu_figures: Figures,
    cpu_popover: gtk::PopoverMenu,

    memory: Resource,
    memory_use: History,
    memory_bar: gtk::DrawingArea,
    memory_parts: Rc<RefCell<Memory>>,
    memory_figures: Figures,

    disks: RefCell<HashMap<String, DiskUi>>,
    nets: RefCell<HashMap<String, NetUi>>,
    gpu: Option<GpuUi>,
}

/// Menu entries for the CPU graphs, shared by the graph's context menu and the page's "…" menu.
pub fn cpu_menu() -> gio::Menu {
    let menu = gio::Menu::new();
    let mode = gio::Menu::new();
    for (text, target) in [("Overall utilization", "overall"), ("Logical processors", "logical")] {
        let item = gio::MenuItem::new(Some(text), None);
        item.set_action_and_target_value(Some("win.cpu-graph"), Some(&target.to_variant()));
        mode.append_item(&item);
    }
    menu.append_section(Some("Change CPU graph to"), &mode);
    let kernel = gio::Menu::new();
    kernel.append(Some("Show kernel times"), Some("win.kernel-times"));
    menu.append_section(None, &kernel);
    menu
}

impl Performance {
    pub fn new(hw: &Hardware, gpu: Option<gpu::Static>) -> Self {
        let list = gtk::ListBox::builder().css_classes(["tm-resources"]).width_request(212).build();
        let stack = gtk::Stack::builder().hexpand(true).build();
        let spans: Rc<RefCell<Vec<gtk::Label>>> = Rc::default();
        list.connect_row_selected({
            let stack = stack.clone();
            move |_, row| {
                if let Some(row) = row {
                    stack.set_visible_child_name(&row.widget_name());
                }
            }
        });
        // Keep the list in a fixed order although disks and adapters turn up later.
        list.set_sort_func(|a, b| a.widget_name().cmp(&b.widget_name()).into());

        let resource = |key: &str, title: &str, model: &str, history: &History| {
            add_resource(&list, &stack, key, title, title, model, history)
        };
        let span = |spans: &Rc<RefCell<Vec<gtk::Label>>>| {
            let l = label("", "tm-axis");
            spans.borrow_mut().push(l.clone());
            ends(&l, &label("0", "tm-axis"))
        };

        // CPU
        let cpu_total = History::fixed(100.0, graph::CPU);
        let cpu_cores: Vec<History> = (0..hw.logical).map(|_| History::fixed(100.0, graph::CPU)).collect();
        let cpu = resource("0", "CPU", &hw.cpu, &cpu_total);
        let cpu_title = label("% Utilization", "tm-axis");
        cpu.page.append(&ends(&cpu_title, &label("100%", "tm-axis")));
        let overall = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let area = cpu_total.graph(10);
        area.set_vexpand(true);
        overall.append(&area);
        overall.append(&span(&spans));
        // As many columns as rows or up to twice as many: 2×2, 4×2, 4×3, 4×4, 8×4…
        let columns = (1..=hw.logical).find(|c| c.is_power_of_two() && c * c >= hw.logical).unwrap_or(1).max(1);
        let grid = gtk::Grid::builder()
            .column_spacing(4)
            .row_spacing(4)
            .column_homogeneous(true)
            .row_homogeneous(true)
            .vexpand(true)
            .margin_bottom(16)
            .build();
        for (i, core) in cpu_cores.iter().enumerate() {
            let area = core.graph(10);
            area.set_vexpand(true);
            area.set_tooltip_text(Some(&format!("CPU {i}")));
            grid.attach(&area, (i % columns) as i32, (i / columns) as i32, 1, 1);
        }
        let cpu_stack = gtk::Stack::builder().vexpand(true).height_request(160).build();
        cpu_stack.add_named(&overall, Some("overall"));
        cpu_stack.add_named(&grid, Some("logical"));
        cpu.page.append(&cpu_stack);

        let cpu_popover = gtk::PopoverMenu::from_model(Some(&cpu_menu()));
        cpu_popover.set_has_arrow(false);
        cpu_popover.set_halign(gtk::Align::Start);
        cpu_popover.set_parent(&cpu_stack);
        let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
        click.connect_pressed({
            let popover = cpu_popover.clone();
            move |_, _, x, y| {
                popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
                popover.popup();
            }
        });
        cpu_stack.add_controller(click);

        let cpu_figures = Figures::new(
            &[
                &[("Utilization", &[]), ("Speed", &[])],
                &[("Processes", &[]), ("Threads", &[]), ("Handles", &[])],
                &[("Up time", &[])],
            ],
            &["Base speed", "Sockets", "Cores", "Logical processors", "Virtualization", "L1 cache", "L2 cache", "L3 cache"],
        );
        cpu_figures.set("Base speed", hw.base_mhz.map(|m| format!("{:.2} GHz", m / 1000.0)).unwrap_or_default());
        cpu_figures.set("Sockets", hw.sockets.to_string());
        cpu_figures.set("Cores", hw.cores.to_string());
        cpu_figures.set("Logical processors", hw.logical.to_string());
        cpu_figures.set("Virtualization", if hw.virtualization { "Enabled" } else { "Not available" });
        for (level, name) in [(1, "L1 cache"), (2, "L2 cache"), (3, "L3 cache")] {
            let size = hw.caches.iter().find(|(l, _)| *l == level).map(|(_, s)| fmt::size(*s));
            cpu_figures.set(name, size.unwrap_or_default());
        }
        cpu.page.append(&cpu_figures.root);

        // Memory
        let memory_use = History::fixed(100.0, graph::MEMORY);
        let installed = if hw.installed > 0 { fmt::size(hw.installed) } else { String::new() };
        let memory = resource("1", "Memory", &installed, &memory_use);
        let usable = label("", "tm-axis");
        memory.page.append(&ends(&label("Memory usage", "tm-axis"), &usable));
        let area = memory_use.graph(10);
        area.set_vexpand(true);
        area.set_height_request(120);
        memory.page.append(&area);
        memory.page.append(&span(&spans));
        memory.page.append(&label("Memory composition", "tm-axis"));
        let memory_parts: Rc<RefCell<Memory>> = Rc::default();
        let memory_bar = gtk::DrawingArea::builder().content_height(52).margin_top(4).has_tooltip(true).build();
        memory_bar.set_draw_func({
            let parts = memory_parts.clone();
            move |_, cr, w, h| draw_composition(cr, w as f64, h as f64, &parts.borrow())
        });
        memory_bar.connect_query_tooltip({
            let parts = memory_parts.clone();
            move |bar, x, _, _, tooltip| {
                let m = parts.borrow();
                let at = x as f64 / bar.width().max(1) as f64;
                let mut end = 0.0;
                for (name, share, bytes) in composition(&m) {
                    end += share;
                    if at <= end {
                        tooltip.set_text(Some(&format!("{name}: {}", fmt::size(bytes))));
                        return true;
                    }
                }
                false
            }
        });
        memory.page.append(&memory_bar);
        let memory_figures = Figures::new(
            &[
                &[("In use (Compressed)", &[]), ("Available", &[])],
                &[("Committed", &[]), ("Cached", &[])],
                &[("Kernel (reclaimable)", &[]), ("Kernel (fixed)", &[]), ("Swap", &[])],
            ],
            &["Speed", "Modules", "Form factor", "Hardware reserved"],
        );
        memory_figures.set("Speed", &hw.mem_speed);
        memory_figures.set("Modules", if hw.mem_modules > 0 { hw.mem_modules.to_string() } else { String::new() });
        memory_figures.set("Form factor", &hw.mem_form);
        let mem_total = crate::system::mem_total();
        usable.set_text(&fmt::size(mem_total));
        memory_figures.set(
            "Hardware reserved",
            if hw.installed > mem_total { fmt::size(hw.installed - mem_total) } else { String::new() },
        );
        memory.page.append(&memory_figures.root);

        // GPU
        let gpu = gpu.map(|info| {
            let new = || (History::fixed(100.0, graph::GPU), label("0%", "tm-axis"));
            let engines = [new(), new(), new(), new()];
            let resource = resource("4", "GPU 0", &info.name, &engines[0].0);
            let grid = gtk::Grid::builder()
                .column_spacing(8)
                .row_spacing(6)
                .column_homogeneous(true)
                .row_homogeneous(true)
                .vexpand(true)
                .build();
            for (i, ((history, value), name)) in
                engines.iter().zip(["3D", "Video Encode", "Video Decode", "Memory Controller"]).enumerate()
            {
                let cell = gtk::Box::new(gtk::Orientation::Vertical, 0);
                cell.append(&ends(&label(name, "tm-axis"), value));
                let area = history.graph(10);
                area.set_vexpand(true);
                area.set_height_request(60);
                cell.append(&area);
                grid.attach(&cell, (i % 2) as i32, (i / 2) as i32, 1, 1);
            }
            resource.page.append(&grid);
            let memory = History::fixed(100.0, graph::GPU);
            let memory_max = label("", "tm-axis");
            let line = ends(&label("Dedicated GPU memory", "tm-axis"), &memory_max);
            line.set_margin_top(6);
            resource.page.append(&line);
            let area = memory.graph(5);
            area.set_content_height(66);
            resource.page.append(&area);
            resource.page.append(&span(&spans));
            let figures = Figures::new(
                &[
                    &[("Utilization", &[]), ("Dedicated GPU memory", &[])],
                    &[("Temperature", &[]), ("Power", &[])],
                    &[("Core clock", &[]), ("Memory clock", &[])],
                ],
                &["Driver version", "Physical location"],
            );
            figures.set("Driver version", &info.driver);
            figures.set("Physical location", format!("PCI {}", info.location));
            resource.page.append(&figures.root);
            GpuUi { resource, engines, memory, memory_max, figures, busy: Cell::new(false), last: RefCell::default(), age: Cell::new(GPU_REUSE) }
        });

        list.select_row(list.row_at_index(0).as_ref());
        let scroller = gtk::ScrolledWindow::builder().child(&list).hscrollbar_policy(gtk::PolicyType::Never).build();
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        root.append(&scroller);
        root.append(&stack);

        Self {
            root,
            list,
            stack,
            spans,
            span_text: RefCell::default(),
            cpu,
            cpu_total,
            cpu_cores,
            cpu_stack,
            cpu_title,
            cpu_figures,
            cpu_popover,
            memory,
            memory_use,
            memory_bar,
            memory_parts,
            memory_figures,
            disks: RefCell::default(),
            nets: RefCell::default(),
            gpu,
        }
    }

    pub fn drop_menu(&self) {
        self.cpu_popover.unparent();
    }

    /// One sample per `secs` seconds decides how much time a graph covers.
    pub fn set_interval(&self, secs: u32) {
        let total = secs as usize * SPAN;
        let text = if total <= 60 { format!("{total} seconds") } else { format!("{} minutes", total / 60) };
        self.spans.borrow().iter().for_each(|l| l.set_text(&text));
        self.span_text.replace(text);
        self.update_cpu_title();
    }

    pub fn set_cpu_graph(&self, mode: &str) {
        self.cpu_stack.set_visible_child_name(mode);
        self.update_cpu_title();
    }

    pub fn show_kernel_times(&self, show: bool) {
        self.cpu_total.show_second(show);
        self.cpu_cores.iter().for_each(|c| c.show_second(show));
    }

    fn update_cpu_title(&self) {
        self.cpu_title.set_text(&if self.cpu_stack.visible_child_name().as_deref() == Some("logical") {
            format!("% Utilization over {}", self.span_text.borrow())
        } else {
            "% Utilization".to_owned()
        });
    }

    pub fn update(&self, s: &SystemSample, processes: usize) {
        self.cpu_total.push(s.cpu.total, s.cpu.kernel);
        for (history, load) in self.cpu_cores.iter().zip(&s.cores) {
            history.push(load.total, load.kernel);
        }
        let ghz = format!("{:.2} GHz", s.mhz / 1000.0);
        self.cpu.subtitle.set_text(&format!("{:.0}%  {ghz}", s.cpu.total));
        let f = &self.cpu_figures;
        f.set("Utilization", format!("{:.0}%", s.cpu.total));
        f.set("Speed", ghz);
        f.set("Processes", processes.to_string());
        f.set("Threads", s.threads.to_string());
        f.set("Handles", s.handles.to_string());
        f.set("Up time", fmt::uptime(s.uptime));

        let m = &s.memory;
        self.memory_use.push(m.percent(), 0.0);
        self.memory_use.show_second(false);
        self.memory.subtitle.set_text(&format!("{} ({:.0}%)", fmt::size_pair(m.used(), m.total), m.percent()));
        self.memory_parts.replace(m.clone());
        self.memory_bar.queue_draw();
        let f = &self.memory_figures;
        f.set("In use (Compressed)", format!("{} ({})", fmt::size(m.used()), fmt::size(m.compressed)));
        f.set("Available", fmt::size(m.available));
        f.set("Committed", fmt::size_pair(m.committed, m.commit_limit));
        f.set("Cached", fmt::size(m.available.saturating_sub(m.free)));
        f.set("Kernel (reclaimable)", fmt::size(m.slab_reclaimable));
        f.set("Kernel (fixed)", fmt::size(m.slab_fixed));
        f.set("Swap", fmt::size_pair(m.swap_total.saturating_sub(m.swap_free), m.swap_total));

        let mut disks = self.disks.borrow_mut();
        disks.iter().for_each(|(name, ui)| self.set_present(&ui.resource, s.disks.iter().any(|d| &d.name == name)));
        for (i, d) in s.disks.iter().enumerate() {
            if !disks.contains_key(&d.name) {
                disks.insert(d.name.clone(), self.add_disk(i, d));
            }
            disks[&d.name].update(d);
        }
        let mut nets = self.nets.borrow_mut();
        nets.iter().for_each(|(name, ui)| self.set_present(&ui.resource, s.nets.iter().any(|n| &n.name == name && n.up)));
        for n in s.nets.iter().filter(|n| n.up) {
            if !nets.contains_key(&n.name) {
                nets.insert(n.name.clone(), self.add_net(n));
            }
            nets[&n.name].update(n);
        }
    }

    /// Unplugged disks and disconnected adapters leave the list but keep their history.
    fn set_present(&self, resource: &Resource, present: bool) {
        resource.row.set_visible(present);
        if !present && resource.row.is_selected() {
            self.list.select_row(self.list.row_at_index(0).as_ref());
        }
    }

    fn span(&self) -> gtk::Box {
        let l = label(&self.span_text.borrow(), "tm-axis");
        self.spans.borrow_mut().push(l.clone());
        ends(&l, &label("0", "tm-axis"))
    }

    fn add_disk(&self, index: usize, d: &Disk) -> DiskUi {
        let active = History::fixed(100.0, graph::DISK);
        active.show_second(false);
        let title = match d.mount.as_str() {
            "" => format!("Disk {index}"),
            mount => format!("Disk {index} ({mount})"),
        };
        let resource =
            add_resource(&self.list, &self.stack, &format!("2{}", d.name), &title, &title, &d.model, &active);
        let page = &resource.page;
        page.append(&ends(&label("Active time", "tm-axis"), &label("100%", "tm-axis")));
        let area = active.graph(10);
        area.set_vexpand(true);
        area.set_height_request(120);
        page.append(&area);
        page.append(&self.span());
        let transfer = History::scaled(0.1, graph::DISK);
        let transfer_max = label("", "tm-axis");
        page.append(&ends(&label("Disk transfer rate", "tm-axis"), &transfer_max));
        let area = transfer.graph(5);
        area.set_content_height(66);
        page.append(&area);
        page.append(&self.span());
        let figures = Figures::new(
            &[
                &[("Active time", &[]), ("Average response time", &[])],
                &[("Read speed", &["tm-solid", "disk"]), ("Write speed", &["tm-dashed", "disk"])],
            ],
            &["Capacity", "Formatted", "System disk", "Swap", "Type"],
        );
        page.append(&figures.root);
        DiskUi { resource, active, transfer, transfer_max, figures }
    }

    fn add_net(&self, n: &Net) -> NetUi {
        let title = if n.wireless { "Wi-Fi" } else { "Ethernet" };
        let throughput = History::scaled(100e3, graph::NETWORK);
        let resource =
            add_resource(&self.list, &self.stack, &format!("3{}", n.name), title, title, &n.model, &throughput);
        let page = &resource.page;
        let max = label("", "tm-axis");
        page.append(&ends(&label("Throughput", "tm-axis"), &max));
        let area = throughput.graph(10);
        area.set_vexpand(true);
        area.set_height_request(120);
        page.append(&area);
        page.append(&self.span());
        let figures = Figures::new(
            &[&[("Send", &["tm-dashed", "net"])], &[("Receive", &["tm-solid", "net"])]],
            &["Adapter name", "Connection", "Connection type", "Link speed", "IPv4 address", "IPv6 address"],
        );
        page.append(&figures.root);
        NetUi { resource, throughput, max, figures }
    }

    /// Asks for a fresh GPU reading in the background; skipped while the previous one is still running.
    /// While the page is not on screen most refreshes repeat the last reading, as each one starts nvidia-smi.
    pub fn poll_gpu(self: &Rc<Self>, on_screen: bool) {
        let Some(ui) = &self.gpu else { return };
        if !on_screen && ui.age.get() < GPU_REUSE {
            ui.age.set(ui.age.get() + 1);
            let last = ui.last.borrow().clone();
            ui.update(last);
            return;
        }
        if ui.busy.replace(true) {
            return;
        }
        let this = Rc::downgrade(self);
        gpu::poll(move |sample| {
            if let Some(ui) = this.upgrade().as_ref().and_then(|t| t.gpu.as_ref()) {
                ui.last.replace(sample.clone());
                ui.age.set(0);
                ui.update(sample);
                ui.busy.set(false);
            }
        });
    }
}

fn add_resource(
    list: &gtk::ListBox,
    stack: &gtk::Stack,
    key: &str,
    name: &str,
    title: &str,
    model: &str,
    history: &History,
) -> Resource {
    let subtitle = label("", "tm-ressub");
    subtitle.set_ellipsize(gtk::pango::EllipsizeMode::End);
    let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let heading = label(name, "tm-resname");
    heading.set_ellipsize(gtk::pango::EllipsizeMode::End);
    text.append(&heading);
    text.append(&subtitle);
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    content.append(&history.thumbnail());
    content.append(&text);
    let row = gtk::ListBoxRow::builder().child(&content).name(key).build();

    let page = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["tm-perf"]).build();
    let model = label(model, "tm-perfmodel");
    model.set_ellipsize(gtk::pango::EllipsizeMode::End);
    model.set_hexpand(true);
    model.set_xalign(1.0);
    model.set_valign(gtk::Align::End);
    let header = gtk::Box::new(gtk::Orientation::Horizontal, 24);
    header.append(&label(title, "tm-perftitle"));
    header.append(&model);
    page.append(&header);

    let scroller = gtk::ScrolledWindow::builder().child(&page).build();
    stack.add_named(&scroller, Some(key));
    list.append(&row);
    Resource { row, subtitle, page }
}

impl DiskUi {
    fn update(&self, d: &Disk) {
        self.active.push(d.active, 0.0);
        self.transfer.push(d.read / MIB, d.write / MIB);
        self.transfer_max.set_text(&fmt::rate(self.transfer.max() * MIB));
        self.resource.subtitle.set_text(&format!("{}\n{:.0}%", d.kind, d.active));
        let yes = |v: bool| if v { "Yes" } else { "No" };
        let f = &self.figures;
        f.set("Active time", format!("{:.0}%", d.active));
        f.set("Average response time", format!("{:.1} ms", d.response.unwrap_or(0.0)));
        f.set("Read speed", fmt::rate(d.read));
        f.set("Write speed", fmt::rate(d.write));
        f.set("Capacity", fmt::size(d.capacity));
        f.set("Formatted", if d.formatted > 0 { fmt::size(d.formatted) } else { String::new() });
        f.set("System disk", yes(d.system));
        f.set("Swap", yes(d.swap));
        f.set("Type", &d.kind);
    }
}

impl NetUi {
    fn update(&self, n: &Net) {
        self.throughput.push(n.receive * 8.0, n.send * 8.0);
        self.max.set_text(&fmt::bits(self.throughput.max() / 8.0));
        self.resource.subtitle.set_text(&format!("{}\n{}", n.name, fmt::send_receive(n.send, n.receive)));
        let f = &self.figures;
        f.set("Send", fmt::bits(n.send));
        f.set("Receive", fmt::bits(n.receive));
        f.set("Adapter name", &n.name);
        f.set("Connection", &n.connection);
        f.set("Connection type", if n.wireless { "Wi-Fi" } else { "Ethernet" });
        f.set("Link speed", n.speed.map(fmt::bits).unwrap_or_default());
        f.set("IPv4 address", &n.ipv4);
        f.set("IPv6 address", &n.ipv6);
    }
}

impl GpuUi {
    fn update(&self, sample: Option<gpu::Sample>) {
        let na = || "N/A".to_owned();
        let Some(s) = sample else {
            self.engines.iter().for_each(|(h, _)| h.push(0.0, 0.0));
            self.memory.push(0.0, 0.0);
            self.resource.subtitle.set_text("NVIDIA\nSleeping");
            for name in ["Utilization", "Dedicated GPU memory", "Temperature", "Power", "Core clock", "Memory clock"] {
                self.figures.set(name, "");
            }
            return;
        };
        for ((history, label), value) in
            self.engines.iter().zip([s.utilization, s.encoder, s.decoder, s.mem_controller])
        {
            history.push(value as f64, 0.0);
            label.set_text(&format!("{value:.0}%"));
        }
        self.memory.push(s.mem_used_mib * 100.0 / s.mem_total_mib.max(1.0), 0.0);
        self.memory_max.set_text(&format!("{:.1} GB", s.mem_total_mib / 1024.0));
        let temperature = s.temperature.map_or_else(na, |t| format!("{t:.0} °C"));
        self.resource.subtitle.set_text(&format!("NVIDIA\n{:.0}%  ({temperature})", s.utilization));
        let f = &self.figures;
        f.set("Utilization", format!("{:.0}%", s.utilization));
        f.set("Dedicated GPU memory", format!("{:.1}/{:.1} GB", s.mem_used_mib / 1024.0, s.mem_total_mib / 1024.0));
        f.set("Temperature", temperature);
        f.set(
            "Power",
            match (s.power_draw, s.power_limit) {
                (Some(d), Some(l)) => format!("{d:.1}/{l:.0} W"),
                (Some(d), None) => format!("{d:.1} W"),
                _ => na(),
            },
        );
        f.set("Core clock", s.core_clock.map_or_else(na, |c| format!("{c} MHz")));
        f.set("Memory clock", s.mem_clock.map_or_else(na, |c| format!("{c} MHz")));
    }
}

/// How RAM is divided, left to right: (name, share of the bar, bytes).
fn composition(m: &Memory) -> [(&'static str, f64, u64); 4] {
    let modified = m.dirty.min(m.available);
    let standby = m.available.saturating_sub(m.free).saturating_sub(modified);
    let free = m.total.saturating_sub(m.used() + modified + standby);
    let share = |v: u64| v as f64 / m.total.max(1) as f64;
    [
        ("In use", share(m.used()), m.used()),
        ("Modified (waiting to be written)", share(modified), modified),
        ("Standby (cached files)", share(standby), standby),
        ("Free", share(free), free),
    ]
}

fn draw_composition(cr: &gtk::cairo::Context, w: f64, h: f64, m: &Memory) {
    let parts = composition(m);
    cr.set_line_width(1.0);
    cr.set_source_rgb(0.059, 0.114, 0.204);
    cr.rectangle(0.0, 0.0, w * (parts[0].1 + parts[1].1), h);
    let _ = cr.fill();
    cr.set_source_rgb(0.361, 0.62, 0.98);
    let mut x = 0.0;
    for (_, share, _) in &parts[..3] {
        x += share * w;
        cr.move_to(x.floor() + 0.5, 0.0);
        cr.line_to(x.floor() + 0.5, h);
    }
    cr.rectangle(0.5, 0.5, w - 1.0, h - 1.0);
    let _ = cr.stroke();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composition_adds_up_to_all_memory() {
        let m = Memory { total: 1000, available: 600, free: 100, dirty: 50, ..Memory::default() };
        let parts = composition(&m);
        assert_eq!(parts.map(|p| p.2), [400, 50, 450, 100]);
        assert!((parts.iter().map(|p| p.1).sum::<f64>() - 1.0).abs() < 1e-9);
    }
}
