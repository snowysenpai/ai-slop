//! What shows through see-through panels: a blurred picture of everything behind them.
//!
//! The shell says which parts of its surfaces are glass and paints its own colour over them. Here the things behind
//! such a part are drawn once more into a texture, made smaller and larger again a few times, which blurs them, and put
//! between the panel and what is behind it. As long as nothing moves there, the last picture is used again.

use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::damage::OutputDamageTracker;
use smithay::backend::renderer::element::utils::{Relocate, RelocateRenderElement};
use smithay::backend::renderer::element::{Id, Kind, RenderElement};
use smithay::backend::renderer::gles::{
    GlesError, GlesFrame, GlesRenderer, GlesTexProgram, GlesTexture, Uniform, UniformName, UniformType,
};
use smithay::backend::renderer::utils::CommitCounter;
use smithay::backend::renderer::{Bind, Frame, Offscreen, Renderer, Texture};
use smithay::utils::{Buffer, Logical, Physical, Point, Rectangle, Scale, Size, Transform};
use tracing::warn;

use crate::render::{Element, BACKGROUND};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
type Place = Rectangle<i32, Physical>;

/// How much around a panel shines into it.
const MARGIN: i32 = 48;
/// More than any panel has; the rest of a longer list is ignored.
const MOST: usize = 8;

/// A part of a surface with something blurred behind it, in the surface's own coordinates.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Pane {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    radius: f32,
    /// Acrylic: blurred further, with stronger colours and a fine grain.
    acrylic: bool,
}

impl Pane {
    pub fn place(&self) -> Rectangle<i32, Logical> {
        Rectangle::new((self.x, self.y).into(), (self.width.max(0), self.height.max(0)).into())
    }
}

const HEAD: &str = r#"#version 100
//_DEFINES_
#if defined(EXTERNAL)
#extension GL_OES_EGL_image_external : require
#endif
precision highp float;
#if defined(EXTERNAL)
uniform samplerExternalOES tex;
#else
uniform sampler2D tex;
#endif
uniform float alpha;
varying vec2 v_coords;
#if defined(DEBUG_FLAGS)
uniform float tint;
#endif
// The size of one pixel of the texture.
uniform vec2 pixel;
vec4 at(vec2 p) {
    return texture2D(tex, clamp(p, pixel * 0.5, 1.0 - pixel * 0.5));
}
"#;

/// To half the size.
const DOWN: &str = r#"
void main() {
    vec4 sum = at(v_coords) * 4.0;
    sum += at(v_coords - pixel) + at(v_coords + pixel);
    sum += at(v_coords + vec2(pixel.x, -pixel.y)) + at(v_coords + vec2(-pixel.x, pixel.y));
    gl_FragColor = vec4(sum.rgb / 8.0, 1.0);
}
"#;

/// To twice the size.
const UP: &str = r#"
void main() {
    vec4 sum = at(v_coords + vec2(-pixel.x, 0.0)) + at(v_coords + vec2(pixel.x, 0.0));
    sum += at(v_coords + vec2(0.0, -pixel.y)) + at(v_coords + vec2(0.0, pixel.y));
    vec2 h = pixel * 0.5;
    sum += (at(v_coords - h) + at(v_coords + h) + at(v_coords + vec2(h.x, -h.y)) + at(v_coords + vec2(-h.x, h.y))) * 2.0;
    gl_FragColor = vec4(sum.rgb / 12.0, 1.0);
}
"#;

/// Onto the screen, with round corners.
const SHOW: &str = r#"
// The panel within the texture: corner and size.
uniform vec4 part;
uniform vec2 size;
uniform float radius;
uniform float acrylic;

float grain(vec2 p) {
    return fract(52.9829189 * fract(dot(floor(p), vec2(0.06711056, 0.00583715)))) - 0.5;
}

void main() {
    vec2 p = (v_coords - part.xy) / part.zw * size;
    vec2 q = abs(p - size * 0.5) - size * 0.5 + radius;
    float edge = min(max(q.x, q.y), 0.0) + length(max(q, 0.0)) - radius;
    vec3 color = at(v_coords).rgb;
    float grey = dot(color, vec3(0.299, 0.587, 0.114));
    color = mix(vec3(grey), color, 1.0 + 0.3 * acrylic);
    // The grain also hides the steps between similar colours.
    color += grain(p) * mix(0.006, 0.022, acrylic);
    float a = (radius > 0.0 ? clamp(0.5 - edge, 0.0, 1.0) : 1.0) * alpha;
    gl_FragColor = vec4(clamp(color, 0.0, 1.0) * a, a);
}
"#;

