//! A cloud on the GPU, and the point pass: every shown cloud drawn into its
//! own color and depth textures, then composited with eye-dome lighting.

// ========================================== Imports ========================================== {{{

use std::{cell::RefCell, convert::Infallible};
use three_d::{
    ClearState, Context, DepthTest, DepthTexture2D, HasContext, Interpolation, Program, RenderStates, RenderTarget, Texture2D,
    VertexBuffer, Wrapping, context,
};
use three_d_asset::{Camera, ProjectionType, Vec2, Vec3, Viewport, vec2};

use super::{PointsIn, RenderError, RenderResult, Shade, Style, px_f32};

// }}}

// ========================================= Constants ========================================= {{{

// The color is the layer's style: `mode` 0 its own colors, 1 the flat
// `tint`, 2 the normal's direction as a normal map, 3 a ramp from `rampA` to
// `rampB` over `lo..lo + span` of the coordinate `axis` (0..2) or, with axis
// 3, of the attribute `scalar`, 4 the same through the five stops of
// `scale`. An attribute the mode doesn't read may be unbound: GL gives it a
// constant.
pub(super) const VS: &str = include_str!("shaders/points_vs.glsl");

pub(super) const FS: &str = include_str!("shaders/points_fs.glsl");

// Eye-dome lighting (Boucheny 2009): points are drawn to their own color +
// depth textures, then composited with each pixel darkened by how much its
// neighbors are closer to the eye. Gives flat clouds their depth and
// outlines. The depth is written back, so meshes and points still hide each
// other correctly.
const EDL_VS: &str = include_str!("shaders/edl_vs.glsl");

const EDL_FS: &str = include_str!("shaders/edl_fs.glsl");

// }}}

// =========================================== Points ========================================== {{{

/// A cloud on the GPU: everything any color mode needs, uploaded once.
pub(super) struct Points {
    pos: VertexBuffer<[f32; 3]>,
    /// sRGB bytes and an unused 255: an integer attribute, the shader
    /// divides it by 255
    color: Option<VertexBuffer<[u8; 4]>>,
    normal: Option<VertexBuffer<[f32; 3]>>,
    /// None for a field that didn't run along the points
    fields: Vec<Option<Field>>,
    /// the range of x, y and z, as `field_range` gives it: the axis ramps'
    axes: [(f32, f32); 3],
    n: i32,
}

/// A scalar field on the GPU and its range, as `field_range` gives it.
struct Field {
    values: VertexBuffer<f32>,
    range: (f32, f32),
}

impl Points {
    /// `input` on the GPU.
    pub(super) fn new(ctx: &Context, input: PointsIn<'_>) -> RenderResult<Self> {
        let count = input.points.len();
        let n = i32::try_from(count).map_err(|_err| RenderError::TooManyPoints { count })?;
        let axes = [0, 1, 2].map(|a| range(input.points.iter().filter_map(|p| p.get(a).copied())));
        // a column shorter than the points would have GL read past its end
        let column = |v: Option<&[[f32; 3]]>| Some(VertexBuffer::new_with_data(ctx, v.filter(|v| v.len() == count)?));
        // a short field stays in its place, so `Shade::Field` keeps its index;
        // a NaN or infinite value goes up as the ramp's low end, since the
        // shader's clamp of a NaN is undefined
        let fields = input.fields.into_iter().map(|f| {
            let f = Some(f).filter(|f| f.len() == count)?;
            let range = field_range(&f);
            let f: Vec<f32> = f.into_iter().map(|v| if v.is_finite() { v } else { range.0 }).collect();
            Some(Field {
                values: VertexBuffer::new_with_data(ctx, &f),
                range,
            })
        });
        // a normal PCL couldn't estimate comes as NaN: up as the zero
        // normal, mid-grey in the normals mode, not the shader's NaN (a
        // copy only then: the viewer keeps the normals it lends)
        let finite = |n: &[f32; 3]| n.iter().all(|c| c.is_finite());
        let normals = input.normals.map(|v| {
            if v.iter().all(finite) {
                v
            } else {
                v.iter().map(|n| if finite(n) { *n } else { [0.0; 3] }).collect()
            }
        });
        Ok(Self {
            pos: VertexBuffer::new_with_data(ctx, &input.points),
            color: (input.colors)
                .filter(|v| v.len() == count)
                .map(|v| VertexBuffer::new_with_data(ctx, rgba(v).as_chunks().0)),
            normal: column(normals.as_deref()),
            fields: fields.collect(),
            axes,
            n,
        })
    }

