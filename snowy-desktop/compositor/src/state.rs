//! Everything the compositor knows, and how its parts are connected to the event loop.

use std::ffi::OsString;
use std::sync::Arc;
use std::time::Instant;

use smithay::desktop::{layer_map_for_output, LayerSurface, PopupGrab, PopupManager, Space, Window, WindowSurfaceType};
use smithay::input::keyboard::{Keysym, XkbConfig};
use smithay::input::pointer::CursorImageStatus;
use smithay::input::{Seat, SeatState};
use smithay::output::Output;
use smithay::reexports::calloop::generic::Generic;
use smithay::reexports::calloop::{EventLoop, Interest, LoopHandle, LoopSignal, Mode, PostAction};
use smithay::reexports::wayland_server::backend::{ClientData, ClientId, DisconnectReason, GlobalId};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::{Display, DisplayHandle};
use smithay::utils::{IsAlive, Logical, Point, Rectangle, Serial, SERIAL_COUNTER};
use smithay::wayland::compositor::{CompositorClientState, CompositorState};
use smithay::wayland::cursor_shape::CursorShapeManagerState;
use smithay::wayland::dmabuf::DmabufState;
use smithay::wayland::fractional_scale::FractionalScaleManagerState;
use smithay::wayland::output::OutputManagerState;
use smithay::wayland::pointer_constraints::PointerConstraintsState;
use smithay::wayland::pointer_gestures::PointerGesturesState;
use smithay::wayland::relative_pointer::RelativePointerManagerState;
use smithay::wayland::selection::data_device::DataDeviceState;
use smithay::wayland::selection::primary_selection::PrimarySelectionState;
use smithay::wayland::selection::wlr_data_control::DataControlState;
use smithay::wayland::session_lock::SessionLockManagerState;
use smithay::wayland::shell::wlr_layer::{KeyboardInteractivity, Layer, WlrLayerShellState};
use smithay::wayland::shell::xdg::decoration::XdgDecorationState;
use smithay::wayland::xdg_foreign::XdgForeignState;
use smithay::wayland::shell::xdg::XdgShellState;
use smithay::wayland::shm::ShmState;
use smithay::wayland::single_pixel_buffer::SinglePixelBufferState;
use smithay::wayland::socket::ListeningSocketSource;
use smithay::wayland::viewporter::ViewporterState;
use smithay::wayland::xdg_activation::XdgActivationState;
use tracing::warn;

use crate::caret::Carets;
use crate::layouts::Layouts;
use crate::clips::Clips;
use crate::devices::Devices;
use crate::cursor::Cursors;
use crate::glass::Glass;
use crate::frame::{Frames, Part};
use crate::ipc::{Ipc, Preview};
use crate::lock::Lock;
use crate::udev::Hardware;
use crate::windows::Entry;
use crate::winit::Nested;

pub enum Backend {
    Starting,
    Nested(Box<Nested>),
    Hardware(Box<Hardware>),
}

/// What is at a point of the screen; the point is where the surface starts.
pub enum Hit {
    Lock(WlSurface, Point<f64, Logical>),
    Panel(LayerSurface, WlSurface, Point<f64, Logical>),
    Window(u32, WlSurface, Point<f64, Logical>),
    /// The title bar or an edge, drawn by the desktop.
    Frame(u32, Part),
}

/// The name of the window that asks for permission.
const CONSENT: &str = "consent";

pub struct Snowy {
    pub started: Instant,
    pub socket_name: OsString,
    pub display: DisplayHandle,
    pub handle: LoopHandle<'static, Snowy>,
    pub signal: LoopSignal,
    pub backend: Backend,
    pub ipc: Ipc,
    pub clips: Clips,
    pub carets: Carets,
    pub layouts: Layouts,

    pub space: Space<Window>,
    /// What tells programs about each screen, to take back when it is unplugged.
    pub output_globals: Vec<(Output, GlobalId)>,
    pub popups: PopupManager,
    pub devices: Devices,
    pub layout: crate::screens::Layout,
    pub trial: crate::screens::Trial,
    pub night: crate::night::Night,
    pub light: crate::night::Light,
    /// The menu that has the keyboard and the pointer, and since which event.
    pub menu_grab: Option<(PopupGrab<Snowy>, Serial)>,
    /// Every window that has been shown, minimized ones included.
    pub windows: Vec<Entry>,
    /// Windows that have not drawn anything yet.
    pub waiting: Vec<Window>,
    pub next_id: u32,
    pub active: Option<u32>,
    /// While Alt is held after Alt+Tab: the windows by last use, and the one selected.
    pub switching: Option<(Vec<u32>, usize)>,
    /// The small pictures on the shell's switcher.
    pub previews: Vec<Preview>,
    /// Those above the taskbar.
    pub thumbnails: Vec<Preview>,
    /// When they appeared.
    pub thumbnails_since: Option<Instant>,
    /// The window whose thumbnail is under the pointer, shown in full, and since when.
    pub peek: Option<(u32, Instant)>,
    /// A panel that was clicked and takes the keyboard until something else is.
    pub focused_layer: Option<LayerSurface>,

