//! Title bars, borders and shadows for programs that leave them to the desktop.

use std::collections::HashMap;

use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement};
use smithay::backend::renderer::element::Kind;
use smithay::backend::renderer::gles::element::PixelShaderElement;
use smithay::backend::renderer::gles::{GlesPixelProgram, GlesRenderer, Uniform, UniformName, UniformType};
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::ResizeEdge;
use smithay::utils::{Logical, Point, Rectangle, Size, Transform};
use tracing::warn;

use crate::render::Element;
use crate::windows::Mode;

type Rect = Rectangle<i32, Logical>;

/// Height of a title bar.
pub const TITLE: i32 = 32;
const BUTTON: i32 = 46;
/// How far outside a window its edges can still be grabbed.
const REACH: i32 = 7;
const RADIUS: f64 = 8.0;
/// Room around a window for its shadow.
const SHADOW: i32 = 28;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    Title,
    Minimize,
    Maximize,
    Close,
    Edge(ResizeEdge),
}

/// The part of a frame at a point; `content` is the window without its title bar.
pub fn part_at(content: Rect, mode: Mode, resizable: bool, at: Point<f64, Logical>) -> Option<Part> {
    let at = at.to_i32_floor::<i32>();
    let whole = with_title(content);
    if mode == Mode::Normal && resizable {
        let mut reach = whole;
        reach.loc -= (REACH, REACH).into();
        reach.size += (REACH * 2, REACH * 2).into();
        // The top of the title bar resizes as well, except over the buttons.
        let mut inner = whole;
        if at.x < whole.loc.x + whole.size.w - BUTTON * 3 {
            inner.loc.y += 4;
            inner.size.h -= 4;
        }
        if reach.contains(at) && !inner.contains(at) {
            // Corners are easier to hit than they are wide.
            const CORNER: i32 = 14;
            let (left, right) = (at.x < whole.loc.x + CORNER, at.x >= whole.loc.x + whole.size.w - CORNER);
            let (top, bottom) = (at.y < whole.loc.y + CORNER, at.y >= whole.loc.y + whole.size.h - CORNER);
            return Some(Part::Edge(match (left, right, top, bottom) {
                (true, _, true, _) => ResizeEdge::TopLeft,
                (_, true, true, _) => ResizeEdge::TopRight,
                (true, _, _, true) => ResizeEdge::BottomLeft,
                (_, true, _, true) => ResizeEdge::BottomRight,
                (true, ..) => ResizeEdge::Left,
                (_, true, ..) => ResizeEdge::Right,
                (_, _, true, _) => ResizeEdge::Top,
                _ => ResizeEdge::Bottom,
            }));
        }
    }
    if !whole.contains(at) || content.contains(at) {
        return None;
    }
    Some(match (whole.loc.x + whole.size.w - 1 - at.x) / BUTTON {
        0 => Part::Close,
        1 if resizable => Part::Maximize,
        2 => Part::Minimize,
        _ => Part::Title,
    })
}

/// A window's place including its title bar.
pub fn with_title(content: Rect) -> Rect {
    Rect::new(content.loc - Point::from((0, TITLE)), (content.size.w, content.size.h + TITLE).into())
}

#[derive(Clone, PartialEq)]
pub struct Look {
    pub width: i32,
    pub title: String,
    pub active: bool,
    pub mode: Mode,
    pub resizable: bool,
    pub hover: Option<Part>,
}

/// Outside the window: a soft shadow. At its edge: a thin line. Only the top corners are round.
const SHADER: &str = r#"
precision highp float;
varying vec2 v_coords;
uniform vec2 size;
uniform float alpha;
#if defined(DEBUG_FLAGS)
uniform float tint;
#endif
uniform float margin;
uniform float strength;

float box(vec2 p, vec2 half_size, float r) {
    vec2 q = abs(p) - half_size + r;
    return min(max(q.x, q.y), 0.0) + length(max(q, 0.0)) - r;
}

void main() {
    vec2 at = v_coords * size;
    vec2 half_size = size * 0.5 - margin;
    vec2 p = at - size * 0.5;
    float edge = box(p, half_size, p.y < 0.0 ? 8.0 : 0.0);
    float line = clamp(edge + 0.5, 0.0, 1.0) * clamp(1.5 - edge, 0.0, 1.0);
    float far = box(p - vec2(0.0, 5.0), half_size, 10.0);
    float fade = clamp(1.0 - max(far, 0.0) / (margin - 5.0), 0.0, 1.0);
    float shade = strength * fade * fade * clamp(edge, 0.0, 1.0);
    float a = max(line, shade);
    gl_FragColor = vec4(vec3(0.27 * line), a) * alpha;
}
"#;