    /// Draws the points with `style`, binding only what its shade reads.
    /// What the layer lacks draws as the height ramp, today's rule without colors.
    pub(super) fn draw(&self, prog: &Program, ctx: &Context, vp: Viewport, style: Style) {
        prog.use_uniform("psize", style.size);
        prog.use_vertex_attribute("pos", &self.pos);
        let height = (3_i32, 2_i32, self.axes[2]);
        let (mode, axis, (lo, span)) = match style.shade {
            Shade::Height => height,
            Shade::Rgb => self.color.as_ref().map_or(height, |c| {
                prog.use_vertex_attribute("color", c);
                (0, 0, (0.0, 1.0))
            }),
            Shade::Tint => (1, 0, (0.0, 1.0)),
            Shade::Normals => self.normal.as_ref().map_or(height, |nb| {
                prog.use_vertex_attribute("normal", nb);
                (2, 0, (0.0, 1.0))
            }),
            Shade::Axis(a) => match (i32::try_from(a), self.axes.get(a)) {
                (Ok(axis), Some(r)) => (4, axis, *r),
                _ => height,
            },
            Shade::Field(f) => self.fields.get(f).and_then(Option::as_ref).map_or(height, |f| {
                prog.use_vertex_attribute("scalar", &f.values);
                (4, 3, f.range)
            }),
        };
        prog.use_uniform("mode", mode);
        prog.use_uniform("axis", axis);
        prog.use_uniform("tint", Vec3::from(style.tint));
        prog.use_uniform("lo", lo);
        prog.use_uniform("span", span);
        // SAFETY: the buffers bound above hold n vertices each
        prog.draw_with(RenderStates::default(), vp, || unsafe {
            ctx.draw_arrays(context::POINTS, 0, self.n);
        });
    }
}

// }}}

// ======================================= Eye-dome pass ======================================= {{{

/// The pass that composites clouds with eye-dome lighting: its shader, the
/// triangle it draws and the textures the clouds go to.
pub(super) struct Edl {
    ctx: Context,
    program: Program,
    /// one triangle covering the screen (a real buffer: three-d unbinds the
    /// VAO after every draw, and only binding an attribute brings it back)
    tri: VertexBuffer<Vec2>,
    /// the points' own color and depth textures, kept while the size holds
    targets: RefCell<Option<(u32, u32, Texture2D, DepthTexture2D)>>,
}

impl Edl {
    pub(super) fn new(ctx: &Context) -> RenderResult<Self> {
        Ok(Self {
            ctx: ctx.clone(),
            program: Program::from_source(ctx, EDL_VS, EDL_FS).map_err(|e| RenderError::Gl {
                step: "build the eye-dome shader",
                source: e.into(),
            })?,
            targets: RefCell::default(),
            tri: VertexBuffer::new_with_data(ctx, &[vec2(0.0, 0.0), vec2(2.0, 0.0), vec2(0.0, 2.0)]),
        })
    }