    /// Some while the screen is locked.
    pub lock: Option<Lock>,
    /// Some until the desktop is there.
    pub welcome: Option<crate::welcome::Welcome>,
    /// The login screen is about to make room for the session.
    pub leaving: bool,

    pub frames: Frames,
    pub glass: Glass,
    /// The part of a frame under the pointer.
    pub hover: Option<(u32, Part)>,
    /// The title bar button that is held down.
    pub pressed: Option<(u32, Part)>,
    /// The last press on a title bar and its time, to notice double clicks.
    pub title_press: Option<(u32, u32)>,

    pub seat: Seat<Snowy>,
    pub cursors: Cursors,
    pub cursor: CursorImageStatus,
    /// The picture of what is being dragged with the mouse, and its place beside the pointer.
    pub dragged: Option<(WlSurface, Point<i32, Logical>)>,
    pub suppressed: Vec<Keysym>,
    /// The Super key is down and nothing else has been pressed since.
    pub super_alone: bool,

    pub compositor_state: CompositorState,
    pub xdg_state: XdgShellState,
    pub layer_state: WlrLayerShellState,
    pub shm_state: ShmState,
    pub dmabuf_state: DmabufState,
    pub seat_state: SeatState<Snowy>,
    pub data_device_state: DataDeviceState,
    pub primary_state: PrimarySelectionState,
    pub data_control_state: DataControlState,
    pub activation_state: XdgActivationState,
    pub lock_state: SessionLockManagerState,
    /// Lets the window of one program belong to that of another, for choosing files.
    pub foreign_state: XdgForeignState,
    _globals: (
        (OutputManagerState, XdgDecorationState, ViewporterState, CursorShapeManagerState),
        (RelativePointerManagerState, PointerConstraintsState, PointerGesturesState),
        (FractionalScaleManagerState, SinglePixelBufferState),
    ),
}