/// Drawn frames, kept until they change.
#[derive(Default)]
pub struct Frames {
    /// By window and by scale.
    titles: HashMap<(u32, u64), (Look, MemoryRenderBuffer)>,
    shadows: HashMap<u32, (bool, PixelShaderElement)>,
    shader: Option<GlesPixelProgram>,
    broken: bool,
    pub smoother: crate::smooth::Smoother,
}

impl Frames {
    pub fn forget(&mut self, id: u32) {
        self.titles.retain(|(of, _), _| *of != id);
        self.shadows.remove(&id);
    }

    /// The frame of a window whose content is at `content` on this output; drawn behind the window. The shadow comes last
    /// when a window appears.
    #[allow(clippy::too_many_arguments)]
    pub fn elements(&mut self, renderer: &mut GlesRenderer, id: u32, look: Look, content: Rect, scale: f64, alpha: f32) -> Vec<Element> {
        let mut elements = Vec::new();
        let place = with_title(content);
        let (mode, active) = (look.mode, look.active);
        let (key, size) = ((id, scale.to_bits()), Size::from((look.width.max(1), TITLE)));
        if self.titles.get(&key).is_none_or(|(old, _)| *old != look) {
            match title_bar(&look, scale) {
                Ok(buffer) => drop(self.titles.insert(key, (look, buffer))),
                Err(err) => warn!("could not draw a title bar: {err}"),
            }
        }
        if let Some((_, buffer)) = self.titles.get(&key) {
            let at = place.loc.to_f64().to_physical(scale);
            match MemoryRenderBufferRenderElement::from_buffer(renderer, at, buffer, Some(alpha), Some(pixels(size, scale).to_f64()), Some(size), Kind::Unspecified) {
                Ok(element) => elements.push(element.into()),
                Err(err) => warn!("could not show a title bar: {err}"),
            }
        }
        if mode == Mode::Normal && alpha == 1.0 {
            elements.extend(self.shadow(renderer, id, active, place).map(Element::from));
        }
        elements
    }

    fn shadow(&mut self, renderer: &mut GlesRenderer, id: u32, active: bool, place: Rect) -> Option<PixelShaderElement> {
        if self.shader.is_none() && !self.broken {
            let uniforms = [UniformName::new("margin", UniformType::_1f), UniformName::new("strength", UniformType::_1f)];
            match renderer.compile_custom_pixel_shader(SHADER, &uniforms) {
                Ok(shader) => self.shader = Some(shader),
                Err(err) => {
                    self.broken = true;
                    warn!("windows have no shadow: {err}");
                }
            }
        }
        let shader = self.shader.clone()?;
        let margin = Point::from((SHADOW, SHADOW));
        let area = Rect::new(place.loc - margin, place.size + (SHADOW * 2, SHADOW * 2).into());
        let uniforms =
            || vec![Uniform::new("margin", SHADOW as f32), Uniform::new("strength", if active { 0.42_f32 } else { 0.22 })];
        let (was_active, element) = self
            .shadows
            .entry(id)
            .or_insert_with(|| (active, PixelShaderElement::new(shader, area, None, 1.0, uniforms(), Kind::Unspecified)));
        element.resize(area, None);
        if std::mem::replace(was_active, active) != active {
            element.update_uniforms(uniforms());
        }
        Some(element.clone())
    }
}

/// All pixels of a title bar, as the part of its picture to show.
fn pixels(size: Size<i32, Logical>, scale: f64) -> Rect {
    let part = |length: i32| ((f64::from(length) * scale).round() as i32).max(1);
    Rect::from_size((part(size.w), part(size.h)).into())
}

