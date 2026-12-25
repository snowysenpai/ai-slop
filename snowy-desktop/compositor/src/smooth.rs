//! Small pictures of windows without jagged letters: each point is the mean of everything that it covers in the window,
//! where a graphics card by itself looks at only four points of it.

use smithay::backend::renderer::element::surface::WaylandSurfaceRenderElement;
use smithay::backend::renderer::element::utils::{CropRenderElement, RescaleRenderElement};
use smithay::backend::renderer::element::{Element, Id, Kind, RenderElement};
use smithay::backend::renderer::gles::{GlesError, GlesFrame, GlesRenderer, GlesTexProgram};
use smithay::backend::renderer::utils::{CommitCounter, DamageSet, OpaqueRegions};
use smithay::utils::{Buffer, Physical, Rectangle, Scale, Transform};
use tracing::warn;

type Inner = CropRenderElement<RescaleRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>>;

/// Up to 16 looks at the texture, each between four of its points: enough down to an eighth.
const SHADER: &str = r#"#version 100
//_DEFINES_
#if defined(EXTERNAL)
#extension GL_OES_EGL_image_external : require
#endif
#extension GL_OES_standard_derivatives : require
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
void main() {
    vec2 right = dFdx(v_coords) * 0.25;
    vec2 down = dFdy(v_coords) * 0.25;
    vec4 color = vec4(0.0);
    for (int y = 0; y < 4; y++) {
        for (int x = 0; x < 4; x++) {
            color += texture2D(tex, v_coords + right * (float(x) - 1.5) + down * (float(y) - 1.5));
        }
    }
    color *= 0.0625;
#if defined(NO_ALPHA)
    color.a = 1.0;
#endif
    gl_FragColor = color * alpha;
}
"#;

#[derive(Default)]
pub struct Smoother {
    program: Option<GlesTexProgram>,
    broken: bool,
}

impl Smoother {
    /// `None` if the graphics card cannot do it; the pictures are drawn all the same.
    pub fn program(&mut self, renderer: &mut GlesRenderer) -> Option<GlesTexProgram> {
        if self.program.is_none() && !self.broken {
            match renderer.compile_custom_texture_shader(SHADER, &[]) {
                Ok(program) => self.program = Some(program),
                Err(err) => {
                    self.broken = true;
                    warn!("small pictures of windows are not smooth: {err}");
                }
            }
        }
        self.program.clone()
    }
}

pub struct Smooth {
    pub inner: Inner,
    pub program: Option<GlesTexProgram>,
}

impl Element for Smooth {
    fn id(&self) -> &Id {
        self.inner.id()
    }

    fn current_commit(&self) -> CommitCounter {
        self.inner.current_commit()
    }

    fn src(&self) -> Rectangle<f64, Buffer> {
        self.inner.src()
    }

    fn geometry(&self, scale: Scale<f64>) -> Rectangle<i32, Physical> {
        self.inner.geometry(scale)
    }

    fn transform(&self) -> Transform {
        self.inner.transform()
    }

    fn damage_since(&self, scale: Scale<f64>, commit: Option<CommitCounter>) -> DamageSet<i32, Physical> {
        // Every point also depends on its neighbours, so a change reaches a little further.
        let whole = Rectangle::from_size(self.geometry(scale).size);
        let grown = self.inner.damage_since(scale, commit).into_iter().filter_map(|mut part| {
            part.loc -= (1, 1).into();
            part.size += (2, 2).into();
            part.intersection(whole)
        });
        grown.collect()
    }

    fn opaque_regions(&self, scale: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        self.inner.opaque_regions(scale)
    }

    fn alpha(&self) -> f32 {
        self.inner.alpha()
    }

    fn kind(&self) -> Kind {
        self.inner.kind()
    }
}

impl RenderElement<GlesRenderer> for Smooth {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        opaque_regions: &[Rectangle<i32, Physical>],
    ) -> Result<(), GlesError> {
        if let Some(program) = &self.program {
            frame.override_default_tex_program(program.clone(), Vec::new());
        }
        let drawn = RenderElement::<GlesRenderer>::draw(&self.inner, frame, src, dst, damage, opaque_regions);
        frame.clear_tex_program_override();
        drawn
    }
}