impl Snowy {
    pub fn new(event_loop: &EventLoop<'static, Self>, display: Display<Self>) -> Result<Self, Box<dyn std::error::Error>> {
        let dh = display.handle();
        let handle = event_loop.handle();

        let socket = ListeningSocketSource::new_auto()?;
        let socket_name = socket.socket_name().to_os_string();
        handle.insert_source(socket, |stream, _, state| {
            if let Err(err) = state.display.insert_client(stream, Arc::new(ClientState::default())) {
                warn!("could not accept a program: {err}");
            }
        })?;
        handle.insert_source(Generic::new(display, Interest::READ, Mode::Level), |_, display, state| {
            // SAFETY: the display is never dropped while the loop runs.
            unsafe { display.get_mut().dispatch_clients(state)? };
            Ok(PostAction::Continue)
        })?;

        let mut seat_state = SeatState::new();
        let mut seat = seat_state.new_wl_seat(&dh, "seat0");
        let mut layouts = crate::layouts::load();
        let devices = Devices::load();
        let (delay, rate) = devices.repeat();
        if let Err(err) = crate::layouts::with_config(&layouts, |config| seat.add_keyboard(config, delay, rate).map(drop)) {
            warn!("the keyboard layouts {layouts:?} do not work: {err}");
            seat.add_keyboard(XkbConfig::default(), delay, rate)?;
            layouts = vec!["us".into()];
        }
        if let Some(keyboard) = seat.get_keyboard().filter(|_| crate::layouts::num_lock()) {
            let mut mods = keyboard.modifier_state();
            mods.num_lock = true;
            keyboard.set_modifier_state(mods);
        }
        seat.add_pointer();

        let data_device_state = DataDeviceState::new::<Self>(&dh);
        let primary_state = PrimarySelectionState::new::<Self>(&dh);
        let ipc = Ipc::new(&handle, &socket_name)?;
        Ok(Self {
            started: Instant::now(),
            clips: Clips::new(ipc.path.with_extension("clips"), crate::clips::pins()),
            carets: Carets::new(&dh),
            layouts: Layouts { names: layouts, active: 0 },
            ipc,
            socket_name,
            signal: event_loop.get_signal(),
            handle,
            backend: Backend::Starting,
            space: Space::default(),
            output_globals: Vec::new(),
            popups: PopupManager::default(),
            menu_grab: None,
            devices,
            layout: crate::screens::Layout::load(),
            trial: None,
            night: crate::night::Night::load(),
            light: crate::night::Light::default(),
            windows: Vec::new(),
            waiting: Vec::new(),
            next_id: 1,
            active: None,
            switching: None,
            previews: Vec::new(),
            thumbnails: Vec::new(),
            thumbnails_since: None,
            peek: None,
            focused_layer: None,
            lock: None,
            welcome: None,
            leaving: false,
            frames: Frames::default(),
            glass: Glass::default(),
            hover: None,
            pressed: None,
            title_press: None,
            seat,
            cursors: Cursors::load(),
            cursor: CursorImageStatus::default_named(),
            dragged: None,
            suppressed: Vec::new(),
            super_alone: false,
            compositor_state: CompositorState::new::<Self>(&dh),
            xdg_state: XdgShellState::new::<Self>(&dh),
            layer_state: WlrLayerShellState::new::<Self>(&dh),
            shm_state: ShmState::new::<Self>(&dh, vec![]),
            dmabuf_state: DmabufState::new(),
            seat_state,
            data_device_state,
            data_control_state: DataControlState::new::<Self, _>(&dh, Some(&primary_state), |_| true),
            primary_state,
            activation_state: XdgActivationState::new::<Self>(&dh),
            foreign_state: XdgForeignState::new::<Self>(&dh),
            lock_state: SessionLockManagerState::new::<Self, _>(&dh, |_| true),
            _globals: (
                (
                    OutputManagerState::new_with_xdg_output::<Self>(&dh),
                    XdgDecorationState::new::<Self>(&dh),
                    ViewporterState::new::<Self>(&dh),
                    CursorShapeManagerState::new::<Self>(&dh),
                ),
                (
                    RelativePointerManagerState::new::<Self>(&dh),
                    PointerConstraintsState::new::<Self>(&dh),
                    PointerGesturesState::new::<Self>(&dh),
                ),
                (FractionalScaleManagerState::new::<Self>(&dh), SinglePixelBufferState::new::<Self>(&dh)),
            ),
            display: dh,
        })
    }

    /// Runs after every round of events.
    pub fn after_events(&mut self) {
        self.space.refresh();
        self.tell_beginnings();
        self.popups.cleanup();
        self.publish_windows();
        self.tell_scales();
        if let Err(err) = self.display.flush_clients() {
            warn!("could not reach a program: {err}");
        }
    }

    /// The main screen, with the taskbar.
    pub fn output(&self) -> Option<Output> {
        let names: Vec<String> = self.space.outputs().map(|o| o.name()).collect();
        let main = self.layout.main_of(&names.iter().map(String::as_str).collect::<Vec<_>>())?;
        self.space.outputs().find(|o| o.name() == main).cloned()
    }

    pub fn output_at(&self, pos: Point<f64, Logical>) -> Option<Output> {
        self.space.output_under(pos).next().cloned()
    }

    /// The screen in use, where new windows open.
    pub fn output_at_pointer(&self) -> Option<Output> {
        self.seat.get_pointer().and_then(|p| self.output_at(p.current_location())).or_else(|| self.output())
    }

    pub fn screen_of(&self, output: Option<&Output>) -> Rectangle<i32, Logical> {
        output.and_then(|o| self.space.output_geometry(o)).unwrap_or_default()
    }

    /// The screen that devices with places instead of movements point at: the test window, or the built-in one.
    pub fn absolute_screen(&self) -> Rectangle<i32, Logical> {
        let nested = self.space.outputs().find(|o| o.name() == "nested").cloned();
        // For tests: the window then stands for both screens.
        if nested.is_some() && std::env::var_os("SNOWY_EXTRA_SCREEN").is_some_and(|wish| wish == "both") {
            let all = self.space.outputs().filter_map(|o| self.space.output_geometry(o));
            return all.reduce(|all, one| all.merge(one)).unwrap_or_default();
        }
        self.screen_of(nested.or_else(|| self.output()).as_ref())
    }

    pub fn screen(&self) -> Rectangle<i32, Logical> {
        self.screen_of(self.output().as_ref())
    }

    /// The part of a screen that panels leave free.
    pub fn area_of(&self, output: Option<&Output>) -> Rectangle<i32, Logical> {
        let Some(output) = output else { return Rectangle::default() };
        let mut area = layer_map_for_output(output).non_exclusive_zone();
        area.loc += self.screen_of(Some(output)).loc;
        area
    }

