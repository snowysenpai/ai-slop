//! Running as a window inside another desktop, for testing.

use smithay::backend::renderer::damage::OutputDamageTracker;
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::backend::renderer::ImportDma;
use smithay::backend::winit::{self, WinitEvent, WinitGraphicsBackend};
use smithay::output::{Mode, Output, PhysicalProperties, Subpixel};
use smithay::reexports::calloop::EventLoop;
use smithay::utils::{Rectangle, Transform};
use tracing::warn;

use crate::render::BACKGROUND;
use crate::state::{Backend, Snowy};

pub struct Nested {
    backend: WinitGraphicsBackend<GlesRenderer>,
    damage: OutputDamageTracker,
    output: Output,
    /// A second screen that is only seen in screenshots, with SNOWY_EXTRA_SCREEN=1. With "both" the
    /// pointer reaches it: the window is then as wide as the two for the mouse.
    extra: Option<Output>,
}

impl Nested {
    pub fn renderer(&mut self) -> &mut GlesRenderer {
        self.backend.renderer()
    }
}

pub fn init(event_loop: &EventLoop<'static, Snowy>, state: &mut Snowy) -> Result<(), Box<dyn std::error::Error>> {
    let (mut backend, events) = winit::init::<GlesRenderer>()?;
    let mode = Mode { size: backend.window_size(), refresh: 60_000 };
    let output = Output::new(
        "nested".into(),
        PhysicalProperties { size: (0, 0).into(), subpixel: Subpixel::Unknown, make: "Snowy".into(), model: "Window".into() },
    );
    output.create_global::<Snowy>(&state.display);
    output.change_current_state(Some(mode), Some(Transform::Flipped180), None, Some((0, 0).into()));
    output.set_preferred(mode);
    state.space.map_output(&output, (0, 0));

    let extra = std::env::var_os("SNOWY_EXTRA_SCREEN").is_some().then(|| {
        // Named like a built-in one, so that the visible screen is the external one.
        let extra = Output::new("eDP-0".into(), output.physical_properties());
        extra.create_global::<Snowy>(&state.display);
        extra.change_current_state(Some(mode), Some(Transform::Normal), None, Some((mode.size.w, 0).into()));
        state.space.map_output(&extra, (mode.size.w, 0));
        extra
    });

    let formats = backend.renderer().dmabuf_formats();
    state.dmabuf_state.create_global::<Snowy>(&state.display, formats);
    let damage = OutputDamageTracker::from_output(&output);
    state.backend = Backend::Nested(Box::new(Nested { backend, damage, output, extra }));

    event_loop.handle().insert_source(events, |event, _, state| match event {
        WinitEvent::Resized { size, .. } => {
            if let Backend::Nested(nested) = &state.backend {
                let output = nested.output.clone();
                output.change_current_state(Some(Mode { size, refresh: 60_000 }), None, None, None);
                smithay::desktop::layer_map_for_output(&output).arrange();
                if let Some(lock) = &state.lock {
                    lock.resize(|o| state.screen_of(Some(o)).size);
                }
                state.refit();
            }
        }
        WinitEvent::Input(event) => state.input(event),
        WinitEvent::Redraw => {
            if let Err(err) = draw(state) {
                warn!("could not draw: {err}");
            }
        }
        WinitEvent::CloseRequested => state.signal.stop(),
        WinitEvent::Focus(_) => {}
    })?;
    Ok(())
}

fn draw(state: &mut Snowy) -> Result<(), Box<dyn std::error::Error>> {
    let mut backend = std::mem::replace(&mut state.backend, Backend::Starting);
    let drawn = match &mut backend {
        Backend::Nested(nested) => draw_on(state, nested),
        _ => Ok(()),
    };
    state.backend = backend;
    drawn
}

fn draw_on(state: &mut Snowy, nested: &mut Nested) -> Result<(), Box<dyn std::error::Error>> {
    let whole = Rectangle::from_size(nested.backend.window_size());
    {
        let (renderer, mut framebuffer) = nested.backend.bind()?;
        let elements = state.scene().elements(renderer, &nested.output, true);
        nested.damage.render_output(renderer, &mut framebuffer, 0, &elements, BACKGROUND)?;
    }
    nested.backend.submit(Some(&[whole]))?;
    nested.backend.window().set_cursor_visible(false);
    nested.backend.window().request_redraw();
    let output = nested.output.clone();
    let extra = nested.extra.clone();
    state.send_frames(&output);
    if let Some(extra) = extra {
        state.send_frames(&extra);
    }
    Ok(())
}
