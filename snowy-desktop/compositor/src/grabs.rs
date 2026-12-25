//! Dragging and resizing windows with the mouse.

use std::cell::RefCell;

use smithay::desktop::{Space, Window};
use smithay::input::pointer::{
    AxisFrame, ButtonEvent, GestureHoldBeginEvent, GestureHoldEndEvent, GesturePinchBeginEvent, GesturePinchEndEvent,
    GesturePinchUpdateEvent, GestureSwipeBeginEvent, GestureSwipeEndEvent, GestureSwipeUpdateEvent, GrabStartData,
    MotionEvent, PointerGrab, PointerInnerHandle, RelativeMotionEvent,
};
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::{ResizeEdge, State};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Logical, Point, Rectangle, Size};
use smithay::wayland::compositor::with_states;
use smithay::wayland::shell::xdg::SurfaceCachedState;

use crate::state::Snowy;
use crate::windows::Mode;

type Under = Option<(WlSurface, Point<f64, Logical>)>;
type Handle<'a> = PointerInnerHandle<'a, Snowy>;

/// The events a grab passes on unchanged.
macro_rules! pass_on {
    ($($name:ident: $event:ty),* $(,)?) => {
        fn relative_motion(&mut self, data: &mut Snowy, handle: &mut Handle<'_>, focus: Under, event: &RelativeMotionEvent) {
            handle.relative_motion(data, focus, event);
        }
        fn axis(&mut self, data: &mut Snowy, handle: &mut Handle<'_>, details: AxisFrame) {
            handle.axis(data, details);
        }
        fn frame(&mut self, data: &mut Snowy, handle: &mut Handle<'_>) {
            handle.frame(data);
        }
        $(fn $name(&mut self, data: &mut Snowy, handle: &mut Handle<'_>, event: &$event) {
            handle.$name(data, event);
        })*
        fn start_data(&self) -> &GrabStartData<Snowy> {
            &self.start
        }
    };
}
macro_rules! pass_on_all {
    () => {
        pass_on! {
            gesture_swipe_begin: GestureSwipeBeginEvent,
            gesture_swipe_update: GestureSwipeUpdateEvent,
            gesture_swipe_end: GestureSwipeEndEvent,
            gesture_pinch_begin: GesturePinchBeginEvent,
            gesture_pinch_update: GesturePinchUpdateEvent,
            gesture_pinch_end: GesturePinchEndEvent,
            gesture_hold_begin: GestureHoldBeginEvent,
            gesture_hold_end: GestureHoldEndEvent,
        }
    };
}

pub struct MoveGrab {
    start: GrabStartData<Snowy>,
    window: Window,
    id: u32,
    /// Where the window was when the drag began.
    from: Point<i32, Logical>,
    moved: bool,
}

impl MoveGrab {
    pub fn new(state: &Snowy, start: GrabStartData<Snowy>, window: Window) -> Option<Self> {
        let id = state.id_of_window(&window)?;
        let from = state.space.element_location(&window)?;
        (state.entry(id)?.mode != Mode::Fullscreen).then_some(Self { start, window, id, from, moved: false })
    }
}

impl PointerGrab<Snowy> for MoveGrab {
    fn motion(&mut self, data: &mut Snowy, handle: &mut Handle<'_>, _focus: Under, event: &MotionEvent) {
        // No program sees the pointer while a window is dragged.
        handle.motion(data, None, event);
        let delta = event.location - self.start.location;
        if !self.moved {
            // A shaky click must not tear a maximized window loose.
            if delta.x.abs().max(delta.y.abs()) < 4.0 {
                return;
            }
            self.moved = true;
            if let Some(from) = data.unsnap_for_drag(self.id, self.start.location) {
                self.from = from;
            }
        }
        // The window may have been closed or minimized meanwhile.
        if data.space.element_location(&self.window).is_some() {
            data.space.map_element(self.window.clone(), (self.from.to_f64() + delta).to_i32_round(), false);
        }
    }

    fn button(&mut self, data: &mut Snowy, handle: &mut Handle<'_>, event: &ButtonEvent) {
        handle.button(data, event);
        if !handle.current_pressed().contains(&self.start.button) {
            let at = handle.current_location();
            handle.unset_grab(self, data, event.serial, event.time, true);
            if self.moved {
                let output = data.output_at(at).or_else(|| data.output());
                data.set_mode_on(self.id, Mode::for_drop(at, data.screen_of(output.as_ref())), output.as_ref());
            }
        }
    }

    pass_on_all!();