    pub fn work_area(&self) -> Rectangle<i32, Logical> {
        self.area_of(self.output().as_ref())
    }

    /// What is at a point, from front to back.
    pub fn hit(&self, pos: Point<f64, Logical>) -> Option<Hit> {
        let output = self.output_at(pos);
        if let Some(lock) = &self.lock {
            // Nothing else may be reached, even where the lock screen has not drawn anything yet.
            let output = output?;
            let surface = lock.surface_on(&output)?.wl_surface().clone();
            return Some(Hit::Lock(surface, self.screen_of(Some(&output)).loc.to_f64()));
        }
        let panel = |layers: &[Layer]| {
            let output = output.as_ref()?;
            let origin = self.screen_of(Some(output)).loc;
            let map = layer_map_for_output(output);
            layers.iter().find_map(|&layer| {
                map.layers_on(layer).rev().find_map(|panel| {
                    let loc = map.layer_geometry(panel)?.loc + origin;
                    let (surface, at) = panel.surface_under(pos - loc.to_f64(), WindowSurfaceType::ALL)?;
                    Some(Hit::Panel(panel.clone(), surface, (at + loc).to_f64()))
                })
            })
        };
        let covered = output.as_ref().is_some_and(|o| self.fullscreen(o));
        panel(if covered { &[Layer::Overlay] } else { &[Layer::Overlay, Layer::Top] })
            .or_else(|| {
                self.space.elements().rev().find_map(|window| {
                    let entry = self.windows.iter().find(|e| e.window == *window)?;
                    let loc = self.space.element_location(window)? - window.geometry().loc;
                    if let Some((surface, at)) = window.surface_under(pos - loc.to_f64(), WindowSurfaceType::ALL) {
                        return Some(Hit::Window(entry.id, surface, (at + loc).to_f64()));
                    }
                    Some(Hit::Frame(entry.id, self.frame_at(entry, pos)?))
                })
            })
            .or_else(|| panel(&[Layer::Bottom, Layer::Background]))
    }

    /// The surface at a point, and where it starts.
    pub fn surface_under(&self, pos: Point<f64, Logical>) -> Option<(WlSurface, Point<f64, Logical>)> {
        match self.hit(pos)? {
            Hit::Lock(surface, at) | Hit::Panel(_, surface, at) | Hit::Window(_, surface, at) => Some((surface, at)),
            Hit::Frame(..) => None,
        }
    }

    /// The screen a panel is on.
    pub fn output_of_layer(&self, surface: &WlSurface) -> Option<Output> {
        self.space
            .outputs()
            .find(|o| layer_map_for_output(o).layer_for_surface(surface, WindowSurfaceType::TOPLEVEL).is_some())
            .cloned()
    }

    pub fn remove_global_of(&mut self, output: &Output) {
        if let Some(index) = self.output_globals.iter().position(|(o, _)| o == output) {
            let (_, global) = self.output_globals.remove(index);
            self.display.remove_global::<Self>(global);
        }
    }

    /// Where the pointer ends up when it is moved to a point that may lie outside every screen.
    pub fn keep_on_screen(&self, from: Point<f64, Logical>, mut to: Point<f64, Logical>) -> Point<f64, Logical> {
        if self.output_at(to).is_none() {
            let screen = self.screen_of(self.output_at(from).or_else(|| self.output()).as_ref()).to_f64();
            to.x = to.x.clamp(screen.loc.x, screen.loc.x + (screen.size.w - 1.0).max(0.0));
            to.y = to.y.clamp(screen.loc.y, screen.loc.y + (screen.size.h - 1.0).max(0.0));
        }
        to
    }

    /// Takes the keyboard and the pointer back from a menu that is gone. A program that ends with a menu open does not
    /// close it, and without this no other window would get a key again.
    pub fn end_dead_menu(&mut self) {
        let (Some(keyboard), Some(pointer)) = (self.seat.get_keyboard(), self.seat.get_pointer()) else { return };
        self.popups.cleanup();
        if self.menu_grab.as_ref().is_some_and(|(grab, _)| grab.has_ended()) {
            let since = self.menu_grab.take().map(|(_, serial)| serial);
            if since.is_some_and(|serial| keyboard.has_grab(serial)) {
                keyboard.unset_grab(self);
            }
            if since.is_some_and(|serial| pointer.has_grab(serial)) {
                pointer.unset_grab(self, SERIAL_COUNTER.next_serial(), self.started.elapsed().as_millis() as u32);
            }
            self.refresh_focus();
        } else if !keyboard.is_grabbed() && keyboard.current_focus().is_some_and(|surface| !surface.alive()) {
            self.refresh_focus();
        }
    }

