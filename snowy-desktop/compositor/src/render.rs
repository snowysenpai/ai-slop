//! What is on the screen, from front to back.

use std::collections::HashSet;
use std::sync::Mutex;
use std::time::Duration;

use smithay::backend::renderer::element::memory::MemoryRenderBufferRenderElement;
use smithay::backend::renderer::element::surface::{render_elements_from_surface_tree, WaylandSurfaceRenderElement};
use smithay::backend::renderer::element::utils::{CropRenderElement, RescaleRenderElement};
use smithay::backend::renderer::element::{AsRenderElements, Kind};
use smithay::backend::renderer::gles::element::PixelShaderElement;
use smithay::backend::renderer::gles::{GlesRenderer, GlesTexProgram};
use smithay::desktop::{layer_map_for_output, LayerSurface, Space, Window};
use smithay::input::pointer::{CursorImageAttributes, CursorImageStatus};
use smithay::output::Output;
use smithay::render_elements;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{IsAlive, Logical, Physical, Point, Rectangle, Scale};
use smithay::wayland::compositor::with_states;
use smithay::wayland::shell::wlr_layer::Layer;
use tracing::warn;

use crate::cursor::Cursors;
use crate::glass::{Glass, Pane, Shown};
use crate::frame::{Frames, Look, Part};
use crate::ipc::Preview;
use crate::smooth::Smooth;
use crate::state::Snowy;
use crate::windows::{decorated, names, resizable, Mode};

pub const BACKGROUND: [f32; 4] = [0.05, 0.09, 0.14, 1.0];

render_elements! {
    pub Element<=GlesRenderer>;
    Surface=WaylandSurfaceRenderElement<GlesRenderer>,
    Picture=MemoryRenderBufferRenderElement<GlesRenderer>,
    Shader=PixelShaderElement,
    Glass=Shown,
    Small=Smooth,
}

/// The shell's surface that small pictures of the windows are drawn on.
const SWITCHER: &str = "switcher";
const THUMBNAILS: &str = "thumbnails";
/// How long the pictures above the taskbar take to appear, and how far they rise meanwhile.
const APPEAR: Duration = Duration::from_millis(250);
const RISE: f64 = 16.0;
/// How long the window under the pointer takes to cover all others.
const PEEK: Duration = Duration::from_millis(180);

/// How far something that takes this long has come, from 0 to 1: fast at first, then ever slower.
fn eased(since: Duration, takes: Duration) -> f64 {
    let left = 1.0 - (since.as_secs_f64() / takes.as_secs_f64()).min(1.0);
    1.0 - left * left * left
}

/// The parts of the state that drawing needs, borrowed apart from the renderer.
pub struct Scene<'a> {
    pub space: &'a Space<Window>,
    pub cursors: &'a mut Cursors,
    pub cursor: &'a mut CursorImageStatus,
    dragged: Option<(WlSurface, Point<i32, Logical>)>,
    pub pointer: Point<f64, Logical>,
    pub time: Duration,
    pub frames: &'a mut Frames,
    pub glass: &'a mut Glass,
    pub windows: Vec<Drawn>,
    /// Windows to draw once more, small, on which of the shell's surfaces, and where there.
    pub previews: Vec<(&'static str, Window, Rectangle<i32, Logical>)>,
    /// How much the pictures above the taskbar have appeared, from 0 to 1.
    pub appeared: f64,
    /// The window to show instead of all others, and how much it has appeared.
    peek: Option<(Drawn, f32)>,
    /// `Some` while the screen is locked, with the lock screen for each output that has one.
    pub lock: Option<Vec<(Output, WlSurface)>>,
    /// Screens that a full screen window covers.
    pub covered: Vec<Output>,
    /// What hides each screen until the desktop is there, and how much of it is left.
    welcome: Vec<(Output, LayerSurface, f32)>,
    /// Neither the login screen's last picture nor the first of the session has one.
    pointerless: bool,
}

/// A window to draw, from front to back, with what its frame looks like if the desktop draws one.
pub struct Drawn {
    id: u32,
    window: Window,
    content: Rectangle<i32, Logical>,
    look: Option<Look>,
}

