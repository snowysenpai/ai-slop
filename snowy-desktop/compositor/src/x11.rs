//! Programs that only speak X11. The separate program xwayland-satellite runs an X server for them and shows their
//! windows as ordinary Wayland ones. It leaves out some wishes of programs that draw their own title bar: to be
//! maximized or minimized, and to be dragged when they do not say with which button. Neither does it know of windows
//! that fill several screens, or a screen of their choice. Those wishes are heard here.

use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use smithay::desktop::Window;
use smithay::input::pointer::Focus;
use smithay::reexports::calloop::{channel, EventLoop};
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::ResizeEdge;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::{DisplayHandle, Resource};
use smithay::utils::{Logical, Point, Rectangle, SERIAL_COUNTER};
use tracing::{debug, info, warn};
use x11rb::connection::Connection;
use x11rb::protocol::xinerama::{ConnectionExt as _, ScreenInfo};
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ClientMessageEvent, ConnectionExt as _, EventMask, PropMode, Window as XWindow,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use crate::grabs::{MoveGrab, ResizeGrab};
use crate::state::Snowy;
use crate::windows::{names, Mode};

/// The process of xwayland-satellite, which is the client all X11 windows belong to.
static SATELLITE: AtomicI32 = AtomicI32::new(0);
static ORDERS: OnceLock<mpsc::Sender<Order>> = OnceLock::new();

/// What an X11 program wants. Windows are told apart by title, as nothing else about them is known on both sides.
#[derive(Debug)]
struct Wish {
    title: String,
    what: What,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum What {
    Move,
    Resize(ResizeEdge),
    Maximize(Change),
    Minimize,
    /// To be full screen from the start.
    Fullscreen,
    /// To cover these screens when it is full screen, as the X server counts places, and the size of all together there.
    Span(Rectangle<i32, Logical>, i32),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Change {
    Off,
    On,
    Toggle,
}

/// What the X server is to do. It may be waiting for this program, so only another thread talks to it.
enum Order {
    /// Note on a window whether it is maximized; its own button depends on it.
    Tell { title: String, maximized: bool },
    /// Find out whether a new window wants to be maximized, or full screen on a certain screen.
    Ask { title: String },
}

fn installed() -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join("xwayland-satellite").is_file()))
}

/// Reserves the first X display that nobody uses. xwayland-satellite does not leave the usual lock file, and without one
/// the next X server on this computer would take its socket away.
fn claim_display() -> Option<u32> {
    // Sockets without a file are only listed here.
    let sockets = std::fs::read_to_string("/proc/net/unix").unwrap_or_default();
    (0..32).find(|number| {
        let path = format!("/tmp/.X11-unix/X{number}");
        let used = sockets.lines().any(|line| line.split_whitespace().last().is_some_and(|name| name.trim_start_matches('@') == path));
        !used && lock(Path::new(&format!("/tmp/.X{number}-lock")))
    })
}

fn lock(path: &Path) -> bool {
    let owner = std::fs::read_to_string(path).ok();
    if owner.and_then(|pid| pid.trim().parse::<u32>().ok()).is_some_and(|pid| !Path::new(&format!("/proc/{pid}")).exists()) {
        // Left behind by a server that is gone.
        std::fs::remove_file(path).ok();
    }
    std::fs::File::create_new(path).and_then(|mut file| write!(file, "{:>10}\n", std::process::id())).is_ok()
}

