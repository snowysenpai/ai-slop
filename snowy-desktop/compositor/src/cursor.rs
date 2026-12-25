//! Mouse pointer images from the installed cursor theme.

use std::collections::HashMap;
use std::time::Duration;

use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use smithay::input::pointer::CursorIcon;
use smithay::utils::{Physical, Point, Size, Transform};
use xcursor::parser::{parse_xcursor, Image};
use xcursor::CursorTheme;

pub struct Frame {
    pub buffer: MemoryRenderBuffer,
    pub size: Size<i32, Physical>,
    pub hotspot: Point<i32, Physical>,
    millis: u32,
}

pub struct Cursors {
    theme: CursorTheme,
    size: u32,
    loaded: HashMap<(CursorIcon, u32), Vec<Frame>>,
}

impl Cursors {
    pub fn load() -> Self {
        let chosen = std::env::var("XCURSOR_THEME").unwrap_or_default();
        // The chosen theme may have been removed since.
        let theme = [chosen.as_str(), "breeze_cursors", "Adwaita", "default"]
            .into_iter()
            .map(CursorTheme::load)
            .find(|theme| ["default", "left_ptr"].iter().any(|name| theme.load_icon(name).is_some()))
            .unwrap_or_else(|| CursorTheme::load("default"));
        let size = std::env::var("XCURSOR_SIZE").ok().and_then(|s| s.parse().ok()).unwrap_or(24);
        Self { theme, size, loaded: HashMap::new() }
    }

    /// The image to show at a time, as cursors can be animated.
    pub fn get(&mut self, icon: CursorIcon, time: Duration, scale: f64) -> &Frame {
        let (theme, size) = (&self.theme, (f64::from(self.size) * scale).round() as u32);
        let frames = self.loaded.entry((icon, size)).or_insert_with(|| {
            let names = std::iter::once(icon.name()).chain(icon.alt_names().iter().copied()).chain(["default", "left_ptr"]);
            names.into_iter().find_map(|name| load(theme, name, size)).unwrap_or_else(|| vec![fallback()])
        });
        let total: u32 = frames.iter().map(|f| f.millis).sum();
        let mut at = if total == 0 { 0 } else { (time.as_millis() % u128::from(total)) as u32 };
        let index = frames.iter().position(|f| {
            let here = at < f.millis;
            at = at.saturating_sub(f.millis);
            here
        });
        &frames[index.unwrap_or(0)]
    }

    pub fn animated(&self, icon: CursorIcon) -> bool {
        self.loaded.iter().any(|((of, _), frames)| *of == icon && frames.len() > 1)
    }
}

fn load(theme: &CursorTheme, name: &str, size: u32) -> Option<Vec<Frame>> {
    let images = parse_xcursor(&std::fs::read(theme.load_icon(name)?).ok()?)?;
    let nearest = images.iter().map(|i| i.size).min_by_key(|s| s.abs_diff(size))?;
    Some(images.iter().filter(|i| i.size == nearest).map(frame).collect())
}

fn frame(image: &Image) -> Frame {
    let size = (image.width as i32, image.height as i32);
    Frame {
        buffer: MemoryRenderBuffer::from_slice(&image.pixels_rgba, Fourcc::Argb8888, size, 1, Transform::Normal, None),
        size: size.into(),
        hotspot: (image.xhot as i32, image.yhot as i32).into(),
        millis: image.delay,
    }
}

/// A plain arrow for systems without any cursor theme.
fn fallback() -> Frame {
    const SIZE: usize = 16;
    let mut pixels = Vec::with_capacity(SIZE * SIZE * 4);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let edge = x == 0 || x == y || y == SIZE - 1;
            let value = if x > y { [0; 4] } else if edge { [0, 0, 0, 255] } else { [255; 4] };
            pixels.extend(value);
        }
    }
    let size = (SIZE as i32, SIZE as i32);
    Frame {
        buffer: MemoryRenderBuffer::from_slice(&pixels, Fourcc::Argb8888, size, 1, Transform::Normal, None),
        size: size.into(),
        hotspot: (0, 0).into(),
        millis: 0,
    }
}
