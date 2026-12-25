//! Windows: placing, activating, minimizing, maximizing and snapping them.

use smithay::desktop::Window;
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Logical, Point, Rectangle, Size};
use smithay::wayland::compositor::with_states;
use smithay::wayland::shell::wlr_layer::Layer;
use smithay::output::Output;
use smithay::reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as Decoration;
use smithay::wayland::shell::xdg::{SurfaceCachedState, XdgToplevelSurfaceData};

use crate::frame::{with_title, Part, TITLE};
use crate::state::{Hit, Snowy};
use crate::x11;

type Rect = Rectangle<i32, Logical>;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Mode {
    #[default]
    Normal,
    Maximized,
    Fullscreen,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Mode {
    /// Where the window goes; `None` leaves it to the window.
    pub fn place(self, area: Rect, screen: Rect) -> Option<Rect> {
        let (w, h) = (area.size.w / 2, area.size.h / 2);
        let part = |x: i32, y: i32, w: i32, h: i32| Some(Rect::new(area.loc + Point::from((x, y)), (w, h).into()));
        // An odd pixel goes to the right and bottom parts, so nothing shows through.
        let (rest_w, rest_h) = (area.size.w - w, area.size.h - h);
        match self {
            Mode::Normal => None,
            Mode::Maximized => Some(area),
            Mode::Fullscreen => Some(screen),
            Mode::Left => part(0, 0, w, area.size.h),
            Mode::Right => part(w, 0, rest_w, area.size.h),
            Mode::TopLeft => part(0, 0, w, h),
            Mode::TopRight => part(w, 0, rest_w, h),
            Mode::BottomLeft => part(0, h, w, rest_h),
            Mode::BottomRight => part(w, h, rest_w, rest_h),
        }
    }

    /// Super with an arrow key: `None` minimizes the window.
    pub fn next(self, direction: Direction) -> Option<Mode> {
        use Direction::*;
        Some(match (self, direction) {
            (Mode::Fullscreen, _) => Mode::Fullscreen,
            (Mode::Right, Left) | (Mode::Left, Right) => Mode::Normal,
            (Mode::TopRight, Left) => Mode::TopLeft,
            (Mode::TopLeft, Right) => Mode::TopRight,
            (Mode::BottomRight, Left) => Mode::BottomLeft,
            (Mode::BottomLeft, Right) => Mode::BottomRight,
            (Mode::Left, Up) => Mode::TopLeft,
            (Mode::Right, Up) => Mode::TopRight,
            (Mode::Left, Down) => Mode::BottomLeft,
            (Mode::Right, Down) => Mode::BottomRight,
            (Mode::BottomLeft, Up) | (Mode::TopLeft, Down) => Mode::Left,
            (Mode::BottomRight, Up) | (Mode::TopRight, Down) => Mode::Right,
            (_, Left) => Mode::Left,
            (_, Right) => Mode::Right,
            (_, Up) => Mode::Maximized,
            (Mode::Maximized, Down) => Mode::Normal,
            (_, Down) => return None,
        })
    }

    /// What dropping a dragged window at a point of the screen does.
    pub fn for_drop(at: Point<f64, Logical>, screen: Rect) -> Mode {
        const EDGE: f64 = 6.0;
        let (x, y) = (at.x - screen.loc.x as f64, at.y - screen.loc.y as f64);
        let (w, h) = (screen.size.w as f64, screen.size.h as f64);
        let (top, bottom) = (y < h / 5.0, y > h * 4.0 / 5.0);
        if x <= EDGE {
            if top { Mode::TopLeft } else if bottom { Mode::BottomLeft } else { Mode::Left }
        } else if x >= w - 1.0 - EDGE {
            if top { Mode::TopRight } else if bottom { Mode::BottomRight } else { Mode::Right }
        } else if y <= EDGE {
            Mode::Maximized
        } else {
            Mode::Normal
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

pub struct Entry {
    pub id: u32,
    pub window: Window,
    pub mode: Mode,
    /// The mode to return to when leaving full screen.
    pub before_fullscreen: Mode,
    /// The names of the screens it fills when it is full screen, if it asked for certain ones.
    pub span: Vec<String>,
    /// Whether xwayland-satellite knows on which screen the window begins since it last changed its size.
    pub begins: bool,
    /// Place and size while neither maximized nor snapped.
    pub normal: Rect,
    pub minimized: bool,
    /// Where it was before it was minimized.
    pub at: Point<i32, Logical>,
}

impl Entry {
    fn surface(&self) -> Option<&WlSurface> {
        self.window.toplevel().map(|t| t.wl_surface())
    }
}

/// Title and application ID, as the program gave them.
pub fn names(window: &Window) -> (String, String) {
    window
        .toplevel()
        .and_then(|toplevel| {
            with_states(toplevel.wl_surface(), |states| {
                let data = states.data_map.get::<XdgToplevelSurfaceData>()?.lock().ok()?;
                Some((data.title.clone().unwrap_or_default(), data.app_id.clone().unwrap_or_default()))
            })
        })
        .unwrap_or_default()
}

/// Whether the desktop draws the title bar, as agreed with the program.
pub fn decorated(window: &Window) -> bool {
    window.toplevel().is_some_and(|t| t.with_pending_state(|s| s.decoration_mode) == Some(Decoration::ServerSide))
}

pub fn resizable(window: &Window) -> bool {
    let Some(toplevel) = window.toplevel() else { return false };
    with_states(toplevel.wl_surface(), |states| {
        let mut state = states.cached_state.get::<SurfaceCachedState>();
        let (min, max) = (state.current().min_size, state.current().max_size);
        min.w == 0 || min.h == 0 || min != max
    })
}

/// How much of a window's place its title bar takes.
fn title_height(window: &Window, mode: Mode) -> i32 {
    if mode != Mode::Fullscreen && decorated(window) { TITLE } else { 0 }
}

/// Where a window's content goes in a mode, on one screen.
fn place_content(window: &Window, mode: Mode, area: Rect, screen: Rect) -> Option<Rect> {
    let mut rect = mode.place(area, screen)?;
    let title = title_height(window, mode);
    rect.loc.y += title;
    rect.size.h -= title;
    Some(rect)
}

/// The content of a window below its title bar, moved and if necessary shrunk to fit the area.
fn into_view(content: Rect, title: i32, area: Rect) -> Rect {
    let mut rect = content;
    rect.size.w = rect.size.w.min(area.size.w);
    rect.size.h = rect.size.h.min(area.size.h - title);
    rect.loc.x = rect.loc.x.min(area.loc.x + area.size.w - rect.size.w).max(area.loc.x);
    rect.loc.y = rect.loc.y.min(area.loc.y + area.size.h - rect.size.h).max(area.loc.y + title);
    rect
}

fn configure(window: &Window, mode: Mode, size: Option<Size<i32, Logical>>) {
    let Some(toplevel) = window.toplevel() else { return };
    toplevel.with_pending_state(|state| {
        for s in [State::Maximized, State::Fullscreen, State::TiledLeft, State::TiledRight, State::TiledTop, State::TiledBottom] {
            state.states.unset(s);
        }
        let set: &[State] = match mode {
            Mode::Normal => &[],
            Mode::Maximized => &[State::Maximized],
            Mode::Fullscreen => &[State::Fullscreen],
            _ => &[State::TiledLeft, State::TiledRight, State::TiledTop, State::TiledBottom],
        };
        for s in set {
            state.states.set(*s);
        }
        state.size = size;
    });
    if toplevel.is_initial_configure_sent() {
        toplevel.send_pending_configure();
    }
}

impl Snowy {
    pub fn entry(&self, id: u32) -> Option<&Entry> {
        self.windows.iter().find(|e| e.id == id)
    }

    fn entry_mut(&mut self, id: u32) -> Option<&mut Entry> {
        self.windows.iter_mut().find(|e| e.id == id)
    }

    pub fn id_of(&self, surface: &WlSurface) -> Option<u32> {
        self.windows.iter().find(|e| e.surface() == Some(surface)).map(|e| e.id)
    }

    pub fn id_of_window(&self, window: &Window) -> Option<u32> {
        self.windows.iter().find(|e| e.window == *window).map(|e| e.id)
    }

    /// Shows a window for the first time, now that its size is known.
    pub fn show_new(&mut self, window: Window) {
        let output = self.output_at_pointer();
        let area = self.area_of(output.as_ref());
        let size = window.geometry().size;
        let title = title_height(&window, Mode::Normal);
        let parent = window.toplevel().and_then(|t| t.parent()).and_then(|p| self.id_of(&p));
        let around = parent
            .and_then(|id| self.entry(id))
            .and_then(|e| self.space.element_geometry(&e.window))
            .unwrap_or(area);
        // Windows after the first one are shifted, so they do not hide each other exactly.
        let shift = if parent.is_some() { 0 } else { (self.windows.len() % 8) as i32 * 28 };
        let mut loc = around.loc + Point::from(((around.size.w - size.w) / 2 + shift, (around.size.h - size.h + title) / 2 + shift));
        loc.x = loc.x.min(area.loc.x + area.size.w - size.w).max(area.loc.x);
        loc.y = loc.y.min(area.loc.y + area.size.h - size.h).max(area.loc.y + title);

        // A program may ask to be maximized before it shows anything.
        let mode = window.toplevel().map_or(Mode::Normal, |toplevel| {
            toplevel.with_pending_state(|state| {
                if state.states.contains(State::Fullscreen) {
                    Mode::Fullscreen
                } else if state.states.contains(State::Maximized) {
                    Mode::Maximized
                } else {
                    Mode::Normal
                }
            })
        });
        let mut normal = Rect::new(loc, size);
        if mode != Mode::Normal {
            // It never had a size of its own; pick one to restore it to.
            normal = Rect::new(
                area.loc + Point::from((area.size.w / 8, area.size.h / 8)),
                (area.size.w * 3 / 4, area.size.h * 3 / 4).into(),
            );
        }
        let id = self.next_id;
        self.next_id += 1;
        let at = place_content(&window, mode, area, self.screen_of(output.as_ref())).map_or(loc, |r| r.loc);
        self.windows.push(Entry {
            id,
            window: window.clone(),
            mode,
            before_fullscreen: Mode::Normal,
            span: Vec::new(),
            begins: true,
            normal,
            minimized: false,
            at,
        });
        // It may have asked to be maximized in a way that only the X server knows.
        x11::ask(&self.display, &window);
        self.space.map_element(window, at, false);
        self.activate(id);
    }

    pub fn forget(&mut self, surface: &WlSurface) {
        self.waiting.retain(|w| w.toplevel().is_none_or(|t| t.wl_surface() != surface));
        let Some(id) = self.id_of(surface) else { return };
        if let Some(index) = self.windows.iter().position(|e| e.id == id) {
            let entry = self.windows.remove(index);
            self.space.unmap_elem(&entry.window);
            self.frames.forget(id);
        }
        if self.active == Some(id) {
            self.activate_top();
        }
        if let Some((order, selected)) = &mut self.switching {
            if let Some(index) = order.iter().position(|o| *o == id) {
                order.remove(index);
                *selected = if index < *selected { *selected - 1 } else { (*selected).min(order.len().saturating_sub(1)) };
                if order.is_empty() { self.end_switching(false) } else { self.tell_switching() }
            }
        }
        self.redraw();
    }

    /// Brings a window to the front and gives it the keyboard.
    pub fn activate(&mut self, id: u32) {
        let Some(entry) = self.entry_mut(id) else { return };
        let (window, at, was_minimized) = (entry.window.clone(), entry.at, std::mem::take(&mut entry.minimized));
        if was_minimized {
            self.space.map_element(window.clone(), at, false);
        }
        // Also marks every other window as inactive.
        self.space.raise_element(&window, true);
        self.active = Some(id);
        self.focused_layer = None;
        self.configure_all();
        self.refresh_focus();
        self.redraw();
    }

    fn activate_top(&mut self) {
        let top = self.space.elements().next_back().and_then(|w| self.id_of_window(w));
        match top {
            Some(id) => self.activate(id),
            None => self.deactivate(),
        }
    }

    pub fn deactivate(&mut self) {
        self.active = None;
        for window in self.space.elements() {
            window.set_activated(false);
        }
        self.configure_all();
        self.refresh_focus();
        self.redraw();
    }

    fn configure_all(&self) {
        for toplevel in self.windows.iter().filter_map(|e| e.window.toplevel()) {
            toplevel.send_pending_configure();
        }
    }

    pub fn minimize(&mut self, id: u32) {
        let Some(entry) = self.windows.iter_mut().find(|e| e.id == id && !e.minimized) else { return };
        entry.minimized = true;
        entry.at = self.space.element_location(&entry.window).unwrap_or(entry.at);
        let window = entry.window.clone();
        window.set_activated(false);
        self.space.unmap_elem(&window);
        if self.active == Some(id) {
            self.activate_top();
        }
        self.configure_all();
        self.redraw();
    }

    /// A click on the taskbar button: show the window, or hide it if it is already in use.
    pub fn toggle(&mut self, id: u32) {
        if self.active == Some(id) {
            self.minimize(id);
        } else {
            self.activate(id);
        }
    }

    /// Minimizes everything, or brings everything back if nothing is open.
    pub fn show_desktop(&mut self) {
        let open: Vec<u32> = self.space.elements().filter_map(|w| self.id_of_window(w)).collect();
        if open.is_empty() {
            let all: Vec<u32> = self.windows.iter().map(|e| e.id).collect();
            all.into_iter().for_each(|id| self.activate(id));
        } else {
            open.into_iter().for_each(|id| self.minimize(id));
        }
    }

    pub fn close(&self, id: u32) {
        if let Some(toplevel) = self.entry(id).and_then(|e| e.window.toplevel()) {
            toplevel.send_close();
        }
    }

    pub fn set_mode(&mut self, id: u32, mode: Mode) {
        let output = self.entry(id).and_then(|e| self.output_of(e));
        self.set_mode_on(id, mode, output.as_ref());
    }

    /// The same, on a screen of choice.
    pub fn set_mode_on(&mut self, id: u32, mode: Mode, output: Option<&Output>) {
        let area = self.area_of(output);
        let screen = self.entry(id).map_or_else(Rect::default, |e| self.fullscreen_place(e, output));
        let Some(entry) = self.windows.iter_mut().find(|e| e.id == id) else { return };
        if entry.mode == mode {
            return;
        }
        if entry.mode == Mode::Normal {
            entry.normal = self.space.element_geometry(&entry.window).unwrap_or(entry.normal);
        }
        if mode == Mode::Fullscreen {
            entry.before_fullscreen = entry.mode;
        }
        entry.mode = mode;
        entry.begins = false;
        x11::tell(&self.display, &entry.window, mode == Mode::Maximized);
        let rect = place_content(&entry.window, mode, area, screen).unwrap_or(entry.normal);
        entry.at = rect.loc;
        let (window, minimized) = (entry.window.clone(), entry.minimized);
        configure(&window, mode, Some(rect.size));
        if !minimized {
            self.space.map_element(window, rect.loc, false);
        }
        self.redraw();
    }

    /// What a window covers when it is full screen: the screens it asked for, as far as they are there, or the given one.
    fn fullscreen_place(&self, entry: &Entry, output: Option<&Output>) -> Rect {
        let asked = self.space.outputs().filter(|o| entry.span.contains(&o.name())).map(|o| self.screen_of(Some(o)));
        asked.reduce(Rect::merge).unwrap_or_else(|| self.screen_of(output))
    }

    /// xwayland-satellite takes the screen that an X11 window entered last for the one where it begins, which has to be the
    /// first of several. If a new size comes together with a new screen, it also goes on to use the old place, until it hears
    /// the size again. Otherwise the X server would have the pointer in the wrong place.
    pub fn tell_beginnings(&mut self) {
        let waits = |e: &&Entry| !e.begins && !e.minimized;
        // A window on several screens is only on all of them once it has drawn itself in the new size.
        let ready = |e: &&Entry| {
            e.mode != Mode::Fullscreen || e.span.len() < 2 || self.space.element_geometry(&e.window) == Some(self.fullscreen_place(e, None))
        };
        let ready: Vec<u32> = self.windows.iter().filter(waits).filter(ready).map(|e| e.id).collect();
        for id in ready {
            let Some(entry) = self.entry_mut(id) else { continue };
            entry.begins = true;
            let window = entry.window.clone();
            let Some(toplevel) = window.toplevel().filter(|t| x11::is_x11(&self.display, t.wl_surface())) else { continue };
            let start = self.space.element_location(&window).unwrap_or_default();
            if let Some(first) = self.space.outputs().find(|o| self.screen_of(Some(o)).contains(start)) {
                first.leave(toplevel.wl_surface());
                first.enter(toplevel.wl_surface());
            }
            if toplevel.is_initial_configure_sent() {
                toplevel.send_configure();
            }
        }
    }

    /// Notes the screens a window wants to fill when it is full screen, which it may be already.
    pub fn span(&mut self, id: u32, screens: Vec<String>) {
        let Some(entry) = self.windows.iter_mut().find(|e| e.id == id) else { return };
        entry.span = screens;
        entry.begins = false;
        if entry.mode == Mode::Fullscreen {
            self.refit();
        }
    }

    pub fn leave_fullscreen(&mut self, id: u32) {
        if let Some(mode) = self.entry(id).filter(|e| e.mode == Mode::Fullscreen).map(|e| e.before_fullscreen) {
            self.set_mode(id, mode);
        }
        self.forget_screen(id);
    }

    /// A single screen was only chosen for the first time, unlike several.
    fn forget_screen(&mut self, id: u32) {
        if let Some(entry) = self.entry_mut(id).filter(|e| e.span.len() == 1) {
            entry.span.clear();
        }
    }

    /// Gives a window that is not on screen yet its first size.
    pub fn configure_new(&self, window: &Window, mode: Mode) {
        let output = self.output_at_pointer();
        let place = place_content(window, mode, self.area_of(output.as_ref()), self.screen_of(output.as_ref()));
        configure(window, mode, place.map(|r| r.size));
    }

    pub fn arrow(&mut self, direction: Direction) {
        let Some((id, mode)) = self.active.and_then(|id| self.entry(id)).map(|e| (e.id, e.mode)) else { return };
        match mode.next(direction) {
            Some(mode) => self.set_mode(id, mode),
            None => self.minimize(id),
        }
    }

    /// Fits maximized and snapped windows again after a panel or the screen changed size.
    pub fn refit(&mut self) {
        let order = self.stack();
        let places: Vec<(Rect, Rect)> = self
            .windows
            .iter()
            .map(|e| (e, self.output_of(e)))
            .map(|(e, output)| (self.area_of(output.as_ref()), self.fullscreen_place(e, output.as_ref())))
            .collect();
        for (entry, (area, screen)) in self.windows.iter_mut().zip(places) {
            let Some(rect) = place_content(&entry.window, entry.mode, area, screen) else { continue };
            entry.at = rect.loc;
            entry.begins = false;
            configure(&entry.window, entry.mode, Some(rect.size));
            if !entry.minimized {
                self.space.map_element(entry.window.clone(), rect.loc, false);
            }
        }
        self.restack(&order);
        self.redraw();
    }

    /// Windows with a place of their own come back into view when the screen has less room than before.
    pub fn pull_in(&mut self) {
        let areas: Vec<Rect> = self.windows.iter().map(|e| self.area_of(self.output_of(e).as_ref())).collect();
        for (entry, area) in self.windows.iter_mut().zip(areas).filter(|(e, _)| e.mode == Mode::Normal) {
            let title = title_height(&entry.window, entry.mode);
            let old = Rect::new(self.space.element_location(&entry.window).unwrap_or(entry.at), entry.window.geometry().size);
            let new = into_view(old, title, area);
            entry.at = new.loc;
            if new.size != old.size {
                configure(&entry.window, entry.mode, Some(new.size));
            }
            if !entry.minimized && new.loc != old.loc {
                self.space.map_element(entry.window.clone(), new.loc, false);
            }
        }
    }

    /// A maximized or snapped window that is dragged gets its own size back, under the pointer.
    pub fn unsnap_for_drag(&mut self, id: u32, pointer: Point<f64, Logical>) -> Option<Point<i32, Logical>> {
        let entry = self.entry(id)?;
        if matches!(entry.mode, Mode::Normal | Mode::Fullscreen) {
            return None;
        }
        let old = self.space.element_geometry(&entry.window)?;
        let normal = entry.normal;
        let along = (pointer.x - old.loc.x as f64) / old.size.w.max(1) as f64;
        let loc = Point::from(((pointer.x - along * normal.size.w as f64) as i32, old.loc.y));
        self.set_mode(id, Mode::Normal);
        let window = self.entry(id)?.window.clone();
        self.space.map_element(window, loc, false);
        Some(loc)
    }

    /// Whether the window in front on a screen covers all of it, taskbar included.
    pub fn fullscreen(&self, output: &Output) -> bool {
        let screen = self.screen_of(Some(output));
        let on_it = |w: &&Window| self.space.element_geometry(w).is_some_and(|g| g.overlaps(screen));
        let top = self.space.elements().rev().find(on_it).and_then(|w| self.id_of_window(w));
        top.and_then(|id| self.entry(id)).is_some_and(|e| e.mode == Mode::Fullscreen)
    }

    /// The screen that shows most of a window, or would if it were not minimized.
    pub fn output_of(&self, entry: &Entry) -> Option<Output> {
        let size = entry.window.geometry().size;
        let place = self.space.element_geometry(&entry.window).unwrap_or(Rect::new(entry.at, size));
        let shared = |output: &&Output| {
            let part = self.screen_of(Some(output)).intersection(place).unwrap_or_default().size;
            i64::from(part.w) * i64::from(part.h)
        };
        self.space.outputs().max_by_key(shared).filter(|o| shared(o) > 0).cloned().or_else(|| self.output())
    }

    /// Super+Shift and an arrow: the window goes to the next screen on that side.
    pub fn to_other_screen(&mut self, direction: Direction) {
        let Some(entry) = self.active.and_then(|id| self.entry(id)) else { return };
        let (id, mode, window) = (entry.id, entry.mode, entry.window.clone());
        let Some(from) = self.output_of(entry) else { return };
        let old = self.screen_of(Some(&from));
        let side = |output: &&Output| {
            let place = self.screen_of(Some(output));
            match direction {
                Direction::Left => place.loc.x < old.loc.x,
                Direction::Right => place.loc.x > old.loc.x,
                Direction::Up => place.loc.y < old.loc.y,
                Direction::Down => place.loc.y > old.loc.y,
            }
        };
        let near = |output: &&Output| (self.screen_of(Some(output)).loc - old.loc).to_f64().x.abs() as i64;
        let Some(to) = self.space.outputs().filter(side).min_by_key(near).cloned() else { return };
        let shift = self.screen_of(Some(&to)).loc - old.loc;
        self.forget_screen(id);
        if let Some(entry) = self.entry_mut(id) {
            entry.normal.loc += shift;
            entry.at += shift;
        }
        if let Some(loc) = self.space.element_location(&window) {
            self.space.map_element(window, loc + shift, false);
        }
        if mode != Mode::Normal {
            self.refit();
        }
        self.redraw();
    }

    /// The window's frame at a point, if the desktop draws one there.
    pub fn frame_at(&self, entry: &Entry, pos: Point<f64, Logical>) -> Option<Part> {
        if entry.minimized || entry.mode == Mode::Fullscreen || !decorated(&entry.window) {
            return None;
        }
        let content = self.space.element_geometry(&entry.window)?;
        crate::frame::part_at(content, entry.mode, resizable(&entry.window), pos)
    }

    /// A finished click on one of the title bar's buttons.
    pub fn press_part(&mut self, id: u32, part: Part) {
        match part {
            Part::Close => self.close(id),
            Part::Minimize => self.minimize(id),
            Part::Maximize => self.toggle_maximized(id),
            Part::Title | Part::Edge(_) => {}
        }
    }

    pub fn toggle_maximized(&mut self, id: u32) {
        let Some(entry) = self.entry(id) else { return };
        if resizable(&entry.window) {
            self.set_mode(id, if entry.mode == Mode::Maximized { Mode::Normal } else { Mode::Maximized });
        }
    }

    /// Brings windows back that ended up outside every screen, after one was unplugged.
    pub fn rescue_windows(&mut self) {
        let order = self.stack();
        let screens: Vec<Rect> = self.space.outputs().map(|o| self.screen_of(Some(o))).collect();
        let area = self.work_area();
        for entry in &mut self.windows {
            let size = entry.window.geometry().size;
            for (loc, size) in [(&mut entry.at, size), (&mut entry.normal.loc, entry.normal.size)] {
                let title = with_title(Rect::new(*loc, (size.w, 1).into()));
                if !screens.iter().any(|s| s.overlaps(title)) {
                    loc.x = area.loc.x + ((area.size.w - size.w) / 2).max(0);
                    loc.y = area.loc.y + TITLE + ((area.size.h - TITLE - size.h) / 2).max(0);
                }
            }
            if let Some(loc) = self.space.element_location(&entry.window) {
                let title = with_title(Rect::new(loc, (size.w, 1).into()));
                if !screens.iter().any(|s| s.overlaps(title)) {
                    self.space.map_element(entry.window.clone(), entry.at, false);
                }
            }
        }
        self.restack(&order);
        self.refit();
    }

    /// The windows on screen, the one in front last.
    pub fn stack(&self) -> Vec<Window> {
        self.space.elements().cloned().collect()
    }

    /// Moving a window also brings it to the front, so whoever moves several puts the old order back.
    pub fn restack(&mut self, order: &[Window]) {
        order.iter().for_each(|window| self.space.raise_element(window, false));
    }

    /// Alt+Tab, once per press. The window comes to the front when Alt is let go.
    pub fn switch_window(&mut self, backwards: bool) {
        let begins = self.switching.is_none();
        let (order, index) = self.switching.take().unwrap_or_else(|| {
            // Windows in front were used last; minimized ones come after them.
            let mut order: Vec<u32> = self.space.elements().rev().filter_map(|w| self.id_of_window(w)).collect();
            order.extend(self.windows.iter().filter(|e| e.minimized).map(|e| e.id));
            if crate::state::config("shell.json")["alt_tab_everywhere"] == false {
                let here = self.output_at_pointer();
                order.retain(|id| self.entry(*id).and_then(|e| self.output_of(e)) == here);
            }
            (order, 0)
        });
        if order.is_empty() {
            return;
        }
        let step = if backwards { order.len() - 1 } else { 1 };
        // With the desktop showing or another screen in use, the first window is not the one in use.
        let index = if begins && self.active != Some(order[0]) { 0 } else { (index + step) % order.len() };
        self.switching = Some((order, index));
        self.tell_switching();
    }

    /// Alt was let go, which shows the selected window, or something else ended the choice.
    pub fn end_switching(&mut self, show: bool) {
        let Some((order, index)) = self.switching.take() else { return };
        self.tell_switching();
        if show {
            self.activate(order[index]);
        }
    }

    /// A click: activates the window under it, or gives a panel the keyboard if it wants it.
    pub fn click(&mut self, pos: Point<f64, Logical>) {
        let hit = self.hit(pos);
        // An open panel sees clicks beside it on its own screen only.
        if !matches!(&hit, Some(Hit::Lock(..))) && !matches!(&hit, Some(Hit::Panel(l, ..)) if matches!(l.layer(), Layer::Top | Layer::Overlay)) {
            self.tell_elsewhere();
        }
        match hit {
            Some(Hit::Panel(layer, ..)) if matches!(layer.layer(), Layer::Top | Layer::Overlay) => {
                if layer.can_receive_keyboard_focus() {
                    self.focused_layer = Some(layer);
                    self.refresh_focus();
                }
            }
            Some(Hit::Window(id, ..) | Hit::Frame(id, _)) => {
                if self.active != Some(id) || self.focused_layer.is_some() {
                    self.activate(id);
                }
            }
            Some(Hit::Lock(..)) => {}
            _ if self.active.is_some() => self.deactivate(),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect::new((x, y).into(), (w, h).into())
    }

    #[test]
    fn windows_come_back_into_view() {
        let rect = |x, y, w, h| Rect::new((x, y).into(), (w, h).into());
        let area = rect(0, 0, 1000, 700);
        assert_eq!(into_view(rect(100, 100, 300, 200), 32, area), rect(100, 100, 300, 200));
        assert_eq!(into_view(rect(900, 650, 300, 200), 32, area), rect(700, 500, 300, 200));
        assert_eq!(into_view(rect(-50, 0, 1200, 800), 32, area), rect(0, 32, 1000, 668));
    }

    #[test]
    fn halves_and_quarters_cover_the_whole_area() {
        let (area, screen) = (rect(0, 0, 1921, 1033), rect(0, 0, 1921, 1081));
        let size = |mode: Mode| mode.place(area, screen).unwrap().size;
        assert_eq!(size(Mode::Left).w + size(Mode::Right).w, 1921);
        assert_eq!(size(Mode::TopLeft).h + size(Mode::BottomLeft).h, 1033);
        assert_eq!(Mode::Right.place(area, screen).unwrap().loc, (960, 0).into());
        assert_eq!(Mode::Fullscreen.place(area, screen), Some(screen));
        assert_eq!(Mode::Normal.place(area, screen), None);
    }

    #[test]
    fn arrows_move_between_halves_and_quarters() {
        use Direction::*;
        assert_eq!(Mode::Normal.next(Left), Some(Mode::Left));
        assert_eq!(Mode::Left.next(Right), Some(Mode::Normal));
        assert_eq!(Mode::Left.next(Up), Some(Mode::TopLeft));
        assert_eq!(Mode::TopLeft.next(Right), Some(Mode::TopRight));
        assert_eq!(Mode::Maximized.next(Down), Some(Mode::Normal));
        assert_eq!(Mode::Normal.next(Down), None);
    }

    #[test]
    fn dropping_at_the_edges_snaps() {
        let screen = rect(0, 0, 1920, 1080);
        let drop = |x: f64, y: f64| Mode::for_drop((x, y).into(), screen);
        assert_eq!(drop(960.0, 0.0), Mode::Maximized);
        assert_eq!(drop(0.0, 540.0), Mode::Left);
        assert_eq!(drop(1919.0, 540.0), Mode::Right);
        assert_eq!(drop(0.0, 10.0), Mode::TopLeft);
        assert_eq!(drop(1919.0, 1070.0), Mode::BottomRight);
        assert_eq!(drop(960.0, 540.0), Mode::Normal);
    }
}