    /// Whether a program waits for permission to change the system, which nothing should get in front of.
    pub fn asking(&self) -> bool {
        self.space.outputs().any(|output| layer_map_for_output(output).layers().any(|l| l.namespace() == CONSENT))
    }

    /// Gives the keyboard to whatever should have it now: an open menu, else a clicked panel, else the active window.
    pub fn refresh_focus(&mut self) {
        if self.focused_layer.as_ref().is_some_and(|l| !l.alive() || !l.can_receive_keyboard_focus()) {
            self.focused_layer = None;
        }
        if let Some(lock) = &self.lock {
            let output = self.output_at_pointer();
            let surface = output.and_then(|o| lock.surface_on(&o)).or_else(|| lock.any_surface());
            let target = surface.map(|s| s.wl_surface().clone());
            let Some(keyboard) = self.seat.get_keyboard() else { return };
            if keyboard.current_focus() != target {
                keyboard.set_focus(self, target, SERIAL_COUNTER.next_serial());
            }
            return;
        }
        let asking = self.space.outputs().find_map(|output| {
            let map = layer_map_for_output(output);
            let window = map.layers().rev().find(|l| {
                l.namespace() == CONSENT && l.cached_state().keyboard_interactivity == KeyboardInteractivity::Exclusive
            });
            window.cloned()
        });
        let menu = asking.or_else(|| self.space.outputs().find_map(|output| {
            let map = layer_map_for_output(output);
            let menu = map
                .layers()
                .rev()
                .find(|l| {
                    matches!(l.layer(), Layer::Top | Layer::Overlay)
                        && l.cached_state().keyboard_interactivity == KeyboardInteractivity::Exclusive
                })
                .cloned();
            menu
        }));
        let target = menu
            .or_else(|| self.focused_layer.clone())
            .map(|l| l.wl_surface().clone())
            .or_else(|| self.active.and_then(|id| self.entry(id)).and_then(|e| Some(e.window.toplevel()?.wl_surface().clone())));
        let Some(keyboard) = self.seat.get_keyboard() else { return };
        if !keyboard.is_grabbed() && keyboard.current_focus() != target {
            keyboard.set_focus(self, target, SERIAL_COUNTER.next_serial());
        }
    }

    /// Asks for the screen to be drawn again soon.
    pub fn redraw(&mut self) {
        match &mut self.backend {
            Backend::Hardware(hardware) => hardware.redraw(&self.handle),
            // The nested window draws all the time.
            Backend::Nested(_) | Backend::Starting => {}
        }
    }
}

/// ~/.config/snowy
pub fn config_dir() -> Option<std::path::PathBuf> {
    let dir = std::env::var_os("XDG_CONFIG_HOME").map(std::path::PathBuf::from).or_else(|| {
        std::env::var_os("HOME").map(|home| std::path::Path::new(&home).join(".config"))
    });
    dir.map(|dir| dir.join("snowy"))
}

/// A file in ~/.config/snowy; without it or if it is damaged, nothing is set.
pub fn config(name: &str) -> serde_json::Value {
    let text = config_dir().and_then(|dir| std::fs::read_to_string(dir.join(name)).ok()).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

/// Whether this is the login screen instead of a session.
pub fn greeter() -> bool {
    std::env::var_os("SNOWY_GREETER").is_some()
}

/// The layout chosen for the login screen, unless the environment names one.
pub fn system_layout() -> String {
    if let Ok(layout) = std::env::var("XKB_DEFAULT_LAYOUT") {
        return layout;
    }
    let conf = std::fs::read_to_string("/etc/X11/xorg.conf.d/00-keyboard.conf").unwrap_or_default();
    parse_layout(&conf).unwrap_or_default()
}

fn parse_layout(conf: &str) -> Option<String> {
    let line = conf.lines().find(|l| l.contains("\"XkbLayout\""))?;
    Some(line.split('"').nth(3)?.to_owned())
}

#[derive(Default)]
pub struct ClientState {
    pub compositor_state: CompositorClientState,
}

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
}

#[cfg(test)]
mod tests {
    use super::parse_layout;

    #[test]
    fn layout_from_the_system_keyboard_file() {
        let conf = "Section \"InputClass\"\n  Option \"XkbLayout\" \"tr\"\n  Option \"XkbModel\" \"pc105\"\nEndSection";
        assert_eq!(parse_layout(conf).as_deref(), Some("tr"));
        assert_eq!(parse_layout(""), None);
    }
}
