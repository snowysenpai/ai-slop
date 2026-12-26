//! Screenshots: the picture goes to the shell through a file, which lets the user cut it and saves it.

use std::path::PathBuf;

use serde::Serialize;
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::desktop::Window;
use smithay::output::Output;
use smithay::utils::{Physical, Rectangle};
use tracing::warn;

use crate::copy::Canvas;
use crate::frame::with_title;
use crate::state::{Backend, Snowy};
use crate::windows::{decorated, Mode};

/// The picture of one screen.
#[derive(Serialize)]
pub struct Shot {
    pub output: String,
    pub width: i32,
    pub height: i32,
    pub windows: Vec<[i32; 4]>,
}

impl Snowy {
    /// Takes a picture of the screen in use. `cut` lets the user choose a part of it, or of any other screen.
    pub fn capture(&mut self, cut: bool) {
        if self.lock.is_some() || self.welcome.is_some() {
            return;
        }
        let Some(front) = self.output_at_pointer() else { return };
        let others = self.space.outputs().filter(|output| cut && **output != front).cloned().collect::<Vec<_>>();
        let mut backend = std::mem::replace(&mut self.backend, Backend::Starting);
        let mut shots = Vec::new();
        for output in std::iter::once(front).chain(others) {
            let result = match &mut backend {
                Backend::Nested(nested) => self.take(nested.renderer(), &output, shots.len()),
                Backend::Hardware(hardware) => self.take(&mut hardware.renderer, &output, shots.len()),
                Backend::Starting => Err("nothing is on the screen yet".into()),
            };
            match result {
                Ok(shot) => shots.push(shot),
                Err(err) => {
                    warn!("could not take a picture of the screen {}: {err}", output.name());
                    // The first one has to be the screen in use.
                    if shots.is_empty() {
                        break;
                    }
                }
            }
        }
        self.backend = backend;
        if !shots.is_empty() {
            let first = shots.remove(0);
            self.tell_captured(&first, cut, &shots);
        }
    }

    fn take(&mut self, renderer: &mut GlesRenderer, output: &Output, number: usize) -> Result<Shot, Box<dyn std::error::Error>> {
        let mode = output.current_mode().ok_or("it is off")?;
        let size = output.current_transform().transform_size(mode.size);
        let path = self.capture_path(number);
        let elements = self.scene().elements(renderer, output, false);
        let mut canvas = Canvas::new(renderer, size, output.current_scale().fractional_scale())?;
        canvas.draw(renderer, &elements, |_, pixels| std::fs::write(&path, pixels))?.transpose()?;
        Ok(Shot { output: output.name(), width: size.w, height: size.h, windows: self.windows_in(output) })
    }

    /// Where the windows are in the picture of a screen, with their title bars, from front to back.
    fn windows_in(&self, output: &Output) -> Vec<[i32; 4]> {
        let screen = self.screen_of(Some(output));
        let place = |window: &Window| {
            let entry = self.windows.iter().find(|e| e.window == *window)?;
            let content = self.space.element_geometry(window)?;
            let whole = if entry.mode != Mode::Fullscreen && decorated(window) { with_title(content) } else { content };
            let mut seen = whole.intersection(screen).filter(|seen| !seen.is_empty())?;
            seen.loc -= screen.loc;
            let real: Rectangle<i32, Physical> = seen.to_physical_precise_round(output.current_scale().fractional_scale());
            Some([real.loc.x, real.loc.y, real.size.w, real.size.h])
        };
        self.space.elements().rev().filter_map(place).collect()
    }

    /// Beside the socket, where only the user can read it. The shell deletes the file.
    fn capture_path(&self, number: usize) -> PathBuf {
        self.ipc.path.with_extension(if number == 0 { "rgba".into() } else { format!("{number}.rgba") })
    }
}