/// A window's content, shrunk to a place on the screen.
fn small(renderer: &mut GlesRenderer, window: &Window, spot: Rectangle<i32, Logical>, scale: Scale<f64>, alpha: f32, program: Option<GlesTexProgram>) -> Vec<Element> {
    let Some(toplevel) = window.toplevel() else { return Vec::new() };
    let content = window.geometry();
    let place = spot.to_physical_precise_round(scale);
    let origin: Point<i32, Physical> = place.loc;
    // So that what the user calls the window begins at the corner, not its shadow.
    let at = origin - content.loc.to_f64().to_physical(scale).to_i32_round();
    let shrink = f64::from(spot.size.w) / f64::from(content.size.w.max(1));
    let parts: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
        render_elements_from_surface_tree(renderer, toplevel.wl_surface(), at, scale, alpha, Kind::Unspecified);
    let shrunk = parts.into_iter().map(|part| RescaleRenderElement::from_element(part, origin, shrink));
    let cropped = shrunk.filter_map(|part| CropRenderElement::from_element(part, scale, place));
    cropped.map(|inner| Smooth { inner, program: program.clone() }.into()).collect()
}

impl Scene<'_> {
    pub fn elements(&mut self, renderer: &mut GlesRenderer, output: &Output, with_pointer: bool) -> Vec<Element> {
        let scale = Scale::from(output.current_scale().fractional_scale());
        let screen = self.space.output_geometry(output).unwrap_or_default();
        let origin = screen.loc;
        let mut elements = Vec::new();
        if with_pointer && !self.pointerless && screen.to_f64().contains(self.pointer) {
            elements = self.pointer(renderer, origin, scale);
            if let Some((icon, beside)) = self.dragged.as_ref().filter(|(icon, _)| icon.alive() && self.lock.is_none()) {
                let at = (self.pointer - origin.to_f64() + beside.to_f64()).to_physical(scale).to_i32_round();
                elements.extend(render_elements_from_surface_tree(renderer, icon, at, scale, 1.0, Kind::Unspecified));
            }
        }
        if let Some(lock) = &self.lock {
            // Without a surface only the plain background shows.
            for (_, surface) in lock.iter().filter(|(o, _)| o == output) {
                elements.extend(render_elements_from_surface_tree(renderer, surface, (0, 0), scale, 1.0, Kind::Unspecified));
            }
            return elements;
        }

        for (_, surface, left) in self.welcome.iter().filter(|(o, ..)| o == output) {
            elements.extend(surface.render_elements::<Element>(renderer, (0, 0).into(), scale, *left));
            if *left == 1.0 {
                return elements;
            }
        }

        let program = if self.previews.is_empty() { None } else { self.frames.smoother.program(renderer) };
        let map = layer_map_for_output(output);
        // Panes of glass, each with the number of things in front of it.
        let mut panes: Vec<(usize, String, usize, Pane, Rectangle<i32, Physical>, f32)> = Vec::new();
        let mut add_layers = |glass: &Glass, elements: &mut Vec<Element>, renderer: &mut GlesRenderer, layer| {
            for surface in map.layers_on(layer).rev() {
                if surface.namespace() == crate::welcome::NAME {
                    continue;
                }
                let Some(mut place) = map.layer_geometry(surface) else { continue };
                let appeared = if surface.namespace() == THUMBNAILS { self.appeared } else { 1.0 };
                place.loc.y += (RISE * (1.0 - appeared)).round() as i32;
                let alpha = appeared as f32;
                let at = place.loc.to_f64().to_physical(scale).to_i32_round();
                for (_, window, spot) in self.previews.iter().filter(|(name, ..)| *name == surface.namespace()) {
                    let spot = Rectangle::new(spot.loc + place.loc, spot.size);
                    elements.extend(small(renderer, window, spot, scale, alpha, program.clone()));
                }
                elements.extend(surface.render_elements::<Element>(renderer, at, scale, alpha));
                for (index, pane) in glass.of(surface.namespace(), &output.name()).into_iter().enumerate() {
                    let mut part = pane.place();
                    part.loc += place.loc;
                    let part = part.to_physical_precise_round(scale);
                    panes.push((elements.len(), surface.namespace().to_owned(), index, pane, part, alpha));
                }
            }
        };
        add_layers(self.glass, &mut elements, renderer, Layer::Overlay);
        if !self.covered.contains(output) {
            add_layers(self.glass, &mut elements, renderer, Layer::Top);
        }
        let peeked = self.peek.iter().map(|(drawn, alpha)| (drawn, *alpha));
        // Once it is there, nothing else is.
        let others = if peeked.clone().any(|(_, alpha)| alpha == 1.0) { &[][..] } else { &self.windows[..] };
        for (Drawn { id, window, content, look }, alpha) in peeked.chain(others.iter().map(|drawn| (drawn, 1.0))) {
            // Including menus and shadows, which reach beyond the window.
            let mut reach = window.bbox_with_popups();
            reach.loc += content.loc - window.geometry().loc;
            let mut frame = *content;
            frame.loc -= (40, 80).into();
            frame.size += (80, 120).into();
            if !reach.merge(frame).overlaps(screen) {
                continue;
            }
            // A window's own shadow lies outside its geometry.
            let at = (content.loc - window.geometry().loc - origin).to_f64().to_physical(scale).to_i32_round();
            elements.extend(window.render_elements::<Element>(renderer, at, scale, alpha));
            if let Some(look) = look {
                let place = Rectangle::new(content.loc - origin, content.size);
                elements.extend(self.frames.elements(renderer, *id, look.clone(), place, scale.x, alpha));
            }
        }
        add_layers(self.glass, &mut elements, renderer, Layer::Bottom);
        add_layers(self.glass, &mut elements, renderer, Layer::Background);
        let shown: HashSet<_> = panes.iter().map(|(_, name, index, ..)| (name.clone(), *index)).collect();
        self.glass.keep(&output.name(), &shown);
        let size = screen.size.to_physical_precise_round(scale);
        // From the back, so that glass shows other glass behind it.
        for (at, name, index, pane, place, alpha) in panes.into_iter().rev() {
            let key = (output.name(), name, index);
            if let Some(element) = self.glass.element(renderer, key, &pane, place, size, scale, alpha, &elements[at..]) {
                elements.insert(at, element.into());
            }
        }
        elements
    }

    fn pointer(&mut self, renderer: &mut GlesRenderer, origin: Point<i32, Logical>, scale: Scale<f64>) -> Vec<Element> {
        if matches!(self.cursor, CursorImageStatus::Surface(surface) if !surface.alive()) {
            *self.cursor = CursorImageStatus::default_named();
        }
        let at = self.pointer - origin.to_f64();
        match &*self.cursor {
            CursorImageStatus::Hidden => Vec::new(),
            CursorImageStatus::Named(icon) => {
                let shape = self.cursors.get(*icon, self.time, scale.x);
                let at = (at.to_physical(scale) - shape.hotspot.to_f64()).to_i32_round::<i32>();
                // As many pixels as the picture has.
                let size = shape.size.to_f64().to_logical(scale).to_i32_round();
                let whole = Rectangle::from_size((f64::from(shape.size.w), f64::from(shape.size.h)).into());
                MemoryRenderBufferRenderElement::from_buffer(renderer, at.to_f64(), &shape.buffer, None, Some(whole), Some(size), Kind::Cursor)
                    .inspect_err(|err| warn!("could not draw the pointer: {err}"))
                    .map_or_else(|_| Vec::new(), |e| vec![e.into()])
            }
            CursorImageStatus::Surface(surface) => {
                let hotspot = with_states(surface, |states| {
                    let attributes = states.data_map.get::<Mutex<CursorImageAttributes>>()?;
                    Some(attributes.lock().ok()?.hotspot)
                })
                .unwrap_or_default();
                let at = (at - hotspot.to_f64()).to_physical(scale).to_i32_round();
                render_elements_from_surface_tree(renderer, surface, at, scale, 1.0, Kind::Cursor)
            }
        }
    }
}

