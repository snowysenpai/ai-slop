//! Drawing into memory instead of a screen: for screenshots, and for screens on a second graphics card.
//!
//! The main card draws everything, because programs hand it their pictures. A screen on the other card gets a copy of
//! the parts that changed, by way of ordinary memory, which works between cards of any two makers.

use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::damage::OutputDamageTracker;
use smithay::backend::renderer::element::memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement};
use smithay::backend::renderer::element::Kind;
use smithay::backend::renderer::gles::{GlesRenderer, GlesTexture};
use smithay::backend::renderer::{Bind, ExportMem, Offscreen};
use smithay::utils::{Buffer, Physical, Rectangle, Size, Transform};

use crate::render::{Element, BACKGROUND};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub struct Canvas {
    texture: GlesTexture,
    tracker: OutputDamageTracker,
    size: Size<i32, Physical>,
    fresh: bool,
}

impl Canvas {
    pub fn new(renderer: &mut GlesRenderer, size: Size<i32, Physical>, scale: f64) -> Result<Self> {
        let texture = renderer.create_buffer(Fourcc::Abgr8888, Size::from((size.w, size.h)))?;
        Ok(Self { texture, tracker: OutputDamageTracker::new(size, scale, Transform::Normal), size, fresh: true })
    }

    /// Draws what changed since the last time and hands over that part's pixels (red, green, blue, unused).
    pub fn draw<T>(
        &mut self,
        renderer: &mut GlesRenderer,
        elements: &[Element],
        take: impl FnOnce(Rectangle<i32, Buffer>, &[u8]) -> T,
    ) -> Result<Option<T>> {
        let mut target = renderer.bind(&mut self.texture)?;
        let age = if std::mem::take(&mut self.fresh) { 0 } else { 1 };
        let drawn = self.tracker.render_output(renderer, &mut target, age, elements, BACKGROUND)?;
        let changed = drawn.damage.and_then(|parts| parts.iter().copied().reduce(|a, b| a.merge(b)));
        let Some(changed) = changed.and_then(|c| c.intersection(Rectangle::from_size(self.size))) else { return Ok(None) };
        let region = Rectangle::new((changed.loc.x, changed.loc.y).into(), (changed.size.w, changed.size.h).into());
        let copied = renderer.copy_framebuffer(&target, region, Fourcc::Abgr8888)?;
        let pixels = renderer.map_texture(&copied)?;
        Ok(Some(take(region, pixels)))
    }
}

/// The picture of a screen that another card shows.
pub struct Copy {
    canvas: Canvas,
    picture: MemoryRenderBuffer,
    width: i32,
    scale: f64,
}

impl Copy {
    /// Upright, however the screen is turned.
    pub fn new(renderer: &mut GlesRenderer, size: Size<i32, Physical>, scale: f64) -> Result<Self> {
        let opaque = Rectangle::from_size((size.w, size.h).into());
        let picture = MemoryRenderBuffer::new(Fourcc::Abgr8888, (size.w, size.h), 1, Transform::Normal, Some(vec![opaque]));
        Ok(Self { canvas: Canvas::new(renderer, size, scale)?, picture, width: size.w, scale })
    }

    pub fn fits(&self, size: Size<i32, Physical>, scale: f64) -> bool {
        self.canvas.size == size && self.scale == scale
    }

    /// Draws with the main card, then returns the result as something the other card can show.
    pub fn draw(&mut self, main: &mut GlesRenderer, other: &mut GlesRenderer, elements: &[Element]) -> Result<Element> {
        let (picture, width) = (&mut self.picture, self.width);
        self.canvas.draw(main, elements, |region, pixels| {
            let drawn: std::result::Result<(), std::convert::Infallible> = picture.render().draw(|memory| {
                paste(memory, width, region, pixels);
                Ok(vec![region])
            });
            drawn
        })?;
        let element =
            MemoryRenderBufferRenderElement::from_buffer(other, (0.0, 0.0), &self.picture, None, None, None, Kind::Unspecified)?;
        Ok(element.into())
    }
}