    /// The `clouds`, each with its style, into their own color and depth textures through `prog` (the point
    /// shader, its ramp and scale the theme's), then onto `target` with
    /// eye-dome lighting.
    pub(super) fn render<'a>(
        &self,
        prog: &Program,
        ramp: [Vec3; 2],
        scale: &[Vec3; 5],
        target: &RenderTarget,
        cam: &Camera,
        clouds: impl Iterator<Item = (&'a Points, Style)>,
    ) {
        let (ctx, vp) = (&self.ctx, cam.viewport());
        let mut cache = self.targets.borrow_mut();
        if !matches!(&*cache, Some((w, h, ..)) if *w == vp.width && *h == vp.height) {
            *cache = None;
        }
        let (_, _, color, depth) = cache.get_or_insert_with(|| {
            let color = Texture2D::new_empty::<[u8; 4]>(
                ctx,
                vp.width,
                vp.height,
                Interpolation::Nearest,
                Interpolation::Nearest,
                None,
                Wrapping::ClampToEdge,
                Wrapping::ClampToEdge,
            );
            let depth = DepthTexture2D::new::<f32>(ctx, vp.width, vp.height, Wrapping::ClampToEdge, Wrapping::ClampToEdge);
            (vp.width, vp.height, color, depth)
        });
        // the points' camera draws at the origin of their own textures
        let mut own = cam.clone();
        own.set_viewport(Viewport::new_at_origo(vp.width, vp.height));
        let Ok(_) = RenderTarget::new(color.as_color_target(None), depth.as_depth_target())
            .clear(ClearState::color_and_depth(0.0, 0.0, 0.0, 0.0, 1.0))
            .write::<Infallible>(|| {
                prog.use_uniform("mvp", own.projection() * own.view());
                let [ramp_a, ramp_b] = ramp;
                prog.use_uniform("rampA", ramp_a);
                prog.use_uniform("rampB", ramp_b);
                prog.use_uniform_array("scale", scale);
                for (points, style) in clouds {
                    points.draw(prog, ctx, own.viewport(), style);
                }
                Ok(())
            });
        let e = &self.program;
        e.use_texture("colorTex", color);
        e.use_depth_texture("depthTex", depth);
        e.use_uniform("near", cam.z_near());
        e.use_uniform("far", cam.z_far());
        let ortho = matches!(cam.projection_type(), ProjectionType::Orthographic { .. });
        e.use_uniform("ortho", i32::from(ortho));
        // sample radius ~1.5 px at 1080p, scaled with the image
        let r = (px_f32(vp.height) / 720.0).max(1.0);
        e.use_uniform("px", vec2(r / px_f32(vp.width), r / px_f32(vp.height)));
        e.use_uniform("strength", 6.0_f32);
        e.use_vertex_attribute("corner", &self.tri);
        let Ok(_) = target.write::<Infallible>(|| {
            e.draw_arrays(
                RenderStates {
                    depth_test: DepthTest::LessOrEqual,
                    ..Default::default()
                },
                vp,
                3,
            );
            Ok(())
        });
    }
}

// }}}

// ========================================== Helpers ========================================== {{{

/// Where a ramp starts and how far it goes: `(lo, span)` over the finite
/// values, span 1.0 when they're all one value or there are none, so the
/// shader never divides by zero.
#[must_use]
fn field_range(v: &[f32]) -> (f32, f32) {
    range(v.iter().copied())
}

/// `field_range` over any values: a cloud's coordinates along one axis too.
fn range(v: impl Iterator<Item = f32>) -> (f32, f32) {
    let (lo, hi) = v
        .filter(|x| x.is_finite())
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), x| (lo.min(x), hi.max(x)));
    match (lo.is_finite(), hi > lo) {
        (false, _) => (0.0, 1.0),
        (true, true) => (lo, hi - lo),
        (true, false) => (lo, 1.0),
    }
}

/// `colors` as four bytes each, the fourth 255: a vertex format every GL
/// driver fetches as it is (three bytes is optional in Vulkan, which zink
/// runs GL on). The colors' own allocation, grown: no second vector is
/// built beside it (glibc remaps a big one's pages, it doesn't copy them).
fn rgba(colors: Vec<[u8; 3]>) -> Vec<u8> {
    let n = colors.len();
    let mut c = colors.into_flattened();
    c.resize(4 * n, 255);
    // from the back: a color moves only over bytes already moved
    for i in (0..n).rev() {
        c.copy_within(3 * i..3 * i + 3, 4 * i);
        if let Some(a) = c.get_mut(4 * i + 3) {
            *a = 255;
        }
    }
    c
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_of_constant_and_nan_field() {
        assert_eq!(field_range(&[2.0, 2.0, f32::NAN]), (2.0, 1.0));
        assert_eq!(field_range(&[]), (0.0, 1.0));
        assert_eq!(field_range(&[1.0, 3.0]), (1.0, 2.0));
    }

    #[test]
    fn colors_go_up_as_four_bytes() {
        let c = rgba(vec![[1, 2, 3], [4, 5, 6], [7, 8, 9]]);
        assert_eq!(c, [1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255]);
        assert_eq!(rgba(vec![]), Vec::<u8>::new());
    }
}

// }}}