impl Snowy {
    /// Everything that drawing needs, apart from what draws it.
    pub fn scene(&mut self) -> Scene<'_> {
        let drawn = |window: &Window| {
            let entry = self.windows.iter().find(|e| e.window == *window)?;
            // One that is minimized keeps the place that it comes back to.
            let content = self.space.element_geometry(window).unwrap_or(Rectangle::new(entry.at, window.geometry().size));
            let look = (entry.mode != Mode::Fullscreen && decorated(window)).then(|| Look {
                width: content.size.w,
                title: names(window).0,
                active: self.active == Some(entry.id),
                mode: entry.mode,
                resizable: resizable(window),
                hover: self
                    .hover
                    .filter(|(id, part)| *id == entry.id && !matches!(part, Part::Title | Part::Edge(_)))
                    .map(|(_, part)| part),
            });
            Some(Drawn { id: entry.id, window: window.clone(), content, look })
        };
        let peek = self.peek.and_then(|(id, since)| {
            Some((drawn(&self.entry(id)?.window)?, eased(since.elapsed(), PEEK) as f32))
        });
        let windows = self.space.elements().rev().filter_map(drawn).collect();
        let covered = self.space.outputs().filter(|o| self.fullscreen(o)).cloned().collect();
        let lock = self.lock.as_ref().map(|lock| {
            let on = |o: &Output| Some((o.clone(), lock.surface_on(o)?.wl_surface().clone()));
            self.space.outputs().filter_map(on).collect()
        });
        let on = |name: &'static str, list: &[Preview]| -> Vec<_> {
            list.iter().filter_map(|p| Some((name, self.entry(p.id)?.window.clone(), p.place()))).collect()
        };
        let welcome: Vec<_> = self.space.outputs().filter_map(|o| self.cover_of(o).map(|(surface, left)| (o.clone(), surface, left))).collect();
        let pointerless = self.leaving || welcome.iter().any(|(.., left)| *left == 1.0);
        let previews = [on(SWITCHER, &self.previews), on(THUMBNAILS, &self.thumbnails)].concat();
        Scene {
            space: &self.space,
            cursors: &mut self.cursors,
            cursor: &mut self.cursor,
            dragged: self.dragged.clone(),
            pointer: self.seat.get_pointer().map(|p| p.current_location()).unwrap_or_default(),
            time: self.started.elapsed(),
            frames: &mut self.frames,
            glass: &mut self.glass,
            windows,
            previews,
            peek,
            appeared: self.thumbnails_since.map_or(0.0, |since| eased(since.elapsed(), APPEAR)),
            lock,
            covered,
            welcome,
            pointerless,
        }
    }

    /// Whether the next picture differs even if no program draws anything.
    pub fn moving(&self) -> bool {
        matches!(self.cursor, CursorImageStatus::Named(icon) if self.cursors.animated(icon))
            || self.peek.is_some_and(|(_, since)| since.elapsed() < PEEK + Duration::from_millis(50))
            || self.thumbnails_since.is_some_and(|since| since.elapsed() < APPEAR + Duration::from_millis(50))
    }

    /// Tells visible programs that their picture was used, so they can draw the next one.
    pub fn send_frames(&self, output: &Output) {
        let time = self.started.elapsed();
        if let Some(surface) = self.lock.as_ref().and_then(|l| l.surface_on(output)) {
            let surface = surface.wl_surface();
            smithay::desktop::utils::send_frames_surface_tree(surface, output, time, Some(Duration::ZERO), |_, _| {
                Some(output.clone())
            });
        }
        let pointer = self.seat.get_pointer().map(|p| p.current_location()).unwrap_or_default();
        if let Some((icon, _)) = self.dragged.as_ref().filter(|(icon, _)| icon.alive()) {
            if self.space.output_geometry(output).is_some_and(|screen| screen.to_f64().contains(pointer)) {
                smithay::desktop::utils::send_frames_surface_tree(icon, output, time, Some(Duration::ZERO), |_, _| Some(output.clone()));
            }
        }
        // A window on two screens follows the one that shows more of it, not both.
        let here = self.windows.iter().filter(|e| !e.minimized && self.output_of(e).as_ref() == Some(output));
        for window in here.map(|e| &e.window) {
            window.send_frame(output, time, Some(Duration::ZERO), |_, _| Some(output.clone()));
        }
        for layer in layer_map_for_output(output).layers() {
            layer.send_frame(output, time, Some(Duration::ZERO), |_, _| Some(output.clone()));
        }
        if let CursorImageStatus::Surface(surface) = &self.cursor {
            smithay::desktop::utils::send_frames_surface_tree(surface, output, time, Some(Duration::ZERO), |_, _| {
                Some(output.clone())
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appearing_begins_fast_and_ends() {
        let at = |millis| eased(Duration::from_millis(millis), APPEAR);
        assert_eq!((at(0), at(250), at(9000)), (0.0, 1.0, 1.0));
        assert!(at(60) > 0.5 && at(60) < at(120) && at(120) < 1.0);
    }
}