#[derive(Clone)]
struct Programs {
    down: GlesTexProgram,
    up: GlesTexProgram,
    show: GlesTexProgram,
}

impl Programs {
    fn new(renderer: &mut GlesRenderer) -> Result<Self> {
        let pixel = || UniformName::new("pixel", UniformType::_2f);
        let show = [
            pixel(),
            UniformName::new("part", UniformType::_4f),
            UniformName::new("size", UniformType::_2f),
            UniformName::new("radius", UniformType::_1f),
            UniformName::new("acrylic", UniformType::_1f),
        ];
        Ok(Self {
            down: renderer.compile_custom_texture_shader(format!("{HEAD}{DOWN}"), &[pixel()])?,
            up: renderer.compile_custom_texture_shader(format!("{HEAD}{UP}"), &[pixel()])?,
            show: renderer.compile_custom_texture_shader(format!("{HEAD}{SHOW}"), &show)?,
        })
    }
}

/// The picture behind one pane, kept from one frame to the next.
struct Back {
    id: Id,
    commit: CommitCounter,
    pane: Pane,
    /// The part of the screen that the textures show.
    region: Place,
    scale: f64,
    tracker: OutputDamageTracker,
    fresh: bool,
    /// The first in full size, each further one half as large.
    steps: Vec<GlesTexture>,
}

impl Back {
    fn new(renderer: &mut GlesRenderer, pane: &Pane, region: Place, scale: f64) -> Result<Self> {
        let count = if pane.acrylic { 5 } else { 4 };
        let mut size = region.size;
        let mut steps = Vec::new();
        for _ in 0..count {
            steps.push(renderer.create_buffer(Fourcc::Abgr8888, Size::from((size.w, size.h)))?);
            size = ((size.w / 2).max(1), (size.h / 2).max(1)).into();
        }
        Ok(Self {
            id: Id::new(),
            commit: CommitCounter::default(),
            pane: pane.clone(),
            region,
            scale,
            tracker: OutputDamageTracker::new(region.size, scale, Transform::Normal),
            fresh: true,
            steps,
        })
    }

    fn draw(&mut self, renderer: &mut GlesRenderer, programs: &Programs, behind: &[Element]) -> Result<()> {
        let shift = Point::from((-self.region.loc.x, -self.region.loc.y));
        let moved: Vec<_> =
            behind.iter().map(|e| RelocateRenderElement::from_element(e, shift, Relocate::Relative)).collect();
        {
            let mut target = renderer.bind(&mut self.steps[0])?;
            let age = usize::from(!std::mem::take(&mut self.fresh));
            if self.tracker.render_output(renderer, &mut target, age, &moved, BACKGROUND)?.damage.is_none() {
                return Ok(());
            }
        }
        let last = self.steps.len() - 1;
        for index in 0..last {
            self.pass(renderer, index, index + 1, &programs.down)?;
        }
        // The one in half size is the result, so the sharp one stays as it is for the next time.
        for index in (2..=last).rev() {
            self.pass(renderer, index, index - 1, &programs.up)?;
        }
        self.commit.increment();
        Ok(())
    }

    fn pass(&mut self, renderer: &mut GlesRenderer, from: usize, to: usize, program: &GlesTexProgram) -> Result<()> {
        let source = self.steps[from].clone();
        let from = source.size();
        let to = &mut self.steps[to];
        let size: Size<i32, Physical> = (to.size().w, to.size().h).into();
        let whole = Rectangle::from_size(size);
        let mut target = renderer.bind(to)?;
        let mut frame = renderer.render(&mut target, size, Transform::Normal)?;
        let uniforms = [pixel(&source)];
        let all = Rectangle::from_size(from.to_f64());
        frame.render_texture_from_to(&source, all, whole, &[whole], &[], Transform::Normal, 1.0, Some(program), &uniforms)?;
        // The same context goes on drawing, in order.
        let _ = frame.finish()?;
        Ok(())
    }
}

fn pixel(texture: &GlesTexture) -> Uniform<'static> {
    Uniform::new("pixel", (1.0 / texture.size().w as f32, 1.0 / texture.size().h as f32))
}

/// Which surface of the shell, by its name and screen.
type Name = (String, Option<String>);

#[derive(Default)]
pub struct Glass {
    panes: HashMap<Name, Vec<Pane>>,
    /// By screen, name of the surface and number of the pane.
    backs: HashMap<(String, String, usize), Back>,
    programs: Option<Programs>,
    broken: bool,
}

