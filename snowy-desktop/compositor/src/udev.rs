//! Running on the real screens: graphics cards, keyboard and mouse, without another desktop underneath.
//!
//! The card that drives the laptop's own screen draws everything. Screens on other cards get a copy, see `copy`.

use std::collections::{BTreeMap, HashMap};
use std::os::fd::{AsFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::time::Duration;

use smithay::backend::allocator::gbm::{GbmAllocator, GbmBufferFlags, GbmDevice};
use smithay::backend::allocator::Fourcc;
use smithay::backend::drm::compositor::FrameFlags;
use smithay::backend::drm::exporter::gbm::GbmFramebufferExporter;
use smithay::backend::drm::output::{DrmOutput, DrmOutputManager, DrmOutputRenderElements};
use smithay::backend::drm::{DrmDevice, DrmDeviceFd, DrmEvent, DrmNode, NodeType};
use smithay::backend::egl::{EGLContext, EGLDisplay};
use smithay::backend::input::InputEvent;
use smithay::backend::libinput::{LibinputInputBackend, LibinputSessionInterface};
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::backend::renderer::{ImportDma, ImportMemWl};
use smithay::backend::session::libseat::LibSeatSession;
use smithay::backend::session::{Event as SessionEvent, Session};
use smithay::backend::udev::{all_gpus, primary_gpu, UdevBackend, UdevEvent};
use smithay::input::keyboard::LedState;
use smithay::output::{Mode, Output, OutputModeSource, PhysicalProperties};
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::calloop::{EventLoop, LoopHandle};
use smithay::reexports::drm::control::{connector, crtc, Device as _, Mode as DrmMode, ModeFlags, ModeTypeFlags};
use smithay::reexports::input::{Device, DeviceCapability, Led, Libinput};
use smithay::reexports::rustix::fs::{stat, OFlags};
use smithay::utils::{DeviceFd, Physical, Size};
use smithay::wayland::dmabuf::DmabufFeedbackBuilder;
use tracing::{error, info, warn};

use crate::copy::Copy;
use crate::night::Curves;
use crate::render::{Element, BACKGROUND};
use crate::screens::{built_in, Layout, Picture, ScreenInfo, Show};
use crate::state::{Backend, Snowy};

type Allocator = GbmAllocator<DrmDeviceFd>;
type Exporter = GbmFramebufferExporter<DrmDeviceFd>;

const FORMATS: [Fourcc; 2] = [Fourcc::Xrgb8888, Fourcc::Argb8888];

#[derive(PartialEq)]
enum Drawing {
    /// Nothing to do until something changes.
    Idle,
    /// About to draw, as soon as the current events are handled.
    Queued,
    /// The last picture is not on the screen yet. The flag asks for another one after it.
    Showing { again: bool },
    /// Another session is in front.
    Paused,
}

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

struct Screen {
    crtc: crtc::Handle,
    connector: connector::Handle,
    target: DrmOutput<Allocator, Exporter, (), DrmDeviceFd>,
    output: Output,
    mode: DrmMode,
    /// Shows what the main screen shows, and is no screen of its own to programs.
    mirror: bool,
    frame: Duration,
    drawing: Drawing,
    /// For a screen that the main card cannot reach.
    copy: Option<Copy>,
    /// The color profile in use, and its calibration if it has one.
    profile: Option<(PathBuf, Option<Curves>)>,
    /// The last colors that were set, if any were.
    colors: Option<([f64; 3], bool)>,
}

struct Card {
    id: u64,
    path: PathBuf,
    manager: DrmOutputManager<Allocator, Exporter, (), DrmDeviceFd>,
    /// Draws the copies; the main card has none and uses the renderer that everything shares.
    renderer: Option<GlesRenderer>,
    screens: Vec<Screen>,
    /// Everything plugged in, also what is not in use.
    found: Vec<connector::Info>,
    /// Still shows what the login screen left.
    kept: bool,
}

impl Card {
    /// Clears the screens, for when what is there cannot simply be replaced.
    fn begin_anew(&mut self) {
        self.kept = false;
        info!("{} starts anew", self.path.display());
        if let Err(err) = self.manager.device_mut().reset_state() {
            warn!("could not clear {}: {err}", self.path.display());
        }
    }
}

pub struct Hardware {
    session: LibSeatSession,
    pub renderer: GlesRenderer,
    /// The main card comes first.
    cards: Vec<Card>,
    keyboards: Vec<Device>,
}

impl Hardware {
    pub fn redraw(&mut self, handle: &LoopHandle<'static, Snowy>) {
        for card in &mut self.cards {
            for screen in &mut card.screens {
                match &mut screen.drawing {
                    Drawing::Idle => {
                        screen.drawing = Drawing::Queued;
                        let (id, crtc) = (card.id, screen.crtc);
                        handle.insert_idle(move |state| draw(state, id, crtc));
                    }
                    Drawing::Showing { again } => *again = true,
                    Drawing::Queued | Drawing::Paused => {}
                }
            }
        }
    }

    /// Another hold on the connection to each card that shows something.
    pub fn connections(&self) -> Vec<OwnedFd> {
        let cards = self.cards.iter().filter(|card| !card.screens.is_empty());
        cards.filter_map(|card| card.manager.device().device_fd().as_fd().try_clone_to_owned().ok()).collect()
    }

    fn screen(&mut self, card: u64, crtc: crtc::Handle) -> Option<&mut Screen> {
        self.cards.iter_mut().find(|c| c.id == card)?.screens.iter_mut().find(|s| s.crtc == crtc)
    }

    pub fn screen_infos(&self) -> Vec<ScreenInfo> {
        let mut infos = Vec::new();
        for (card, connector) in self.cards.iter().flat_map(|card| card.found.iter().map(move |c| (card, c))) {
            let name = name_of(connector);
            let open = card.screens.iter().find(|s| s.connector == connector.handle());
            let mut pictures: Vec<Picture> = connector.modes().iter().filter(|m| usable(m)).map(picture).collect();
            pictures.sort_by(|a, b| b.cmp(a));
            pictures.dedup();
            infos.push(ScreenInfo {
                title: monitor_name(&name).map(|(make, model)| format!("{make} {model}")).unwrap_or_default(),
                name,
                on: open.is_some(),
                place: (0, 0),
                picture: picture(&open.map_or(usual_mode(connector), |s| s.mode)),
                pictures,
                size: open.and_then(|s| s.output.current_mode()).map(|m| (m.size.w, m.size.h)).unwrap_or_default(),
                scale: 1.0,
                scales: Vec::new(),
                turn: 0,
                hdr: edid_of(&name_of(connector)).is_some_and(|edid| shows_hdr(&edid)),
            });
        }
        infos.sort_by_key(|s| !built_in(&s.name));
        infos
    }

    /// Scales and turns what the desktop's list of screens does not reach: copies.
    pub fn dress(&mut self, main: Option<&Output>) {
        for card in &mut self.cards {
            for screen in &mut card.screens {
                if let Some(main) = main.filter(|_| screen.mirror) {
                    screen.output.change_current_state(None, Some(main.current_transform()), Some(main.current_scale()), None);
                }
                let Some(copy) = &mut screen.copy else { continue };
                let (scale, turn) = (screen.output.current_scale().fractional_scale(), screen.output.current_transform());
                let mode = Mode::from(screen.mode).size;
                let size = turn.transform_size(mode);
                if !copy.fits(size, scale) {
                    match Copy::new(&mut self.renderer, size, scale) {
                        Ok(new) => *copy = new,
                        Err(err) => error!("could not fit the picture of {}: {err}", screen.output.name()),
                    }
                }
                // The finished picture only has to be turned.
                screen.target.with_compositor(|c| c.set_output_mode_source(OutputModeSource::Static { size: mode, scale: 1.0.into(), transform: turn }));
            }
        }
    }

    /// Fills the color tables of the cards.
    pub fn set_colors(&mut self, white: [f64; 3], profiles: &BTreeMap<String, PathBuf>) {
        for card in &mut self.cards {
            let device = card.manager.device();
            for screen in card.screens.iter_mut().filter(|s| s.drawing != Drawing::Paused) {
                let profile = profiles.get(&screen.output.name());
                if screen.profile.as_ref().map(|(path, _)| path) != profile {
                    screen.profile = profile.map(|path| (path.clone(), crate::night::calibration(path)));
                    // To be set even if it looks the same.
                    screen.colors = screen.colors.map(|_| ([0.0; 3], false));
                }
                let curves = screen.profile.as_ref().and_then(|(_, curves)| curves.as_ref());
                let wish = (white, curves.is_some());
                // Nothing was ever changed, so nothing has to be put back.
                if screen.colors == Some(wish) || (screen.colors.is_none() && wish == ([1.0; 3], false)) {
                    continue;
                }
                let done = device.get_crtc(screen.crtc).and_then(|crtc| {
                    let [red, green, blue] = crate::night::tables(crtc.gamma_length() as usize, white, curves);
                    device.set_gamma(screen.crtc, &red, &green, &blue)
                });
                if let (Err(err), None) = (done, screen.colors) {
                    warn!("the colors of {} cannot be changed: {err}", screen.output.name());
                }
                screen.colors = Some(wish);
            }
        }
    }

    /// Another desktop may have left its own colors.
    fn forget_colors(&mut self) {
        for screen in self.cards.iter_mut().flat_map(|c| &mut c.screens) {
            screen.colors = Some(([0.0; 3], false));
        }
    }

    /// Lights Caps Lock and Num Lock; the kernel leaves that to the program that has the keyboard.
    pub fn show_locks(&mut self, locks: LedState) {
        for keyboard in &mut self.keyboards {
            keyboard.led_update(locks.into());
        }
    }

    fn lights_off(&mut self) {
        for keyboard in &mut self.keyboards {
            keyboard.led_update(Led::empty());
        }
    }

    pub fn switch_terminal(&mut self, number: i32) {
        info!("switching to terminal {number}");
        if let Err(err) = self.session.change_vt(number) {
            warn!("could not switch to terminal {number}: {err}");
        }
    }
}

impl Snowy {
    /// Brings the locks and their lights back after sleep. The keyboard forgets its lights there, while the kernel still
    /// takes them for lit and ignores being told so again: they have to go off first. How soon the keyboard listens
    /// differs, hence more than once.
    fn wake_locks(&mut self, num: bool, caps: bool) {
        let mut waits = [1500, 2500].into_iter();
        let timer = Timer::from_duration(Duration::from_millis(300));
        let mut first = true;
        let started = self.handle.insert_source(timer, move |_, _, state| {
            let mods = state.seat.get_keyboard().map(|k| k.modifier_state()).unwrap_or_default();
            // Later on the user may have pressed the keys.
            let (num, caps) = if std::mem::take(&mut first) { (num, caps) } else { (mods.num_lock, mods.caps_lock) };
            info!("locks after waking up: Num Lock {}, now {num}", mods.num_lock);
            if let Backend::Hardware(hardware) = &mut state.backend {
                hardware.lights_off();
            }
            state.keep_locks(num, caps);
            waits.next().map_or(TimeoutAction::Drop, |wait| TimeoutAction::ToDuration(Duration::from_millis(wait)))
        });
        if let Err(err) = started {
            warn!("could not light the locks again: {err}");
        }
    }
}

/// Every connected screen of a card.
fn connected(drm: &DrmDevice) -> Vec<connector::Info> {
    let Ok(resources) = drm.resource_handles() else { return Vec::new() };
    let mut found: Vec<connector::Info> = resources
        .connectors()
        .iter()
        .filter_map(|c| drm.get_connector(*c, true).ok())
        .filter(|c| c.state() == connector::State::Connected && !c.modes().is_empty())
        .collect();
    found.sort_by_key(|c| c.interface() != connector::Interface::EmbeddedDisplayPort);
    found
}

fn name_of(connector: &connector::Info) -> String {
    format!("{}-{}", connector.interface().as_str(), connector.interface_id())
}

fn usable(mode: &DrmMode) -> bool {
    !mode.flags().contains(ModeFlags::INTERLACE)
}

fn picture(mode: &DrmMode) -> Picture {
    let mode = Mode::from(*mode);
    (mode.size.w, mode.size.h, mode.refresh)
}

/// What the monitor likes best.
fn usual_mode(connector: &connector::Info) -> DrmMode {
    *connector.modes().iter().find(|m| m.mode_type().contains(ModeTypeFlags::PREFERRED)).unwrap_or(&connector.modes()[0])
}

/// Which screens are on, how, and whether they only repeat the main one.
fn plan(layout: &Layout, found: &[&connector::Info]) -> HashMap<String, (DrmMode, bool)> {
    let names: Vec<String> = found.iter().map(|c| name_of(c)).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let (main, alone) = (layout.main_of(&names), layout.alone(&names));
    let chosen = |c: &connector::Info| {
        let wish = layout.pictures.get(&name_of(c));
        wish.and_then(|wish| c.modes().iter().find(|m| usable(m) && picture(m) == *wish)).copied().unwrap_or_else(|| usual_mode(c))
    };
    let main_size = found.iter().find(|c| Some(name_of(c).as_str()) == main).map(|c| chosen(c).size());
    let mut plans = HashMap::new();
    for connector in found {
        let name = name_of(connector);
        let is_main = Some(name.as_str()) == main;
        let mode = match layout.show {
            Show::Only if Some(name.as_str()) != alone => continue,
            Show::Duplicate if !is_main => {
                let same = connector.modes().iter().filter(|m| usable(m) && Some(m.size()) == main_size);
                same.max_by_key(|m| m.vrefresh()).copied().unwrap_or_else(|| usual_mode(connector))
            }
            _ => chosen(connector),
        };
        plans.insert(name, (mode, layout.show == Show::Duplicate && !is_main));
    }
    plans
}

/// A part of the card that can drive a screen and is not in use.
fn free_crtc(drm: &DrmDevice, connector: &connector::Info, used: &[crtc::Handle]) -> Option<crtc::Handle> {
    let resources = drm.resource_handles().ok()?;
    connector.encoders().iter().find_map(|encoder| {
        let encoder = drm.get_encoder(*encoder).ok()?;
        resources.filter_crtcs(encoder.possible_crtcs()).into_iter().find(|c| !used.contains(c))
    })
}

/// Whether a card already shows a picture on exactly the screens it should, in the same way.
fn as_planned(card: &Card, plans: &HashMap<String, (DrmMode, bool)>) -> bool {
    let drm = card.manager.device();
    let mut used = Vec::new();
    for connector in &card.found {
        let Some((mode, _)) = plans.get(&name_of(connector)) else { continue };
        let Some(crtc) = free_crtc(drm, connector, &used) else { return false };
        let encoder = connector.current_encoder().and_then(|encoder| drm.get_encoder(encoder).ok());
        let same = |now: DrmMode| (now.size(), now.clock(), now.hsync(), now.vsync()) == (mode.size(), mode.clock(), mode.hsync(), mode.vsync());
        let shows = drm.get_crtc(crtc).ok().and_then(|crtc| crtc.mode()).is_some_and(same);
        if encoder.and_then(|encoder| encoder.crtc()) != Some(crtc) || !shows {
            return false;
        }
        used.push(crtc);
    }
    // And nothing on any other.
    let Ok(resources) = drm.resource_handles() else { return false };
    resources.crtcs().iter().all(|c| used.contains(c) || drm.get_crtc(*c).is_ok_and(|c| c.mode().is_none()))
}

/// Opens a graphics card with a renderer of its own. `kept` leaves on the screens what is there.
fn open_card(session: &mut LibSeatSession, handle: &LoopHandle<'static, Snowy>, path: &Path, kept: bool) -> Result<(Card, DrmNode)> {
    info!("using {}", path.display());
    let id = stat(path)?.st_rdev;
    let fd = session.open(path, OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK)?;
    let fd = DrmDeviceFd::new(DeviceFd::from(fd));
    let (drm, events) = DrmDevice::new(fd.clone(), !kept)?;
    let gbm = GbmDevice::new(fd)?;
    // SAFETY: the display is created once, from a device that stays open for as long as the renderer.
    let renderer = unsafe { GlesRenderer::new(EGLContext::new(&EGLDisplay::new(gbm.clone())?)?)? };
    let node = DrmNode::from_path(path)?;
    let render_node = node.node_with_type(NodeType::Render).and_then(std::result::Result::ok).unwrap_or(node);
    let manager = DrmOutputManager::new(
        drm,
        GbmAllocator::new(gbm.clone(), GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT),
        GbmFramebufferExporter::new(gbm.clone(), Some(render_node)),
        Some(gbm),
        FORMATS,
        renderer.egl_context().dmabuf_render_formats().clone(),
    );
    handle.insert_source(events, move |event, _, state| match event {
        DrmEvent::VBlank(crtc) => {
            if let Backend::Hardware(hardware) = &mut state.backend {
                if let Some(Err(err)) = hardware.screen(id, crtc).map(|s| s.target.frame_submitted()) {
                    warn!("the last picture was not shown: {err}");
                }
            }
            shown(state, id, crtc);
        }
        DrmEvent::Error(err) => error!("graphics card: {err}"),
    })?;
    Ok((Card { id, path: path.to_owned(), manager, renderer: Some(renderer), screens: Vec::new(), found: Vec::new(), kept }, render_node))
}

/// Starts showing a picture on a screen. `main` is the renderer that everything shares.
fn open_screen(card: &mut Card, main: &mut GlesRenderer, connector: &connector::Info, mode: DrmMode, mirror: bool) -> Result<Screen> {
    let used: Vec<crtc::Handle> = card.screens.iter().map(|s| s.crtc).collect();
    let crtc = free_crtc(card.manager.device(), connector, &used).ok_or("the graphics card cannot drive another screen")?;
    let name = name_of(connector);
    info!("screen {name}: {:?} at {} Hz", mode.size(), mode.vrefresh());

    let (w, h) = connector.size().unwrap_or_default();
    let (make, model) = monitor_name(&name).unwrap_or_else(|| (String::new(), "Display".into()));
    let output = Output::new(
        name,
        PhysicalProperties {
            size: (w as i32, h as i32).into(),
            subpixel: connector.subpixel().into(),
            make,
            model,
        },
    );
    let wl_mode = Mode::from(mode);
    output.set_preferred(Mode::from(usual_mode(connector)));
    output.change_current_state(Some(wl_mode), None, None, None);

    let size: Size<i32, Physical> = wl_mode.size;
    let copy = card.renderer.is_some().then(|| Copy::new(main, size, 1.0)).transpose()?;
    let target = card.manager.initialize_output::<_, Element>(
        crtc,
        mode,
        &[connector.handle()],
        &output,
        None,
        card.renderer.as_mut().unwrap_or(main),
        &DrmOutputRenderElements::default(),
    )?;
    let frame = Duration::from_secs_f64(1000.0 / f64::from(wl_mode.refresh.max(1000)));
    Ok(Screen { crtc, connector: connector.handle(), target, output, mode, mirror, frame, drawing: Drawing::Idle, copy, profile: None, colors: None })
}

/// Clears those cards whose picture from the login screen cannot simply be replaced.
fn take_over(state: &mut Snowy) {
    let layout = state.layout.clone();
    let Backend::Hardware(hardware) = &mut state.backend else { return };
    for card in &mut hardware.cards {
        card.found = connected(card.manager.device());
    }
    let plans = plan(&layout, &hardware.cards.iter().flat_map(|c| &c.found).collect::<Vec<_>>());
    for card in &mut hardware.cards {
        if as_planned(card, &plans) {
            info!("{} keeps the picture of the login screen", card.path.display());
        } else {
            card.begin_anew();
        }
    }
}

/// Clears the cards that could not open every screen on top of the old picture. Returns whether to try once more.
fn again(state: &mut Snowy) -> bool {
    let layout = state.layout.clone();
    let Backend::Hardware(hardware) = &mut state.backend else { return false };
    let plans = plan(&layout, &hardware.cards.iter().flat_map(|c| &c.found).collect::<Vec<_>>());
    let mut any = false;
    for card in hardware.cards.iter_mut().filter(|card| card.kept) {
        if card.screens.len() < card.found.iter().filter(|c| plans.contains_key(&name_of(c))).count() {
            card.begin_anew();
            any = true;
        }
    }
    any
}

/// Opens screens that were plugged in and forgets those that are gone.
pub fn scan(state: &mut Snowy, only: Option<u64>) {
    let layout = state.layout.clone();
    let Backend::Hardware(hardware) = &mut state.backend else { return };
    let (mut added, mut removed) = (Vec::new(), Vec::new());
    for card in hardware.cards.iter_mut().filter(|c| only.is_none_or(|id| c.id == id)) {
        card.found = connected(card.manager.device());
    }
    let plans = plan(&layout, &hardware.cards.iter().flat_map(|c| &c.found).collect::<Vec<_>>());
    // First off, then on: a screen may need what another one gives up.
    for card in &mut hardware.cards {
        let found = &card.found;
        card.screens.retain(|screen| {
            let plan = found.iter().find(|c| c.handle() == screen.connector).and_then(|c| plans.get(&name_of(c)));
            let stays = plan.is_some_and(|(mode, mirror)| *mode == screen.mode && *mirror == screen.mirror);
            if !stays {
                removed.push(screen.output.clone());
            }
            stays
        });
    }
    for card in &mut hardware.cards {
        for connector in &card.found.clone() {
            let Some((mode, mirror)) = plans.get(&name_of(connector)).copied() else { continue };
            if card.screens.iter().any(|s| s.connector == connector.handle()) {
                continue;
            }
            match open_screen(card, &mut hardware.renderer, connector, mode, mirror) {
                Ok(screen) => {
                    if !mirror {
                        added.push(screen.output.clone());
                    }
                    card.screens.push(screen);
                }
                // The other screens still work.
                Err(err) => error!("could not use a screen on {}: {err}", card.path.display()),
            }
        }
    }
    if added.is_empty() && removed.is_empty() {
        state.dress_screens();
        // One that stays off may have come or gone.
        state.tell_screens();
        return;
    }
    for output in &removed {
        info!("screen {} is gone", output.name());
        for layer in smithay::desktop::layer_map_for_output(output).layers() {
            layer.layer_surface().send_close();
        }
        state.space.unmap_output(output);
        state.remove_global_of(output);
    }
    for output in &added {
        let global = output.create_global::<Snowy>(&state.display);
        state.output_globals.push((output.clone(), global));
        // Beside the others until `arrange_screens` finds its place.
        let x = state.space.outputs().filter_map(|o| state.space.output_geometry(o)).map(|g| g.loc.x + g.size.w).max();
        state.space.map_output(output, (x.unwrap_or(0), 0));
    }
    state.arrange_screens();
    if let Some(pointer) = state.seat.get_pointer() {
        let at = pointer.current_location();
        if state.output_at(at).is_none() {
            let screen = state.screen().to_f64();
            pointer.set_location(screen.loc + smithay::utils::Point::from((screen.size.w / 2.0, screen.size.h / 2.0)));
        }
    }
}

pub fn init(event_loop: &EventLoop<'static, Snowy>, state: &mut Snowy, kept: bool) -> Result<()> {
    let handle = event_loop.handle();
    let (mut session, notifier) = LibSeatSession::new()?;
    let seat = session.seat();
    let path: PathBuf = match std::env::var_os("SNOWY_CARD") {
        Some(path) => path.into(),
        None => primary_gpu(&seat)?.ok_or("no graphics card found")?,
    };
    let (mut main, render_node) = open_card(&mut session, &handle, &path, kept)?;
    let renderer = main.renderer.take().ok_or("the graphics card cannot draw")?;
    state.shm_state.update_formats(renderer.shm_formats());
    let feedback = DmabufFeedbackBuilder::new(render_node.dev_id(), renderer.dmabuf_formats()).build()?;
    state.dmabuf_state.create_global_with_default_feedback::<Snowy>(&state.display, &feedback);

    let mut cards = vec![main];
    // SNOWY_ONE_CARD=1 leaves other cards alone, in case one of them makes trouble.
    if std::env::var_os("SNOWY_ONE_CARD").is_none() {
        for other in all_gpus(&seat)?.into_iter().filter(|p| *p != path) {
            match open_card(&mut session, &handle, &other, kept) {
                Ok((card, _)) => cards.push(card),
                Err(err) => warn!("not using {}: {err}", other.display()),
            }
        }
    }
    state.backend = Backend::Hardware(Box::new(Hardware { session: session.clone(), renderer, cards, keyboards: Vec::new() }));
    if kept {
        take_over(state);
    }
    scan(state, None);
    if kept && again(state) {
        scan(state, None);
    }
    if state.output().is_none() {
        return Err("no screen is connected".into());
    }

    let mut libinput = Libinput::new_with_udev::<LibinputSessionInterface<LibSeatSession>>(session.clone().into());
    libinput.udev_assign_seat(&seat).map_err(|()| "could not open the keyboard and mouse")?;
    handle.insert_source(LibinputInputBackend::new(libinput.clone()), |mut event, _, state| {
        match &mut event {
            InputEvent::DeviceAdded { device } => {
                state.devices.add(device.clone());
                if device.has_capability(DeviceCapability::Keyboard) {
                    // A keyboard plugged in later shows the locks that are already on.
                    if let Some(keyboard) = state.seat.get_keyboard() {
                        device.led_update(keyboard.led_state().into());
                    }
                    if let Backend::Hardware(hardware) = &mut state.backend {
                        hardware.keyboards.push(device.clone());
                    }
                }
            }
            InputEvent::DeviceRemoved { device } => {
                state.devices.remove(device);
                if let Backend::Hardware(hardware) = &mut state.backend {
                    hardware.keyboards.retain(|k| k != device);
                }
            }
            _ => {}
        }
        state.input(event);
    })?;

    // Num Lock and Caps Lock before the computer went to sleep.
    let mut locks = None;
    handle.insert_source(notifier, move |event, (), state| {
        let Backend::Hardware(hardware) = &mut state.backend else { return };
        match event {
            SessionEvent::PauseSession => {
                info!("another session is in front");
                locks = state.seat.get_keyboard().map(|k| k.modifier_state()).map(|mods| (mods.num_lock, mods.caps_lock));
                libinput.suspend();
                for card in &mut hardware.cards {
                    card.manager.pause();
                    card.screens.iter_mut().for_each(|s| s.drawing = Drawing::Paused);
                }
            }
            SessionEvent::ActivateSession => {
                info!("back in front");
                if libinput.resume().is_err() {
                    error!("could not reopen the keyboard and mouse");
                }
                for card in &mut hardware.cards {
                    if let Err(err) = card.manager.activate(false) {
                        error!("could not take the screens of {} back: {err}", card.path.display());
                    }
                    card.screens.iter_mut().for_each(|s| s.drawing = Drawing::Idle);
                }
                hardware.forget_colors();
                // Screens may have come or gone in the meantime.
                scan(state, None);
                state.apply_colors();
                state.redraw();
                if let Some((num, caps)) = locks.take() {
                    state.wake_locks(num, caps);
                }
            }
        }
    })?;

    handle.insert_source(UdevBackend::new(&seat)?, |event, _, state| {
        if let UdevEvent::Changed { device_id } = event {
            // While another session is in front, coming back looks at the screens anyway.
            let paused = matches!(&state.backend, Backend::Hardware(h)
                if h.cards.iter().flat_map(|c| &c.screens).any(|s| s.drawing == Drawing::Paused));
            if !paused {
                scan(state, Some(device_id));
            }
        }
    })?;

    let screen = state.screen().to_f64();
    if let Some(pointer) = state.seat.get_pointer() {
        pointer.set_location(screen.loc + smithay::utils::Point::from((screen.size.w / 2.0, screen.size.h / 2.0)));
    }
    state.redraw();
    Ok(())
}

/// The picture is on the screen, or would be by now: draw the next one if anything changed.
fn shown(state: &mut Snowy, card: u64, crtc: crtc::Handle) {
    let Backend::Hardware(hardware) = &mut state.backend else { return };
    let Some(screen) = hardware.screen(card, crtc) else { return };
    if let Drawing::Showing { again } = screen.drawing {
        screen.drawing = Drawing::Idle;
        if again {
            state.redraw();
        }
    }
}

fn draw(state: &mut Snowy, card: u64, crtc: crtc::Handle) {
    let main = state.output();
    if let Backend::Hardware(hardware) = &mut state.backend {
        let shown = hardware.screen(card, crtc).map(|s| main.filter(|_| s.mirror).unwrap_or_else(|| s.output.clone()));
        if shown.is_some_and(|output| state.awaited(&output)) {
            // What the login screen left stays until there is something to replace it.
            if let Backend::Hardware(hardware) = &mut state.backend {
                if let Some(screen) = hardware.screen(card, crtc).filter(|s| s.drawing == Drawing::Queued) {
                    screen.drawing = Drawing::Idle;
                }
            }
            return;
        }
    }
    // Taken out, so that the rest of the state can be read while drawing.
    let mut backend = std::mem::replace(&mut state.backend, Backend::Starting);
    let mut drawn = None;
    if let Backend::Hardware(hardware) = &mut backend {
        let Hardware { renderer, cards, .. } = &mut **hardware;
        if let Some(card) = cards.iter_mut().find(|c| c.id == card) {
            let mut failed = false;
            // Later on, a picture that fails has other reasons.
            let kept = card.kept && state.started.elapsed() < Duration::from_secs(15);
            let Card { screens, renderer: own, .. } = &mut *card;
            if let Some(screen) = screens.iter_mut().find(|s| s.crtc == crtc && s.drawing == Drawing::Queued) {
                let queued = draw_screen(state, renderer, own.as_mut(), screen).unwrap_or_else(|err| {
                    warn!("could not draw on {}: {err}", screen.output.name());
                    failed = true;
                    false
                });
                screen.drawing = Drawing::Showing { again: state.moving() };
                if failed && kept {
                    screen.drawing = Drawing::Showing { again: true };
                }
                drawn = Some((queued, screen.frame, screen.output.clone()));
            }
            if failed && kept {
                card.begin_anew();
            }
        }
    }
    state.backend = backend;
    let Some((queued, frame, output)) = drawn else { return };
    if !queued {
        // Nothing will report back, and programs waiting for their turn must not spin faster than the screen.
        let timer = state.handle.insert_source(Timer::from_duration(frame), move |_, _, state| {
            shown(state, card, crtc);
            TimeoutAction::Drop
        });
        if let Err(err) = timer {
            error!("could not wait for the next picture: {err}");
        }
    }
    state.send_frames(&output);
}

/// Returns whether there is a new picture, which the card reports once it is on the screen.
fn draw_screen(state: &mut Snowy, main: &mut GlesRenderer, own: Option<&mut GlesRenderer>, screen: &mut Screen) -> Result<bool> {
    let shown = state.output().filter(|_| screen.mirror).unwrap_or_else(|| screen.output.clone());
    // In one piece, so that nothing is left behind that the session does not know of.
    let flags = if state.leaving { FrameFlags::empty() } else { FrameFlags::DEFAULT };
    let elements = state.scene().elements(main, &shown, true);
    let empty = match (&mut screen.copy, own) {
        (Some(copy), Some(own)) => {
            let picture = copy.draw(main, own, &elements)?;
            screen.target.render_frame(own, &[picture], BACKGROUND, flags)?.is_empty
        }
        _ => screen.target.render_frame(main, &elements, BACKGROUND, flags)?.is_empty,
    };
    if !empty {
        screen.target.queue_frame(())?;
    }
    Ok(!empty)
}

/// Maker and model of the monitor at a connector, from what it says about itself.
fn monitor_name(connector: &str) -> Option<(String, String)> {
    read_edid(&edid_of(connector)?)
}

/// What a monitor says about itself.
fn edid_of(connector: &str) -> Option<Vec<u8>> {
    let cards = std::fs::read_dir("/sys/class/drm").ok()?.flatten();
    let mut own = cards.filter(|c| c.file_name().to_string_lossy().split_once('-').is_some_and(|(_, name)| name == connector));
    own.find_map(|card| std::fs::read(card.path().join("edid")).ok().filter(|edid| !edid.is_empty()))
}

/// Whether one of the extensions names the brightness curve of HDR10.
fn shows_hdr(edid: &[u8]) -> bool {
    edid.chunks_exact(128).skip(1).filter(|block| block[0] == 2).any(|block| {
        let (mut at, end) = (4, usize::from(block[2]).min(127));
        while at < end {
            let (kind, length) = (block[at] >> 5, usize::from(block[at] & 31));
            // An extended block, number 6, about HDR.
            if kind == 7 && length >= 2 && block.get(at + 1) == Some(&6) && block.get(at + 2).is_some_and(|curves| curves & 4 != 0) {
                return true;
            }
            at += length + 1;
        }
        false
    })
}

fn read_edid(edid: &[u8]) -> Option<(String, String)> {
    if edid.len() < 128 || !edid.starts_with(&[0, 255, 255, 255, 255, 255, 255, 0]) {
        return None;
    }
    // Three letters of five bits each.
    let packed = u16::from_be_bytes([edid[8], edid[9]]);
    let letter = |shift: u16| char::from(b'@' + ((packed >> shift) & 31) as u8);
    let code: String = [letter(10), letter(5), letter(0)].iter().collect();
    let make = match code.as_str() {
        "ACR" => "Acer",
        "AUS" => "ASUS",
        "BNQ" => "BenQ",
        "DEL" => "Dell",
        "GSM" => "LG",
        "HPN" | "HWP" => "HP",
        "LEN" => "Lenovo",
        "PHL" => "Philips",
        "SAM" => "Samsung",
        "VSC" => "ViewSonic",
        other => other,
    };
    // One of the four descriptions of 18 bytes may be the name.
    let name = edid[54..126].chunks_exact(18).find(|part| part.starts_with(&[0, 0, 0, 0xfc]))?;
    let name: String = name[5..].iter().take_while(|b| **b != b'\n').filter(|b| (32..127).contains(*b)).map(|b| char::from(*b)).collect();
    let model = name.trim();
    // Some repeat the maker in the name.
    let model = model.get(..make.len()).filter(|start| start.eq_ignore_ascii_case(make)).map_or(model, |_| model[make.len()..].trim());
    (!model.is_empty()).then(|| (make.to_owned(), model.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_monitor_tells_its_name() {
        let mut edid = [0_u8; 128];
        edid[..8].copy_from_slice(&[0, 255, 255, 255, 255, 255, 255, 0]);
        // A, C, R
        edid[8..10].copy_from_slice(&(1_u16 << 10 | 3 << 5 | 18).to_be_bytes());
        edid[72..90].copy_from_slice(b"\0\0\0\xfc\0Acer G236HL\n ");
        assert_eq!(read_edid(&edid), Some(("Acer".into(), "G236HL".into())));
        assert_eq!(read_edid(&[]), None);
    }

    #[test]
    fn hdr_is_found_in_the_extension() {
        let mut edid = [0_u8; 256];
        (edid[128], edid[130]) = (2, 10);
        // Two bytes about sound, then the block about HDR.
        edid[132..139].copy_from_slice(&[2 | 1 << 5, 0, 0, 3 | 7 << 5, 6, 0b0101, 1]);
        assert!(shows_hdr(&edid));
        edid[137] = 1;
        assert!(!shows_hdr(&edid) && !shows_hdr(&edid[..128]) && !shows_hdr(&[]));
    }
}