/// Puts a rectangle of pixels into a picture of a given width, four bytes per pixel.
fn paste(memory: &mut [u8], width: i32, region: Rectangle<i32, Buffer>, pixels: &[u8]) {
    let row = region.size.w as usize * 4;
    let lines = memory.chunks_exact_mut(width as usize * 4).skip(region.loc.y as usize);
    for (line, new) in lines.zip(pixels.chunks_exact(row)) {
        let start = region.loc.x as usize * 4;
        line[start..start + row].copy_from_slice(new);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::backend::allocator::gbm::GbmDevice;
    use smithay::backend::egl::{EGLContext, EGLDisplay};
    use smithay::backend::renderer::element::memory::MemoryRenderBuffer;

    #[test]
    fn pasting_keeps_the_rest() {
        let mut memory = vec![0; 4 * 4 * 3];
        paste(&mut memory, 4, Rectangle::new((1, 1).into(), (2, 2).into()), &[7; 16]);
        assert_eq!(memory.iter().filter(|b| **b == 7).count(), 16);
        assert_eq!(&memory[16..32], &[0, 0, 0, 0, 7, 7, 7, 7, 7, 7, 7, 7, 0, 0, 0, 0]);
    }

    /// Needs two graphics cards: `SNOWY_NODES=/dev/dri/renderD129:/dev/dri/renderD128 cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn a_picture_travels_between_two_cards() {
        let nodes = std::env::var("SNOWY_NODES").unwrap();
        let mut renderers: Vec<GlesRenderer> = nodes
            .split(':')
            .map(|path| {
                let file = std::fs::File::options().read(true).write(true).open(path).unwrap();
                let gbm = GbmDevice::new(file).unwrap();
                // SAFETY: one display per device, alive as long as its renderer.
                unsafe { GlesRenderer::new(EGLContext::new(&EGLDisplay::new(gbm).unwrap()).unwrap()).unwrap() }
            })
            .collect();
        let mut other = renderers.pop().unwrap();
        let mut main = renderers.pop().unwrap();
        let size = Size::from((1920, 1080));
        let mut copy = Copy::new(&mut main, size, 1.0).unwrap();
        let mut screen = Canvas::new(&mut other, size, 1.0).unwrap();

        // The top half red, the bottom half green, so that a picture upside down is noticed.
        let mut pixels = vec![0_u8; 1920 * 1080 * 4];
        for (index, pixel) in pixels.chunks_exact_mut(4).enumerate() {
            pixel.copy_from_slice(if index < 1920 * 540 { &[255, 0, 0, 255] } else { &[0, 255, 0, 255] });
        }
        let source = MemoryRenderBuffer::from_slice(&pixels, Fourcc::Abgr8888, (1920, 1080), 1, Transform::Normal, None);
        let started = std::time::Instant::now();
        let mut seen = Vec::new();
        for frame in 0..60 {
            // Moves, so everything has to be drawn and copied each time.
            let at = (f64::from(frame % 2), 0.0);
            let element =
                MemoryRenderBufferRenderElement::from_buffer(&mut main, at, &source, None, None, None, Kind::Unspecified).unwrap();
            let shown = copy.draw(&mut main, &mut other, &[element.into()]).unwrap();
            if let Some(new) = screen.draw(&mut other, &[shown], |_, pixels| pixels.to_vec()).unwrap() {
                seen = new;
            }
        }
        eprintln!("{:.1} ms for each whole picture, read back once more", started.elapsed().as_secs_f64() * 1000.0 / 60.0);
        assert_eq!(seen.len(), 1920 * 1080 * 4);
        assert_eq!(&seen[1920 * 4 * 100 + 400..][..3], &[255, 0, 0]);
        assert_eq!(&seen[1920 * 4 * 1000 + 400..][..3], &[0, 255, 0]);
    }
}