impl Glass {
    /// Says which parts of a surface are glass; without a screen, wherever it is.
    pub fn set(&mut self, name: String, output: Option<String>, mut panes: Vec<Pane>) {
        panes.truncate(MOST);
        panes.retain(|p| !p.place().is_empty() && p.radius.is_finite());
        self.panes.insert((name, output), panes);
    }

    pub fn of(&self, name: &str, output: &str) -> Vec<Pane> {
        if self.broken {
            return Vec::new();
        }
        let find = |output| self.panes.get(&(name.to_owned(), output));
        find(Some(output.to_owned())).or_else(|| find(None)).cloned().unwrap_or_default()
    }

    /// Drops the pictures of panels that are no longer on a screen.
    pub fn keep(&mut self, output: &str, shown: &HashSet<(String, usize)>) {
        self.backs.retain(|(on, name, index), _| on != output || shown.contains(&(name.clone(), *index)));
    }

    #[allow(clippy::too_many_arguments)]
    /// The pane at `place` of a screen of this size, with what is `behind` it.
    pub fn element(
        &mut self,
        renderer: &mut GlesRenderer,
        key: (String, String, usize),
        pane: &Pane,
        place: Place,
        screen: Size<i32, Physical>,
        scale: Scale<f64>,
        alpha: f32,
        behind: &[Element],
    ) -> Option<Shown> {
        let drawn = self.try_element(renderer, key, pane, place, screen, scale.x, behind);
        drawn.map(|shown| shown.map(|shown| Shown { alpha, ..shown })).unwrap_or_else(|err| {
            warn!("panels have nothing blurred behind them: {err}");
            self.broken = true;
            None
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn try_element(
        &mut self,
        renderer: &mut GlesRenderer,
        key: (String, String, usize),
        pane: &Pane,
        place: Place,
        screen: Size<i32, Physical>,
        scale: f64,
        behind: &[Element],
    ) -> Result<Option<Shown>> {
        let whole = Rectangle::from_size(screen);
        let mut region = place;
        region.loc -= (MARGIN, MARGIN).into();
        region.size += (MARGIN * 2, MARGIN * 2).into();
        let (Some(place_seen), Some(region)) = (place.intersection(whole), region.intersection(whole)) else { return Ok(None) };
        if place_seen.is_empty() {
            return Ok(None);
        }
        if self.programs.is_none() {
            self.programs = Some(Programs::new(renderer)?);
        }
        let Some(programs) = self.programs.clone() else { return Ok(None) };
        if self.backs.get(&key).is_none_or(|b| b.region != region || b.scale != scale || b.pane != *pane) {
            self.backs.insert(key.clone(), Back::new(renderer, pane, region, scale)?);
        }
        let Some(back) = self.backs.get_mut(&key) else { return Ok(None) };
        back.draw(renderer, &programs, behind)?;

        let texture = back.steps[1].clone();
        let (w, h) = (f64::from(region.size.w), f64::from(region.size.h));
        let inside = Rectangle::new(place.loc - region.loc, place.size);
        let part = [
            (f64::from(inside.loc.x) / w) as f32,
            (f64::from(inside.loc.y) / h) as f32,
            (f64::from(inside.size.w) / w) as f32,
            (f64::from(inside.size.h) / h) as f32,
        ];
        let seen = Rectangle::new(place_seen.loc - region.loc, place_seen.size).to_f64();
        let (tw, th) = (f64::from(texture.size().w) / w, f64::from(texture.size().h) / h);
        let src = Rectangle::new((seen.loc.x * tw, seen.loc.y * th).into(), (seen.size.w * tw, seen.size.h * th).into());
        let uniforms = vec![
            pixel(&texture),
            Uniform::new("part", part),
            Uniform::new("size", (place.size.w as f32, place.size.h as f32)),
            Uniform::new("radius", pane.radius * scale as f32),
            Uniform::new("acrylic", if pane.acrylic { 1.0_f32 } else { 0.0 }),
        ];
        Ok(Some(Shown { id: back.id.clone(), commit: back.commit, texture, src, place: place_seen, alpha: 1.0, program: programs.show, uniforms }))
    }
}

/// A pane as it is drawn.
pub struct Shown {
    id: Id,
    commit: CommitCounter,
    texture: GlesTexture,
    src: Rectangle<f64, Buffer>,
    place: Place,
    alpha: f32,
    program: GlesTexProgram,
    uniforms: Vec<Uniform<'static>>,
}

impl smithay::backend::renderer::element::Element for Shown {
    fn id(&self) -> &Id {
        &self.id
    }

    fn current_commit(&self) -> CommitCounter {
        self.commit
    }

    fn src(&self) -> Rectangle<f64, Buffer> {
        self.src
    }

    fn geometry(&self, _scale: Scale<f64>) -> Place {
        self.place
    }

    fn alpha(&self) -> f32 {
        self.alpha
    }

    fn kind(&self) -> Kind {
        Kind::Unspecified
    }
}

impl RenderElement<GlesRenderer> for Shown {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        src: Rectangle<f64, Buffer>,
        dst: Place,
        damage: &[Place],
        _opaque_regions: &[Place],
    ) -> std::result::Result<(), GlesError> {
        frame.render_texture_from_to(
            &self.texture, src, dst, damage, &[], Transform::Normal, self.alpha, Some(&self.program), &self.uniforms,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panes_are_found_by_screen_and_checked() {
        let pane = |width| Pane { x: 0, y: 0, width, height: 48, radius: 0.0, acrylic: true };
        let mut glass = Glass::default();
        glass.set("start".into(), None, vec![pane(10), pane(-5), pane(0)]);
        assert_eq!(glass.of("start", "eDP-1"), [pane(10)]);
        glass.set("taskbar".into(), Some("eDP-1".into()), vec![pane(20)]);
        assert_eq!(glass.of("taskbar", "eDP-1"), [pane(20)]);
        assert!(glass.of("taskbar", "HDMI-A-1").is_empty());
        glass.set("start".into(), None, vec![pane(1); 50]);
        assert_eq!(glass.of("start", "eDP-1").len(), MOST);
    }

    /// Needs a graphics card: `SNOWY_NODES=/dev/dri/renderD128 cargo test glass -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn a_real_card_blurs() {
        use smithay::backend::allocator::gbm::GbmDevice;
        use smithay::backend::egl::{EGLContext, EGLDisplay};
        use smithay::backend::renderer::element::memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement};

        for path in std::env::var("SNOWY_NODES").unwrap().split(':') {
            let file = std::fs::File::options().read(true).write(true).open(path).unwrap();
            let gbm = GbmDevice::new(file).unwrap();
            // SAFETY: one display per device, alive as long as its renderer.
            let mut renderer = unsafe { GlesRenderer::new(EGLContext::new(&EGLDisplay::new(gbm).unwrap()).unwrap()).unwrap() };
            let size = Size::from((1920, 1080));
            // The left half red, the right half blue, and a panel in the middle.
            let pixels: Vec<u8> =
                (0..1920 * 1080).flat_map(|i| if i % 1920 < 960 { [255, 0, 0, 255] } else { [0, 0, 255, 255] }).collect();
            let source = MemoryRenderBuffer::from_slice(&pixels, Fourcc::Abgr8888, (1920, 1080), 1, Transform::Normal, None);
            let pane = Pane { x: 543, y: 190, width: 834, height: 700, radius: 8.0, acrylic: true };
            let mut glass = Glass::default();
            let mut canvas = crate::copy::Canvas::new(&mut renderer, size, 1.0).unwrap();
            let mut seen = Vec::new();
            let started = std::time::Instant::now();
            for frame in 0..60 {
                // Moves, so that the picture has to be blurred again each time.
                let at = (0.0, f64::from(frame % 2));
                let wall = MemoryRenderBufferRenderElement::from_buffer(&mut renderer, at, &source, None, None, None, Kind::Unspecified);
                let mut elements: Vec<Element> = vec![wall.unwrap().into()];
                let place = pane.place().to_physical(1);
                let key = ("a".to_owned(), "b".to_owned(), 0);
                let shown = glass.element(&mut renderer, key, &pane, place, size, 1.0.into(), 1.0, &elements);
                elements.insert(0, shown.expect("no glass").into());
                if let Some(new) = canvas.draw(&mut renderer, &elements, |_, pixels| pixels.to_vec()).unwrap() {
                    seen = new;
                }
            }
            eprintln!("{path}: {:.1} ms for each picture, read back once more", started.elapsed().as_secs_f64() * 1000.0 / 60.0);
            let at = |x: usize, y: usize| &seen[(y * 1920 + x) * 4..][..3];
            assert_eq!((at(955, 100), at(965, 100)), (&[255, 0, 0][..], &[0, 0, 255][..]), "sharp beside the panel");
            assert!(at(955, 500)[2] > 60 && at(965, 500)[0] > 60, "mixed within it: {:?} {:?}", at(955, 500), at(965, 500));
            assert!(at(600, 500)[0] > 240 && at(1300, 500)[2] > 240, "the right way round");
        }
    }
}