/// Starts the X server and names it to every program started from now on. Needs `WAYLAND_DISPLAY` to be set already.
pub fn start(event_loop: &EventLoop<Snowy>) -> Result<(), Box<dyn std::error::Error>> {
    if !installed() {
        info!("xwayland-satellite is not installed, so X11 programs cannot run");
        return Ok(());
    }
    let Some(number) = claim_display() else {
        warn!("no X display is free");
        return Ok(());
    };
    let name = format!(":{number}");
    std::env::set_var("DISPLAY", &name);
    info!("X11 programs run on {name}");

    let (wishes, heard) = channel::channel();
    event_loop.handle().insert_source(heard, |event, _, state| {
        if let channel::Event::Msg(wish) = event {
            state.grant(&wish);
        }
    })?;
    let (orders, given) = mpsc::channel();
    ORDERS.set(orders).ok();
    let display = name.clone();
    std::thread::spawn(move || talk(&display, &wishes, given));

    std::thread::spawn(move || {
        for _ in 0..5 {
            let ended = Command::new("xwayland-satellite").arg(&name).env_remove("DISPLAY").spawn().and_then(|mut child| {
                SATELLITE.store(child.id() as i32, Ordering::Relaxed);
                child.wait()
            });
            SATELLITE.store(0, Ordering::Relaxed);
            match ended {
                Ok(status) => warn!("the X server ended: {status}"),
                Err(err) => return warn!("could not start the X server: {err}"),
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
    Ok(())
}

pub fn is_x11(display: &DisplayHandle, surface: &WlSurface) -> bool {
    let satellite = SATELLITE.load(Ordering::Relaxed);
    satellite != 0 && surface.client().and_then(|c| c.get_credentials(display).ok()).is_some_and(|c| c.pid == satellite)
}

fn order(display: &DisplayHandle, window: &Window, make: impl FnOnce(String) -> Order) {
    let Some(orders) = ORDERS.get() else { return };
    if window.toplevel().is_some_and(|t| is_x11(display, t.wl_surface())) {
        // Without the other thread there is no X server either.
        orders.send(make(names(window).0)).ok();
    }
}

pub fn tell(display: &DisplayHandle, window: &Window, maximized: bool) {
    order(display, window, |title| Order::Tell { title, maximized });
}

pub fn ask(display: &DisplayHandle, window: &Window) {
    order(display, window, |title| Order::Ask { title });
}

impl Snowy {
    fn grant(&mut self, wish: &Wish) {
        debug!("X11: {wish:?}");
        if let What::Move | What::Resize(_) = wish.what {
            return self.grant_drag(wish.what);
        }
        let known = |state: &Self, id: u32| {
            state.entry(id).and_then(|e| Some((is_x11(&state.display, e.window.toplevel()?.wl_surface()), names(&e.window).0)))
        };
        let fits = |id: &u32| known(self, *id).is_some_and(|(x11, title)| x11 && title == wish.title);
        // Of several with one title, it is the one in use.
        let id = self.active.filter(fits).or_else(|| self.windows.iter().map(|e| e.id).find(fits));
        let Some((id, mode)) = id.and_then(|id| Some((id, self.entry(id)?.mode))) else { return };
        match wish.what {
            What::Minimize => self.minimize(id),
            What::Maximize(change) => {
                let on = match change {
                    Change::On => true,
                    Change::Off => false,
                    Change::Toggle => mode != Mode::Maximized,
                };
                match (on, mode) {
                    // Leaves full screen to the program, which asks for its end separately.
                    (_, Mode::Fullscreen) => {}
                    (true, _) => self.set_mode(id, Mode::Maximized),
                    (false, Mode::Maximized) => self.set_mode(id, Mode::Normal),
                    (false, _) => {}
                }
                // Once more even if nothing changed: the program did not seem to know.
                if let Some(entry) = self.entry(id) {
                    tell(&self.display, &entry.window, entry.mode == Mode::Maximized);
                }
            }
            What::Fullscreen => self.set_mode(id, Mode::Fullscreen),
            What::Span(area, width) => {
                // The X server has no places left of or above zero.
                let screens: Vec<_> = self.space.outputs().map(|o| (o.name(), self.screen_of(Some(o)))).collect();
                let left = screens.iter().map(|(_, s)| s.loc.x).min().unwrap_or(0);
                let top = screens.iter().map(|(_, s)| s.loc.y).min().unwrap_or(0);
                let right = screens.iter().map(|(_, s)| s.loc.x + s.size.w).max().unwrap_or(0);
                // With larger text it counts in smaller pixels than the desktop.
                let shrink = f64::from(right - left) / f64::from(width.max(1));
                let area = area.to_f64().upscale(shrink).to_i32_round();
                let wanted = Rectangle::new(area.loc + Point::from((left, top)), area.size);
                self.span(id, screens.into_iter().filter(|(_, s)| s.overlaps(wanted)).map(|(name, _)| name).collect());
            }
            What::Move | What::Resize(_) => {}
        }
    }

    /// Drags the window in which a mouse button is held.
    fn grant_drag(&mut self, what: What) {
        let Some(pointer) = self.seat.get_pointer() else { return };
        let Some(start) = pointer.grab_start_data() else { return };
        let Some((surface, _)) = &start.focus else { return };
        if !is_x11(&self.display, surface) {
            return;
        }
        let mut root = surface.clone();
        while let Some(parent) = smithay::wayland::compositor::get_parent(&root) {
            root = parent;
        }
        let Some(window) = self.id_of(&root).and_then(|id| self.entry(id)).map(|e| e.window.clone()) else { return };
        let serial = SERIAL_COUNTER.next_serial();
        if let What::Resize(edges) = what {
            if let Some(grab) = ResizeGrab::new(self, start, window, edges) {
                pointer.set_grab(self, grab, serial, Focus::Clear);
            }
        } else if let Some(grab) = MoveGrab::new(self, start, window) {
            pointer.set_grab(self, grab, serial, Focus::Clear);
        }
    }
}

x11rb::atom_manager! {
    Atoms: AtomCookies {
        _NET_SUPPORTED,
        _NET_WM_NAME,
        _NET_WM_STATE,
        _NET_WM_STATE_FULLSCREEN,
        _NET_WM_STATE_MAXIMIZED_VERT,
        _NET_WM_STATE_MAXIMIZED_HORZ,
        _NET_WM_MOVERESIZE,
        _NET_WM_FULLSCREEN_MONITORS,
        WM_CHANGE_STATE,
        UTF8_STRING,
        MANAGER,
        _XSETTINGS_S0,
        _XSETTINGS_SETTINGS,
    }
}

type Failed = Box<dyn std::error::Error>;

/// Where a program put its window before it was shown. Afterwards xwayland-satellite counts it to the screen it is on.
struct Birth {
    at: (i16, i16),
    shown: Option<Instant>,
}

struct Server {
    x: RustConnection,
    root: XWindow,
    atoms: Atoms,
    births: Mutex<HashMap<XWindow, Birth>>,
}

/// Listens for as long as the X server runs, and again if it was restarted.
fn talk(display: &str, wishes: &channel::Sender<Wish>, orders: mpsc::Receiver<Order>) {
    let current: Arc<std::sync::Mutex<Option<Arc<Server>>>> = Arc::default();
    let (shared, answers) = (current.clone(), wishes.clone());
    std::thread::spawn(move || {
        for order in orders {
            let Some(server) = shared.lock().ok().and_then(|s| s.clone()) else { continue };
            if let Err(err) = server.follow(&order, &answers) {
                debug!("X11: {err}");
            }
        }
    });
    loop {
        if let Ok(server) = Server::connect(display) {
            let server = Arc::new(server);
            if let Ok(mut now) = current.lock() {
                *now = Some(server.clone());
            }
            if let Err(err) = server.listen(wishes) {
                debug!("the X server is gone: {err}");
            }
            if let Ok(mut now) = current.lock() {
                *now = None;
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

impl Server {
    fn connect(display: &str) -> Result<Self, Failed> {
        let (x, screen) = x11rb::connect(Some(display))?;
        let atoms = Atoms::new(&x)?.reply()?;
        let root = x.setup().roots[screen].root;
        // Programs send their wishes to the root window, where everyone may listen.
        let events = EventMask::SUBSTRUCTURE_NOTIFY | EventMask::STRUCTURE_NOTIFY | EventMask::PROPERTY_CHANGE;
        x.change_window_attributes(root, &ChangeWindowAttributesAux::new().event_mask(events))?.check()?;
        let server = Self { x, root, atoms, births: Mutex::default() };
        server.announce()?;
        server.dress()?;
        server.point()?;
        Ok(server)
    }

    /// xwayland-satellite tells programs how large to draw. Their look is added to that; Wayland programs find it by
    /// themselves.
    fn dress(&self) -> Result<(), Failed> {
        let owner = self.x.get_selection_owner(self.atoms._XSETTINGS_S0)?.reply()?.owner;
        if owner == x11rb::NONE {
            return Ok(());
        }
        // It writes them anew when the size changes.
        self.x.change_window_attributes(owner, &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE))?.check()?;
        let name = self.atoms._XSETTINGS_SETTINGS;
        let now = self.x.get_property(false, owner, name, AtomEnum::ANY, 0, 65536)?.reply()?.value;
        if let Some(new) = with_look(&now, look()) {
            self.x.change_property8(PropMode::REPLACE, owner, name, name, &new)?.check()?;
        }
        Ok(())
    }

    /// The mouse pointers for programs that do not ask the settings above, such as Chrome and Brave. Without this they
    /// show those of GNOME.
    fn point(&self) -> Result<(), Failed> {
        let Some((_, theme)) = look().iter().find(|(name, _)| *name == "Gtk/CursorThemeName") else { return Ok(()) };
        let name = AtomEnum::RESOURCE_MANAGER;
        let now = self.x.get_property(false, self.root, name, AtomEnum::ANY, 0, 65536)?.reply()?.value;
        if let Some(line) = pointer_line(&now, theme) {
            self.x.change_property8(PropMode::APPEND, self.root, name, AtomEnum::STRING, line.as_bytes())?.check()?;
        }
        Ok(())
    }

    fn list(&self, window: XWindow, name: Atom) -> Result<Vec<u32>, Failed> {
        let reply = self.x.get_property(false, window, name, AtomEnum::ANY, 0, 4096)?.reply()?;
        Ok(reply.value32().map(Iterator::collect).unwrap_or_default())
    }

    /// Programs do not offer what the desktop does not claim to support.
    fn announce(&self) -> Result<(), Failed> {
        let ours = [
            self.atoms._NET_WM_STATE_MAXIMIZED_VERT,
            self.atoms._NET_WM_STATE_MAXIMIZED_HORZ,
            self.atoms._NET_WM_MOVERESIZE,
            self.atoms._NET_WM_FULLSCREEN_MONITORS,
        ];
        let have = self.list(self.root, self.atoms._NET_SUPPORTED)?;
        let missing: Vec<Atom> = ours.into_iter().filter(|atom| !have.contains(atom)).collect();
        // Before xwayland-satellite wrote its part there is nothing to add to.
        if !have.is_empty() && !missing.is_empty() {
            self.x.change_property32(PropMode::APPEND, self.root, self.atoms._NET_SUPPORTED, AtomEnum::ATOM, &missing)?.check()?;
        }
        Ok(())
    }

    fn listen(&self, wishes: &channel::Sender<Wish>) -> Result<(), Failed> {
        loop {
            match self.x.wait_for_event()? {
                Event::ClientMessage(message) if message.type_ == self.atoms.MANAGER => self.dress()?,
                Event::PropertyNotify(change) if change.atom == self.atoms._XSETTINGS_SETTINGS => self.dress()?,
                // Written anew as well when the size changes.
                Event::PropertyNotify(change) if change.atom == u32::from(AtomEnum::RESOURCE_MANAGER) => self.point()?,
                Event::ClientMessage(message) => {
                    let Some(what) = self.read(&message) else { continue };
                    // The window may be gone already.
                    let Ok(title) = self.title(message.window) else { continue };
                    wishes.send(Wish { title, what })?;
                }
                Event::CreateNotify(new) if !new.override_redirect => {
                    self.note(|births| drop(births.insert(new.window, Birth { at: (new.x, new.y), shown: None })));
                }
                Event::ConfigureNotify(change) => self.note(|births| {
                    if let Some(birth) = births.get_mut(&change.window).filter(|b| b.shown.is_none()) {
                        birth.at = (change.x, change.y);
                    }
                }),
                Event::MapNotify(shown) => self.note(|births| {
                    if let Some(birth) = births.get_mut(&shown.window) {
                        birth.shown.get_or_insert_with(Instant::now);
                    }
                }),
                // Hidden, it may choose its place again.
                Event::UnmapNotify(hidden) => self.note(|births| {
                    if let Some(birth) = births.get_mut(&hidden.window) {
                        birth.shown = None;
                    }
                }),
                Event::DestroyNotify(gone) => self.note(|births| drop(births.remove(&gone.window))),
                Event::PropertyNotify(change) if change.atom == self.atoms._NET_SUPPORTED => self.announce()?,
                _ => {}
            }
        }
    }

    fn note(&self, change: impl FnOnce(&mut HashMap<XWindow, Birth>)) {
        if let Ok(mut births) = self.births.lock() {
            change(&mut births);
        }
    }

    /// The place a window chose itself, if it was only just shown. One that is full screen later stays where the user has it.
    fn chosen(&self, window: XWindow) -> Option<What> {
        let births = self.births.lock().ok()?;
        let birth = births.get(&window).filter(|b| b.shown.is_none_or(|shown| shown.elapsed() < Duration::from_secs(1)))?;
        let (x, y) = birth.at;
        Some(What::Span(Rectangle::new((x.into(), y.into()).into(), (1, 1).into()), self.width()?))
    }

    /// How wide all screens are together, as the X server counts.
    fn width(&self) -> Option<i32> {
        let screens = self.x.xinerama_query_screens().ok()?.reply().ok()?.screen_info;
        screens.iter().map(|s| i32::from(s.x_org) + i32::from(s.width)).max()
    }

    fn read(&self, message: &ClientMessageEvent) -> Option<What> {
        let data = message.data.as_data32();
        if message.type_ == self.atoms._NET_WM_MOVERESIZE {
            // With the left button named, xwayland-satellite does it.
            return if data[3] == 1 { None } else { drag(data[2]) };
        }
        if message.type_ == self.atoms._NET_WM_FULLSCREEN_MONITORS {
            let screens = self.x.xinerama_query_screens().ok()?.reply().ok()?.screen_info;
            let area = spanned(&screens, [data[0], data[1], data[2], data[3]])?;
            // Programs may look there whether they were heard.
            let own = AtomEnum::CARDINAL;
            self.x.change_property32(PropMode::REPLACE, message.window, message.type_, own, &data[..4]).ok()?.ignore_error();
            return Some(What::Span(area, screens.iter().map(|s| i32::from(s.x_org) + i32::from(s.width)).max()?));
        }
        if message.type_ == self.atoms.WM_CHANGE_STATE {
            const ICONIC: u32 = 3;
            return (data[0] == ICONIC).then_some(What::Minimize);
        }
        let full = self.atoms._NET_WM_STATE_FULLSCREEN;
        if message.type_ == self.atoms._NET_WM_STATE && data[0] != 0 && data[1..3].contains(&full) {
            return self.chosen(message.window);
        }
        let maximized = [self.atoms._NET_WM_STATE_MAXIMIZED_VERT, self.atoms._NET_WM_STATE_MAXIMIZED_HORZ];
        if message.type_ != self.atoms._NET_WM_STATE || !data[1..3].iter().any(|atom| maximized.contains(atom)) {
            return None;
        }
        Some(What::Maximize(match data[0] {
            0 => Change::Off,
            1 => Change::On,
            _ => Change::Toggle,
        }))
    }

    fn title(&self, window: XWindow) -> Result<String, Failed> {
        for name in [self.atoms._NET_WM_NAME, AtomEnum::WM_NAME.into()] {
            let reply = self.x.get_property(false, window, name, AtomEnum::ANY, 0, 4096)?.reply()?;
            if !reply.value.is_empty() {
                return Ok(String::from_utf8_lossy(&reply.value).into_owned());
            }
        }
        Ok(String::new())
    }

    fn follow(&self, order: &Order, wishes: &channel::Sender<Wish>) -> Result<(), Failed> {
        let (Order::Tell { title, .. } | Order::Ask { title }) = order;
        let both = [self.atoms._NET_WM_STATE_MAXIMIZED_VERT, self.atoms._NET_WM_STATE_MAXIMIZED_HORZ];
        // xwayland-satellite puts no frames around windows, so they are all right below the root.
        for window in self.x.query_tree(self.root)?.reply()?.children {
            if self.title(window).ok().as_ref() != Some(title) {
                continue;
            }
            let mut states = self.list(window, self.atoms._NET_WM_STATE)?;
            let was = both.iter().all(|atom| states.contains(atom));
            if matches!(order, Order::Ask { .. }) && states.contains(&self.atoms._NET_WM_STATE_FULLSCREEN) {
                if let Some(what) = self.chosen(window) {
                    wishes.send(Wish { title: title.clone(), what })?;
                }
                wishes.send(Wish { title: title.clone(), what: What::Fullscreen })?;
            }
            match order {
                Order::Ask { .. } if was => wishes.send(Wish { title: title.clone(), what: What::Maximize(Change::On) })?,
                Order::Tell { maximized, .. } if was != *maximized => {
                    states.retain(|atom| !both.contains(atom));
                    if *maximized {
                        states.extend(both);
                    }
                    self.x.change_property32(PropMode::REPLACE, window, self.atoms._NET_WM_STATE, AtomEnum::ATOM, &states)?.check()?;
                }
                _ => {}
            }
        }
        Ok(())
    }
}

/// The settings of this desktop that say how programs look, by the names they have on X11.
fn look() -> &'static [(&'static str, String)] {
    static LOOK: OnceLock<Vec<(&str, String)>> = OnceLock::new();
    LOOK.get_or_init(|| {
        const INTERFACE: &str = "org.gnome.desktop.interface";
        let read = |(name, schema, key)| {
            let answer = Command::new("gsettings").args(["get", schema, key]).output().ok()?;
            let value = String::from_utf8_lossy(&answer.stdout).trim().trim_matches('\'').to_owned();
            (!value.is_empty()).then_some((name, value))
        };
        [
            ("Net/ThemeName", INTERFACE, "gtk-theme"),
            ("Net/IconThemeName", INTERFACE, "icon-theme"),
            ("Gtk/CursorThemeName", INTERFACE, "cursor-theme"),
            ("Gtk/DecorationLayout", "org.gnome.desktop.wm.preferences", "button-layout"),
        ]
        .into_iter()
        .filter_map(read)
        .collect()
    })
}

/// What is missing in the resources of the X server to name the mouse pointers.
fn pointer_line(resources: &[u8], theme: &str) -> Option<String> {
    const KEY: &str = "Xcursor.theme:";
    if resources.split(|b| *b == b'\n').any(|line| line.starts_with(KEY.as_bytes())) {
        return None;
    }
    let gap = if resources.last().is_none_or(|b| *b == b'\n') { "" } else { "\n" };
    Some(format!("{gap}{KEY}\t{theme}\n"))
}

/// Adds texts to settings in the format of XSETTINGS, unless they are there already.
fn with_look(settings: &[u8], look: &[(&str, String)]) -> Option<Vec<u8>> {
    let number = |at: usize| Some(u32::from_le_bytes(settings.get(at..at + 4)?.try_into().ok()?));
    let (serial, count) = (number(4)?, number(8)?);
    let known = |name: &str| settings.windows(name.len()).any(|part| part == name.as_bytes());
    let new: Vec<_> = look.iter().filter(|(name, _)| !known(name)).collect();
    // The first byte says that numbers begin with their smallest part.
    if settings[0] != 0 || new.is_empty() {
        return None;
    }
    let serial = serial.wrapping_add(1).to_le_bytes();
    let mut all = settings.to_vec();
    all[4..8].copy_from_slice(&serial);
    all[8..12].copy_from_slice(&(count + new.len() as u32).to_le_bytes());
    let fill = |all: &mut Vec<u8>| all.resize(all.len().next_multiple_of(4), 0);
    for (name, value) in new {
        const TEXT: u8 = 1;
        all.extend([TEXT, 0]);
        all.extend((name.len() as u16).to_le_bytes());
        all.extend(name.bytes());
        fill(&mut all);
        all.extend(serial);
        all.extend((value.len() as u32).to_le_bytes());
        all.extend(value.bytes());
        fill(&mut all);
    }
    Some(all)
}

/// The area between the screens that a program named for its top, bottom, left and right edge.
fn spanned(screens: &[ScreenInfo], edges: [u32; 4]) -> Option<Rectangle<i32, Logical>> {
    let place = |index: u32| {
        let s = screens.get(index as usize)?;
        Some(Rectangle::<i32, Logical>::new((s.x_org.into(), s.y_org.into()).into(), (s.width.into(), s.height.into()).into()))
    };
    let [top, bottom, left, right] = edges.map(place);
    Some(top?.merge(bottom?).merge(left?).merge(right?))
}

/// The directions of _NET_WM_MOVERESIZE. Those for the keyboard, 9 and 10, are not supported, and 11 ends a drag.
fn drag(direction: u32) -> Option<What> {
    Some(What::Resize(match direction {
        0 => ResizeEdge::TopLeft,
        1 => ResizeEdge::Top,
        2 => ResizeEdge::TopRight,
        3 => ResizeEdge::Right,
        4 => ResizeEdge::BottomRight,
        5 => ResizeEdge::Bottom,
        6 => ResizeEdge::BottomLeft,
        7 => ResizeEdge::Left,
        8 => return Some(What::Move),
        _ => return None,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lock_is_only_taken_from_the_dead() {
        let path = std::env::temp_dir().join(format!("snowy-lock-test-{}", std::process::id()));
        std::fs::write(&path, "4194999\n").unwrap();
        let (dead, own) = (lock(&path), lock(&path));
        std::fs::remove_file(&path).unwrap();
        assert!(dead && !own);
    }

    #[test]
    fn a_look_is_added_once() {
        let empty = [0_u8; 12];
        let look = [("Net/ThemeName", "Snowy".to_owned())];
        let new = with_look(&empty, &look).unwrap();
        assert_eq!((new[4], new[8], new.len()), (1, 1, 12 + 4 + 16 + 4 + 4 + 8));
        assert_eq!(&new[40..45], b"Snowy");
        assert_eq!(with_look(&new, &look), None);
        assert_eq!(with_look(&[], &look), None);
    }

    #[test]
    fn pointers_are_named_once() {
        assert_eq!(pointer_line(b"Xft.dpi:\t96\n", "Snowy").as_deref(), Some("Xcursor.theme:\tSnowy\n"));
        assert_eq!(pointer_line(b"Xft.dpi:\t96", "Snowy").as_deref(), Some("\nXcursor.theme:\tSnowy\n"));
        assert_eq!(pointer_line(b"", "Snowy").as_deref(), Some("Xcursor.theme:\tSnowy\n"));
        assert_eq!(pointer_line(b"Xft.dpi:\t96\nXcursor.theme:\tOther\n", "Snowy"), None);
    }

    #[test]
    fn a_window_spans_the_screens_it_names() {
        let screen = |x_org| ScreenInfo { x_org, y_org: 0, width: 1920, height: 1080 };
        let both = [screen(1920), screen(0)];
        assert_eq!(spanned(&both, [0, 0, 1, 0]), Some(Rectangle::from_size((3840, 1080).into())));
        assert_eq!(spanned(&both, [0; 4]).map(|r| r.loc.x), Some(1920));
        assert_eq!(spanned(&both, [0, 0, 1, 2]), None);
    }

    #[test]
    fn directions_of_a_drag() {
        assert_eq!(drag(8), Some(What::Move));
        assert_eq!(drag(4), Some(What::Resize(ResizeEdge::BottomRight)));
        assert_eq!([drag(9), drag(11)], [None, None]);
    }
}