    fn unset(&mut self, _data: &mut Snowy) {}
}

fn has(edges: ResizeEdge, edge: ResizeEdge) -> bool {
    edges as u32 & edge as u32 != 0
}

/// What is left to do for a window whose top or left edge is dragged: it has to move as its size changes.
#[derive(Clone, Copy, Default)]
struct Resizing {
    from: Option<(ResizeEdge, Rectangle<i32, Logical>)>,
    /// The button is up; the next commit is the last one that matters.
    ending: bool,
}

impl Resizing {
    fn with<T>(surface: &WlSurface, f: impl FnOnce(&mut Self) -> T) -> T {
        with_states(surface, |states| {
            f(&mut states.data_map.get_or_insert(RefCell::<Self>::default).borrow_mut())
        })
    }
}

pub struct ResizeGrab {
    start: GrabStartData<Snowy>,
    window: Window,
    edges: ResizeEdge,
    from: Rectangle<i32, Logical>,
    size: Size<i32, Logical>,
}

impl ResizeGrab {
    pub fn new(state: &Snowy, start: GrabStartData<Snowy>, window: Window, edges: ResizeEdge) -> Option<Self> {
        if state.entry(state.id_of_window(&window)?)?.mode != Mode::Normal {
            return None;
        }
        let from = state.space.element_geometry(&window)?;
        Resizing::with(window.toplevel()?.wl_surface(), |r| *r = Resizing { from: Some((edges, from)), ending: false });
        Some(Self { start, window, edges, from, size: from.size })
    }

    fn configure(&self, resizing: bool) {
        let Some(toplevel) = self.window.toplevel() else { return };
        toplevel.with_pending_state(|state| {
            if resizing {
                state.states.set(State::Resizing);
            } else {
                state.states.unset(State::Resizing);
            }
            state.size = Some(self.size);
        });
        toplevel.send_pending_configure();
    }
}

impl PointerGrab<Snowy> for ResizeGrab {
    fn motion(&mut self, data: &mut Snowy, handle: &mut Handle<'_>, _focus: Under, event: &MotionEvent) {
        handle.motion(data, None, event);
        let Some(toplevel) = self.window.toplevel().filter(|t| t.alive()) else { return };
        let delta = (event.location - self.start.location).to_i32_round::<i32>();
        let (min, max) = with_states(toplevel.wl_surface(), |states| {
            let mut state = states.cached_state.get::<SurfaceCachedState>();
            (state.current().min_size, state.current().max_size)
        });
        let along = |low: ResizeEdge, high: ResizeEdge, from: i32, delta: i32, min: i32, max: i32| {
            let size = if has(self.edges, low) { from - delta } else if has(self.edges, high) { from + delta } else { from };
            size.min(if max > 0 { max } else { i32::MAX }).max(min.max(1))
        };
        self.size = Size::from((
            along(ResizeEdge::Left, ResizeEdge::Right, self.from.size.w, delta.x, min.w, max.w),
            along(ResizeEdge::Top, ResizeEdge::Bottom, self.from.size.h, delta.y, min.h, max.h),
        ));
        self.configure(true);
    }

    fn button(&mut self, data: &mut Snowy, handle: &mut Handle<'_>, event: &ButtonEvent) {
        handle.button(data, event);
        if !handle.current_pressed().contains(&self.start.button) {
            handle.unset_grab(self, data, event.serial, event.time, true);
        }
    }

    pass_on_all!();

    fn unset(&mut self, _data: &mut Snowy) {
        let Some(toplevel) = self.window.toplevel().filter(|t| t.alive()) else { return };
        self.configure(false);
        Resizing::with(toplevel.wl_surface(), |r| r.ending = true);
    }
}

/// Keeps the opposite edge in place while a window is resized from the top or left.
pub fn follow_resize(space: &mut Space<Window>, window: &Window) {
    let Some(toplevel) = window.toplevel() else { return };
    let resizing = Resizing::with(toplevel.wl_surface(), |r| {
        let now = *r;
        if now.ending {
            *r = Resizing::default();
        }
        now
    });
    let (Some((edges, from)), Some(mut loc)) = (resizing.from, space.element_location(window)) else { return };
    let size = window.geometry().size;
    if has(edges, ResizeEdge::Left) {
        loc.x = from.loc.x + from.size.w - size.w;
    }
    if has(edges, ResizeEdge::Top) {
        loc.y = from.loc.y + from.size.h - size.h;
    }
    if space.element_location(window) != Some(loc) {
        space.map_element(window.clone(), loc, false);
    }
}