fn title_bar(look: &Look, scale: f64) -> Result<MemoryRenderBuffer, Box<dyn std::error::Error>> {
    let width = look.width.max(1);
    let real = pixels((width, TITLE).into(), scale).size;
    let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, real.w, real.h)?;
    {
        let cr = cairo::Context::new(&surface)?;
        let (w, h) = (f64::from(width), f64::from(TITLE));
        cr.scale(f64::from(real.w) / w, f64::from(real.h) / h);
        if look.mode == Mode::Normal {
            use std::f64::consts::{FRAC_PI_2, PI};
            cr.arc(RADIUS, RADIUS, RADIUS, PI, PI + FRAC_PI_2);
            cr.arc(w - RADIUS, RADIUS, RADIUS, -FRAC_PI_2, 0.0);
            cr.line_to(w, h);
            cr.line_to(0.0, h);
            cr.close_path();
            cr.clip();
        }
        let back = if look.active { 0.125 } else { 0.169 };
        cr.set_source_rgb(back, back, back);
        cr.paint()?;

        let left = |index: i32| f64::from(width - BUTTON * (index + 1));
        for (index, part) in [(0, Part::Close), (1, Part::Maximize), (2, Part::Minimize)] {
            let hovered = look.hover == Some(part) && (part != Part::Maximize || look.resizable);
            if hovered {
                let (r, g, b) = if part == Part::Close { (0.769, 0.169, 0.11) } else { (0.21, 0.21, 0.21) };
                cr.set_source_rgb(r, g, b);
                cr.rectangle(left(index), 0.0, f64::from(BUTTON), h);
                cr.fill()?;
            }
            let shade = match (part, look.resizable, look.active || hovered) {
                (Part::Maximize, false, _) => 0.36,
                (_, _, true) => 1.0,
                _ => 0.56,
            };
            cr.set_source_rgb(shade, shade, shade);
            cr.set_line_width(1.0);
            // A 10 pixel icon in the middle of the button, on half pixels so that its lines are sharp.
            let (x, y) = (left(index) + 18.5, 11.5);
            match part {
                Part::Close => {
                    cr.move_to(x, y);
                    cr.line_to(x + 9.0, y + 9.0);
                    cr.move_to(x + 9.0, y);
                    cr.line_to(x, y + 9.0);
                }
                Part::Minimize => {
                    cr.move_to(x - 0.5, y + 5.0);
                    cr.line_to(x + 9.5, y + 5.0);
                }
                _ if look.mode == Mode::Maximized => {
                    cr.rectangle(x, y + 2.0, 7.0, 7.0);
                    cr.move_to(x + 2.0, y + 2.0);
                    cr.line_to(x + 2.0, y);
                    cr.line_to(x + 9.0, y);
                    cr.line_to(x + 9.0, y + 7.0);
                    cr.line_to(x + 7.0, y + 7.0);
                }
                _ => cr.rectangle(x, y, 9.0, 9.0),
            }
            cr.stroke()?;
        }

        let layout = pangocairo::functions::create_layout(&cr);
        let mut font = pango::FontDescription::from_string("Segoe UI Variable, Segoe UI, Open Sans, Noto Sans");
        font.set_absolute_size(f64::from(12 * pango::SCALE));
        layout.set_font_description(Some(&font));
        layout.set_single_paragraph_mode(true);
        layout.set_ellipsize(pango::EllipsizeMode::End);
        layout.set_width((width - BUTTON * 3 - 24).max(0) * pango::SCALE);
        layout.set_text(&look.title);
        let shade = if look.active { 1.0 } else { 0.6 };
        cr.set_source_rgb(shade, shade, shade);
        cr.move_to(12.0, f64::from((TITLE - layout.pixel_size().1) / 2));
        pangocairo::functions::show_layout(&cr, &layout);
    }
    surface.flush();
    let data = surface.data()?;
    Ok(MemoryRenderBuffer::from_slice(&data, Fourcc::Argb8888, (real.w, real.h), 1, Transform::Normal, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_of_a_frame() {
        let content = Rect::new((100, 132).into(), (600, 400).into());
        let at = |x: f64, y: f64, mode| part_at(content, mode, true, (x, y).into());
        assert_eq!(at(300.0, 115.0, Mode::Normal), Some(Part::Title));
        assert_eq!(at(690.0, 115.0, Mode::Normal), Some(Part::Close));
        // The very corner of the screen closes a maximized window.
        assert_eq!(at(699.0, 100.0, Mode::Maximized), Some(Part::Close));
        assert_eq!(at(640.0, 115.0, Mode::Normal), Some(Part::Maximize));
        assert_eq!(at(590.0, 115.0, Mode::Normal), Some(Part::Minimize));
        assert_eq!(at(300.0, 300.0, Mode::Normal), None);
        assert_eq!(at(97.0, 300.0, Mode::Normal), Some(Part::Edge(ResizeEdge::Left)));
        assert_eq!(at(702.0, 534.0, Mode::Normal), Some(Part::Edge(ResizeEdge::BottomRight)));
        assert_eq!(at(97.0, 300.0, Mode::Left), None);
        assert_eq!(at(300.0, 101.0, Mode::Normal), Some(Part::Edge(ResizeEdge::Top)));
        assert_eq!(part_at(content, Mode::Normal, false, (640.0, 115.0).into()), Some(Part::Title));
    }

    #[test]
    fn a_title_bar_can_be_drawn_at_any_width() {
        for width in [1, 40, 137, 800] {
            let look = Look {
                width, title: "Başlık\nikinci satır".into(), active: true, mode: Mode::Normal, resizable: true, hover: None,
            };
            assert!([1.0, 1.25, 1.5].iter().all(|scale| title_bar(&look, *scale).is_ok()));
        }
    }
}
