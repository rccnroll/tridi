//! The scene: one layer per opened file (points with eye-dome lighting, or
//! a mesh), the axis triad and the ground grid.

// ========================================== Imports ========================================== {{{

use std::{cell::RefCell, convert::Infallible};
use three_d::{
    AmbientLight, AxisAlignedBoundingBox, Blend, Camera, ClearState, Context, CpuModel, Cull, DepthTest, DepthTexture2D, DirectionalLight,
    Geometry, HasContext, InnerSpace, Interpolation, Mat4, Model, PhysicalMaterial, Program, RenderStates, RenderTarget, Srgba, Texture2D,
    Vec2, Vec3, VertexBuffer, Viewer, Viewport, Wrapping, WriteMask, context, degrees, vec2, vec3,
};

use three_d_asset::{Geometry as Shape, Indices, ProjectionType};

use crate::{
    color::{field_range, range},
    render::{RenderError, RenderResult, px_f32},
};

// }}}

// ========================================= Constants ========================================= {{{

// The color is the layer's style: `mode` 0 its own colors, 1 the flat
// `tint`, 2 the normal's direction as a normal map, 3 a ramp from `rampA` to
// `rampB` over `lo..lo + span` of the coordinate `axis` (0..2) or, with axis
// 3, of the attribute `scalar`, 4 the same through the five stops of
// `scale`. An attribute the mode doesn't read may be unbound: GL gives it a
// constant.
const VS: &str = "
uniform mat4 mvp;
uniform float psize;
uniform int mode;
uniform int axis;
uniform vec3 tint;
uniform vec3 rampA;
uniform vec3 rampB;
uniform vec3 scale[5];
uniform float lo;
uniform float span;
in vec3 pos;
in vec3 color;
in vec3 normal;
in float scalar;
out vec3 col;
void main() {
    gl_Position = mvp * vec4(pos, 1.0);
    gl_PointSize = psize;
    if (mode == 0) {
        col = color;
    } else if (mode == 1) {
        col = tint;
    } else if (mode == 2) {
        col = normal * 0.5 + 0.5;
    } else {
        float s = axis == 0 ? pos.x : axis == 1 ? pos.y : axis == 2 ? pos.z : scalar;
        float t = clamp((s - lo) / span, 0.0, 1.0);
        if (mode == 3) {
            col = mix(rampA, rampB, t);
        } else {
            float x = t * 4.0;
            int i = int(min(floor(x), 3.0));
            col = mix(scale[i], scale[i + 1], x - float(i));
        }
    }
}";

const FS: &str = "
in vec3 col;
layout (location = 0) out vec4 outColor;
void main() { outColor = vec4(col, 1.0); }";

// The grid's lines: one color, see-through (with VS, whose color goes unused).
const LINE_FS: &str = "
uniform vec4 rgba;
layout (location = 0) out vec4 outColor;
void main() { outColor = rgba; }";

/// the grid's opacity over what's behind it
const GRID_ALPHA: f32 = 0.35;

/// the grid's lines each way from the one nearest the target, per unit of
/// the view's width over its height (a step is a 19th of the height at
/// most, so 10 reach a square view's side), and at most, however wide the
/// window and far in the view
const GRID_REACH: f32 = 20.0;

const GRID_REACH_MAX: i16 = 80;

// Eye-dome lighting (Boucheny 2009): points are drawn to their own color +
// depth textures, then composited with each pixel darkened by how much its
// neighbors are closer to the eye. Gives flat clouds their depth and
// outlines. The depth is written back, so meshes and points still hide each
// other correctly.
const EDL_VS: &str = "
in vec2 corner;
out vec2 uv;
void main() {
    uv = corner;
    gl_Position = vec4(corner * 2.0 - 1.0, 0.0, 1.0);
}";

const EDL_FS: &str = "
uniform sampler2D colorTex;
uniform sampler2D depthTex;
uniform float near;
uniform float far;
uniform int ortho;
uniform vec2 px;
uniform float strength;
in vec2 uv;
layout (location = 0) out vec4 outColor;
// log2 of the eye-space distance: an orthographic depth is linear, a
// perspective one hyperbolic
float logz(float d) {
    if (ortho == 1) return log2(near + d * (far - near));
    float z = d * 2.0 - 1.0;
    return log2(2.0 * near * far / (far + near - z * (far - near)));
}
void main() {
    float d = texture(depthTex, uv).r;
    if (d >= 1.0) discard;
    float c = logz(d);
    float s = 0.0;
    for (int i = 0; i < 8; i++) {
        float a = float(i) * 0.785398;
        float n = texture(depthTex, uv + vec2(cos(a), sin(a)) * px).r;
        s += max(0.0, c - (n >= 1.0 ? log2(far) : logz(n)));
    }
    // half its color at the darkest: a far point seen through a gap in a
    // sparse cloud stays its color, not a black speck
    vec4 color = texture(colorTex, uv);
    outColor = vec4(color.rgb * max(exp(-strength * s), 0.5), color.a);
    gl_FragDepth = d;
}";

/// vertical field of view, degrees
pub const FOV: f32 = 45.0;

// }}}

// =========================================== Input =========================================== {{{

/// One opened file, ready for the GPU: a cloud or a mesh.
pub enum Input {
    Points(PointsIn),
    Mesh(CpuModel),
}

/// A cloud as the scene takes it: what each color mode needs, uploaded once.
/// Colors, normals and every field run along `points`.
pub struct PointsIn {
    pub points: Vec<[f32; 3]>,
    pub colors: Option<Vec<[f32; 3]>>,
    pub normals: Option<Vec<[f32; 3]>>,
    pub fields: Vec<Vec<f32>>,
}

// }}}

// =========================================== Style =========================================== {{{

/// Where a layer's color comes from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shade {
    /// the file's own colors (a mesh: its own colors or material)
    Rgb,
    /// one flat color, `Style::tint`
    Tint,
    /// the normal's direction, x y z as r g b
    Normals,
    /// the theme's scale along an axis, 0 x, 1 y, 2 z
    Axis(usize),
    /// the theme's scale over a field: its index in `PointsIn::fields`
    Field(usize),
    /// the theme's two-color ramp along z: a file's height at the start
    Height,
}

/// How a layer is drawn this frame.
#[derive(Debug, Clone, Copy, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent switches, any mix of them valid: no state to model"
)]
pub struct Style {
    /// point size, physical pixels
    pub size: f32,
    pub shade: Shade,
    pub tint: [f32; 3],
    pub wire: bool,
    pub flat: bool,
    pub cull: bool,
    /// see-through mesh parts drawn opaque, writing depth: what a thumbnail
    /// on no background needs to know they're there
    pub solid: bool,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            size: 2.0,
            shade: Shade::Rgb,
            tint: [0.0; 3],
            wire: false,
            flat: false,
            cull: false,
            solid: false,
        }
    }
}

// }}}

// =========================================== Scene =========================================== {{{

/// The default camera's side, from the scene's center: three-quarter from
/// the front-right, above, for a scene whose up axis is `up`.
pub(crate) fn iso_dir(up: Vec3) -> Vec3 {
    if up.y > 0.5 { vec3(1.0, 0.8, 1.0) } else { vec3(1.0, -1.0, 0.8) }.normalize()
}

/// The height `cam` shows at its target, in the scene's units: what the
/// grid's step follows as the view zooms, what a pixel of drag or a pan
/// step moves.
pub(crate) fn view_height(cam: &Camera) -> f32 {
    let d = (cam.position() - cam.target()).magnitude();
    match *cam.projection_type() {
        // three-d scales an orthographic height by the distance to the target
        ProjectionType::Orthographic { height } => d * height,
        ProjectionType::Perspective { field_of_view_y } | ProjectionType::Planar { field_of_view_y } => {
            2.0 * d * (field_of_view_y.0 / 2.0).tan()
        }
    }
}

/// The grid's lines each way from the target for a view `aspect` (width
/// over height): enough to the sides of a wide one, never past
/// `GRID_REACH_MAX`.
pub(crate) fn grid_reach(aspect: f32) -> i16 {
    let lines = (GRID_REACH * aspect.max(1.0)).ceil();
    if lines.is_finite() && lines < f32::from(GRID_REACH_MAX) {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "a whole number from 20 up to 80"
        )]
        let lines = lines as i16;
        lines
    } else {
        GRID_REACH_MAX
    }
}

/// A grid's step for an extent (the view's height at the target): 1, 2 or
/// 5 times a power of ten, the smallest that draws fewer than 20 lines
/// across it (so 8 at least). 1.0 for an extent that's zero or not finite.
pub(crate) fn grid_step(extent: f32) -> f32 {
    let e = f64::from(extent);
    if !(e.is_finite() && e > 0.0) {
        return 1.0;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "the log10 of a finite f32, within ±46"
    )]
    let k0 = (e / 20.0).log10().floor() as i32;
    // 10^k0 <= e / 20 < 10^(k0 + 1): the step is among these; a negative
    // power divides, so 2e-4 comes out as the f32 nearest to it
    let steps = (k0..=k0 + 1).flat_map(|k| {
        let p = 10_f64.powi(k.abs());
        [1.0, 2.0, 5.0].map(|m| if k < 0 { m / p } else { m * p })
    });
    let step = steps.into_iter().find(|s| s * 20.0 > e * (1.0 + 1e-6)).unwrap_or(e);
    #[expect(clippy::as_conversions, clippy::cast_possible_truncation, reason = "a step below an f32 extent")]
    let step = step as f32;
    step
}

/// The grid's lines on the GPU: their step, their reach each way, the
/// buffer and its vertex count.
type GridLines = (f32, i16, VertexBuffer<Vec3>, i32);

/// What goes on screen: one layer per opened file, plus the axis triad
/// and the ground grid.
pub struct Scene {
    ctx: Context,
    program: Program,
    edl: Program,
    /// one triangle covering the screen (a real buffer: three-d unbinds the
    /// VAO after every draw, and only binding an attribute brings it back)
    edl_tri: VertexBuffer<Vec2>,
    /// the points' own color and depth textures, kept while the size holds
    edl_targets: RefCell<Option<(u32, u32, Texture2D, DepthTexture2D)>>,
    layers: Vec<Layer>,
    visible: Vec<bool>,
    /// the theme's ramp, low end to high
    ramp: [Vec3; 2],
    /// the theme's scale, low end to high
    scale: [Vec3; 5],
    /// the triad, when asked for: remade as layers come in
    with_axes: bool,
    axes: Option<(VertexBuffer<Vec3>, VertexBuffer<Vec3>)>,
    /// the grid, when asked for: its lines around the origin for one step
    /// and reach, remade when the zoom or the window changes those, and its
    /// vertex count; its
    /// shader is built the first time it's asked for, so thumbnails never
    /// build it
    with_grid: bool,
    grid: RefCell<Option<GridLines>>,
    line: Option<Program>,
    bb: AxisAlignedBoundingBox,
    /// +Z for scans and CAD, +Y when every file is glTF (its convention)
    up: Vec3,
}

impl Scene {
    /// With `axes`, the triad sits at the min corner of the bbox (size 20% of
    /// the largest extent, like 1.0). `ramp` and `scale` are the theme's.
    pub fn new(ctx: &Context, inputs: Vec<Input>, axes: bool, up: Vec3, ramp: [[f32; 3]; 2], scale: [[f32; 3]; 5]) -> RenderResult<Scene> {
        // SAFETY: a state flag on the context the caller made current
        unsafe { ctx.enable(context::PROGRAM_POINT_SIZE) };
        let mut scene = Scene {
            ctx: ctx.clone(),
            program: Program::from_source(ctx, VS, FS).map_err(|source| RenderError::Gl {
                step: "build the point shader",
                source,
            })?,
            edl: Program::from_source(ctx, EDL_VS, EDL_FS).map_err(|source| RenderError::Gl {
                step: "build the eye-dome shader",
                source,
            })?,
            edl_targets: RefCell::default(),
            edl_tri: VertexBuffer::new_with_data(ctx, &[vec2(0.0, 0.0), vec2(2.0, 0.0), vec2(0.0, 2.0)]),
            layers: vec![],
            visible: vec![],
            ramp: ramp.map(Vec3::from),
            scale: scale.map(Vec3::from),
            with_axes: axes,
            axes: None,
            with_grid: false,
            grid: RefCell::default(),
            line: None,
            bb: AxisAlignedBoundingBox::EMPTY,
            up,
        };
        for i in inputs {
            scene.add(i)?;
        }
        Ok(scene)
    }

    /// Adds a file's layer, visible; returns its index for `toggle`.
    pub fn add(&mut self, input: Input) -> RenderResult<usize> {
        let layer = match input {
            Input::Points(input) => {
                let ctx = &self.ctx;
                let count = input.points.len();
                let n = i32::try_from(count).map_err(|_err| RenderError::TooManyPoints { count })?;
                let axes = [0, 1, 2].map(|a| range(input.points.iter().filter_map(|p| p.get(a).copied())));
                let p: Vec<Vec3> = input.points.into_iter().map(Vec3::from).collect();
                self.bb.expand(&p);
                // a column shorter than the points would have GL read past its end
                let vec3s = |v: Option<Vec<[f32; 3]>>| {
                    let v = v.filter(|v| v.len() == count)?;
                    Some(VertexBuffer::new_with_data(ctx, &v.into_iter().map(Vec3::from).collect::<Vec<_>>()))
                };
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
                Layer::Points(Points {
                    pos: VertexBuffer::new_with_data(ctx, &p),
                    color: vec3s(input.colors),
                    // a normal PCL couldn't estimate comes as NaN: up as the zero
                    // normal, mid-grey in the normals mode, not the shader's NaN
                    normal: vec3s(input.normals.map(|v| {
                        let finite = |n: &[f32; 3]| n.iter().all(|c| c.is_finite());
                        v.into_iter().map(|n| if finite(&n) { n } else { [0.0; 3] }).collect()
                    })),
                    fields: fields.collect(),
                    axes,
                    n,
                })
            }
            Input::Mesh(m) => {
                let smooth = vec![self.model(&m)?];
                Layer::Mesh(RefCell::new(Mesh {
                    cpu: vec![m],
                    smooth,
                    flat: None,
                }))
            }
        };
        self.layers.push(layer);
        self.visible.push(true);
        self.place();
        Ok(self.layers.len() - 1)
    }

    /// Adds a mesh to layer `i`: a STEP file's solids, as they come. A
    /// layer of points takes none.
    pub fn add_to(&mut self, i: usize, m: CpuModel) -> RenderResult<()> {
        let smooth = self.model(&m)?;
        let ctx = self.ctx.clone();
        if let Some(Layer::Mesh(mesh)) = self.layers.get_mut(i) {
            let mesh = mesh.get_mut();
            // a flat copy already made gets the new piece too
            if let Some(flat) = &mut mesh.flat {
                flat.push(upload(&ctx, &flat_normals(&m))?);
            }
            mesh.smooth.push(smooth);
            mesh.cpu.push(m);
            self.place();
        }
        Ok(())
    }

    /// The mesh on the GPU, the bbox grown to hold it.
    fn model(&mut self, m: &CpuModel) -> RenderResult<Piece> {
        let piece = upload(&self.ctx, m)?;
        for part in piece.0.iter() {
            self.bb.expand_with_aabb(part.aabb());
        }
        Ok(piece)
    }

    /// Another theme's ramp and scale, from the next frame on.
    pub fn set_ramp(&mut self, ramp: [[f32; 3]; 2], scale: [[f32; 3]; 5]) {
        self.ramp = ramp.map(Vec3::from);
        self.scale = scale.map(Vec3::from);
    }

    /// X: the triad on or off.
    pub fn set_axes(&mut self, on: bool) {
        self.with_axes = on;
        self.place();
    }

    /// G: the ground grid on or off.
    pub fn set_grid(&mut self, on: bool) {
        if on && self.line.is_none() {
            match Program::from_source(&self.ctx, VS, LINE_FS) {
                Ok(p) => self.line = Some(p),
                Err(e) => warn!("no grid: cannot build its shader: {e}"),
            }
        }
        self.with_grid = on && self.line.is_some();
    }

    /// The triad where the bbox says, if asked for.
    fn place(&mut self) {
        self.place_axes();
    }

    /// The grid's step through `cam`, the side of its squares in the files'
    /// units, while it's shown: it follows the zoom, 8 to 19 squares across
    /// the view's height at the target.
    pub fn grid_size(&self, cam: &Camera) -> Option<f32> {
        (self.with_grid && !self.bb.is_empty()).then(|| grid_step(view_height(cam)))
    }

    /// The grid's two axes: the plane across the up axis.
    fn grid_axes(&self) -> (Vec3, Vec3) {
        if self.up.y > 0.5 {
            (Vec3::unit_x(), Vec3::unit_z())
        } else {
            (Vec3::unit_x(), Vec3::unit_y())
        }
    }

    /// Draws the grid through `cam`, `mvp` its matrix: in the plane through
    /// the bbox's lowest point along the up axis, `grid_reach` lines each
    /// way from the multiple of the step nearest the target. The lines are
    /// made around the origin, again only when the step or the reach
    /// changes, and moved under the target.
    fn draw_grid(&self, line: &Program, cam: &Camera, mvp: Mat4) {
        let Some(step) = self.grid_size(cam) else { return };
        let (a, b) = self.grid_axes();
        let lines = grid_reach(cam.viewport().aspect());
        let mut grid = self.grid.borrow_mut();
        if !matches!(&*grid, Some((s, l, ..)) if s.to_bits() == step.to_bits() && *l == lines) {
            let reach = step * f32::from(lines);
            let p: Vec<Vec3> = (-lines..=lines)
                .flat_map(|k| {
                    let t = step * f32::from(k);
                    [a * t - b * reach, a * t + b * reach, b * t - a * reach, b * t + a * reach]
                })
                .collect();
            *grid = i32::try_from(p.len())
                .ok()
                .map(|n| (step, lines, VertexBuffer::new_with_data(&self.ctx, &p), n));
        }
        let Some((_, _, pos, n)) = &*grid else { return };
        let target = cam.target();
        let snap = |d: Vec3| d * ((target.dot(d) / step).round() * step);
        let at = self.up * self.bb.min().dot(self.up) + snap(a) + snap(b);
        line.use_uniform("mvp", mvp * Mat4::from_translation(at));
        line.use_uniform("rgba", self.ramp[0].extend(GRID_ALPHA));
        line.use_vertex_attribute("pos", pos);
        let states = RenderStates {
            blend: Blend::TRANSPARENCY,
            write_mask: WriteMask::COLOR,
            depth_test: DepthTest::LessOrEqual,
            ..Default::default()
        };
        // SAFETY: the buffer bound just above holds the grid's n vertices
        line.draw_with(states, cam.viewport(), || unsafe {
            self.ctx.draw_arrays(context::LINES, 0, *n);
        });
    }

    /// The triad at the bbox's min corner, if asked for.
    fn place_axes(&mut self) {
        let ctx = &self.ctx;
        self.axes = None;
        if self.with_axes {
            let (lo, ext) = (self.bb.min(), self.bb.max() - self.bb.min());
            let size = match ext.x.max(ext.y).max(ext.z) * 0.2 {
                s if s > 0.0 => s,
                _ => 0.1,
            };
            let (mut p, mut c) = (vec![], vec![]);
            for axis in [Vec3::unit_x(), Vec3::unit_y(), Vec3::unit_z()] {
                p.extend([lo, lo + axis * size]);
                c.extend([axis, axis]);
            }
            self.axes = Some((VertexBuffer::new_with_data(ctx, &p), VertexBuffer::new_with_data(ctx, &c)));
        }
    }

    /// Half the diagonal of everything drawn: the scene's size.
    #[must_use]
    pub fn radius(&self) -> f32 {
        ((self.bb.max() - self.bb.min()).magnitude() * 0.5).max(1e-3)
    }

    /// Turns layer `i` (the i-th file read) off or on; returns whether it's
    /// now visible, None if there's no such layer.
    pub fn toggle(&mut self, i: usize) -> Option<bool> {
        let v = self.visible.get_mut(i)?;
        *v = !*v;
        Some(*v)
    }

    /// Which layers are on, in file order.
    pub fn visible(&self) -> &[bool] {
        &self.visible
    }

    /// Three-quarter view from the front-right, above, as close as it can be
    /// with all eight bbox corners on screen (and a small margin).
    pub fn camera(&self, vp: Viewport) -> Camera {
        self.camera_along(vp, iso_dir(self.up), self.up, FOV)
    }

    /// The camera on the side `dir` points to from the scene's center (a
    /// unit vector), `cam_up` up and `fov` degrees of field of view, as
    /// close as it can be with all eight bbox corners on screen (and a small
    /// margin).
    pub fn camera_along(&self, vp: Viewport, dir: Vec3, cam_up: Vec3, fov: f32) -> Camera {
        let right = cam_up.cross(dir).normalize();
        let up = dir.cross(right);
        let ty = (fov.to_radians() / 2.0).tan() / 1.08;
        let tx = ty * px_f32(vp.width) / px_f32(vp.height.max(1));
        let (lo, hi, radius) = (self.bb.min(), self.bb.max(), self.radius());
        let center = (lo + hi) * 0.5;
        let mut d = radius * 0.1;
        for i in 0..8 {
            let pick = |bit: usize, lo: f32, hi: f32| if i & bit == 0 { lo } else { hi };
            let v = vec3(pick(1, lo.x, hi.x), pick(2, lo.y, hi.y), pick(4, lo.z, hi.z)) - center;
            // the corner is at depth d - v·dir from the camera
            let z = v.dot(dir);
            d = d.max(z + v.dot(right).abs() / tx).max(z + v.dot(up).abs() / ty);
        }
        Camera::new_perspective(vp, center + dir * d, center, cam_up, degrees(fov), radius * 0.01, d + radius * 20.0)
    }

    /// Draws the shown layers, layer i with `styles[i]` (the default style
    /// past the end), the triad and the grid.
    pub fn render(&self, target: &RenderTarget, cam: &Camera, styles: &[Style]) {
        let style = |i: usize| styles.get(i).copied().unwrap_or_default();
        // headlight from above-left of the camera: faces turned different ways
        // get different shades (white parts would read flat with the light
        // straight from the eye), and nothing facing us is ever in the dark
        let ctx = &self.ctx;
        let ambient = AmbientLight::new(ctx, 0.35, Srgba::WHITE);
        let (view, up) = (cam.view_direction(), cam.up());
        let key = DirectionalLight::new(ctx, 1.6, Srgba::WHITE, view - up * 0.5 + view.cross(up) * 0.35);
        for (i, l) in self.shown() {
            if let Layer::Mesh(mesh) = l {
                mesh.borrow_mut().draw(ctx, target, cam, &[&ambient, &key], style(i));
            }
        }
        if self.shown().any(|(_, l)| matches!(l, Layer::Points(_))) {
            self.render_points(target, cam, &style);
        }
        let prog = &self.program;
        let mvp = cam.projection() * cam.view();
        let Ok(_) = target.write::<Infallible>(|| {
            // over what's drawn, behind what's in front of it, and not in
            // the depth a double click reads
            if let Some(line) = &self.line {
                self.draw_grid(line, cam, mvp);
            }
            if let Some((pos, col)) = &self.axes {
                prog.use_uniform("mvp", mvp);
                prog.use_uniform("mode", 0_i32);
                prog.use_vertex_attribute("pos", pos);
                prog.use_vertex_attribute("color", col);
                // three-d's Program only draws triangles: lines go straight to GL
                // SAFETY: the buffers bound just above hold the triad's 6 vertices
                prog.draw_with(RenderStates::default(), cam.viewport(), || unsafe {
                    ctx.draw_arrays(context::LINES, 0, 6);
                });
            }
            Ok(())
        });
    }

    /// The shown layers and their index.
    fn shown(&self) -> impl Iterator<Item = (usize, &Layer)> {
        self.layers
            .iter()
            .zip(&self.visible)
            .enumerate()
            .filter(|(_, (_, v))| **v)
            .map(|(i, (l, _))| (i, l))
    }

    /// The shown clouds into their own color and depth textures, then onto
    /// `target` with eye-dome lighting.
    fn render_points(&self, target: &RenderTarget, cam: &Camera, style: &dyn Fn(usize) -> Style) {
        let ctx = &self.ctx;
        let vp = cam.viewport();
        let mut cache = self.edl_targets.borrow_mut();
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
        let prog = &self.program;
        let Ok(_) = RenderTarget::new(color.as_color_target(None), depth.as_depth_target())
            .clear(ClearState::color_and_depth(0.0, 0.0, 0.0, 0.0, 1.0))
            .write::<Infallible>(|| {
                prog.use_uniform("mvp", own.projection() * own.view());
                let [ramp_a, ramp_b] = self.ramp;
                prog.use_uniform("rampA", ramp_a);
                prog.use_uniform("rampB", ramp_b);
                prog.use_uniform_array("scale", &self.scale);
                for (i, l) in self.shown() {
                    if let Layer::Points(points) = l {
                        points.draw(prog, ctx, own.viewport(), style(i));
                    }
                }
                Ok(())
            });
        let e = &self.edl;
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
        e.use_vertex_attribute("corner", &self.edl_tri);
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

// =========================================== Layer =========================================== {{{

enum Layer {
    Points(Points),
    /// behind a cell so a style can be set as it's drawn
    Mesh(RefCell<Mesh>),
}

/// A mesh on the GPU and its parts' own albedo, which a tint replaces only
/// while it's on.
type Piece = (Model<PhysicalMaterial>, Vec<Srgba>);

/// A file's meshes: one, or a STEP file's solids.
struct Mesh {
    /// each piece as read: what the flat copy is made from
    cpu: Vec<CpuModel>,
    smooth: Vec<Piece>,
    /// the pieces with a normal per face, made the first time S asks for
    /// them, then kept
    flat: Option<Vec<Piece>>,
}

impl Mesh {
    /// Draws the pieces with `style`: tint, flat copy, back faces, wireframe.
    fn draw(&mut self, ctx: &Context, target: &RenderTarget, cam: &Camera, lights: &[&dyn three_d::Light], style: Style) {
        if style.flat && self.flat.is_none() {
            match self.cpu.iter().map(|m| upload(ctx, &flat_normals(m))).collect() {
                Ok(flat) => self.flat = Some(flat),
                Err(e) => warn!("no flat shading: {e}"),
            }
        }
        let pieces = match &mut self.flat {
            Some(flat) if style.flat => flat,
            _ => &mut self.smooth,
        };
        let [r, g, b] = style.tint;
        let tint = (style.shade == Shade::Tint).then(|| Srgba::from([r, g, b, 1.0]));
        let cull = if style.cull { Cull::Back } else { Cull::None };
        // three-d's see-through blend keeps the target's alpha and writes no
        // depth: over a transparent clear the part would leave no trace
        let (write_mask, blend) = if style.solid {
            (WriteMask::COLOR_AND_DEPTH, Blend::Disabled)
        } else {
            (WriteMask::COLOR, Blend::TRANSPARENCY)
        };
        for (model, albedo) in pieces.iter_mut() {
            for (part, own) in model.iter_mut().zip(albedo.iter()) {
                part.material.albedo = tint.unwrap_or(*own);
                let see_through = part.material.is_transparent;
                let states = &mut part.material.render_states;
                states.cull = cull;
                if see_through {
                    (states.write_mask, states.blend) = (write_mask, blend);
                }
            }
        }
        let mode = |m| {
            // SAFETY: a state flag on the current context, desktop GL's
            unsafe { ctx.polygon_mode(context::FRONT_AND_BACK, m) };
        };
        if style.wire {
            mode(context::LINE);
        }
        target.render(cam, pieces.iter().flat_map(|(model, _)| model.into_iter()), lights);
        if style.wire {
            mode(context::FILL);
        }
    }
}

/// `m` on the GPU, with its parts' own albedo.
fn upload(ctx: &Context, m: &CpuModel) -> RenderResult<Piece> {
    let model = Model::<PhysicalMaterial>::new(ctx, m).map_err(RenderError::Mesh)?;
    let albedo = model.iter().map(|part| part.material.albedo).collect();
    Ok((model, albedo))
}

/// `model` with a normal per face: each triangle its own three vertices (their
/// colors and texture coordinates kept), all with the triangle's normal.
fn flat_normals(model: &CpuModel) -> CpuModel {
    let mut model = model.clone();
    for prim in &mut model.geometries {
        let Shape::Triangles(mesh) = &mut prim.geometry else { continue };
        let mut order = vec![];
        mesh.for_each_triangle(|i0, i1, i2| order.extend([i0, i1, i2]));
        let pos = pick(&mesh.positions.to_f32(), &order);
        let normals = pos
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|[p0, p1, p2]| {
                // a degenerate triangle has no normal: any, but not NaN
                let n = (p1 - p0).cross(p2 - p0);
                [if n.magnitude2() > 0.0 { n.normalize() } else { Vec3::unit_z() }; 3]
            })
            .collect();
        mesh.positions = three_d_asset::Positions::F32(pos);
        mesh.normals = Some(normals);
        mesh.colors = mesh.colors.as_deref().map(|v| pick(v, &order));
        mesh.uvs = mesh.uvs.as_deref().map(|v| pick(v, &order));
        // a normal map would need tangents along the new normals: none
        mesh.tangents = None;
        mesh.indices = Indices::None;
    }
    model
}

/// The values of `v` at `order`, in that order.
fn pick<T: Copy>(v: &[T], order: &[usize]) -> Vec<T> {
    order.iter().filter_map(|&i| v.get(i).copied()).collect()
}

/// A cloud on the GPU: everything any color mode needs, uploaded once.
struct Points {
    pos: VertexBuffer<Vec3>,
    color: Option<VertexBuffer<Vec3>>,
    normal: Option<VertexBuffer<Vec3>>,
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
    /// Draws the points with `style`, binding only what its shade reads.
    /// What the layer lacks draws as the height ramp, today's rule without colors.
    fn draw(&self, prog: &Program, ctx: &Context, vp: Viewport, style: Style) {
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

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use three_d::CpuMaterial;
    use three_d_asset::{Positions, Primitive, TriMesh};

    // a wide window gets lines out to its sides, within the cap
    #[test]
    fn grid_reaches_the_sides() {
        assert_eq!(grid_reach(1.0), 20);
        assert_eq!(grid_reach(0.5), 20, "a tall window: the height's reach");
        assert_eq!(grid_reach(16.0 / 9.0), 36);
        // half the width, 19 squares a height at most: 9.5 per unit of aspect
        for aspect in [1.0_f32, 1.78, 2.4, 3.5] {
            assert!(f32::from(grid_reach(aspect)) >= 9.5 * aspect, "{aspect}");
        }
        assert_eq!((grid_reach(10.0), grid_reach(f32::NAN)), (GRID_REACH_MAX, 20));
    }

    // zooming in, the squares divide; zooming out, they merge
    #[test]
    fn grid_step_follows_the_view() {
        let steps = [1500.0, 900.0, 350.0, 150.0].map(grid_step);
        assert_eq!(steps, [100.0, 50.0, 20.0, 10.0]);
    }

    // the height at the target: 2 d tan(fov / 2) in perspective, d times
    // three-d's height in orthographic
    #[test]
    fn view_height_at_the_target() {
        let vp = Viewport::new_at_origo(100, 100);
        let mut cam = Camera::new_perspective(
            vp,
            vec3(0.0, 0.0, 10.0),
            vec3(0.0, 0.0, 0.0),
            Vec3::unit_y(),
            degrees(90.0),
            0.1,
            100.0,
        );
        assert!((view_height(&cam) - 20.0).abs() < 1e-4, "{}", view_height(&cam));
        cam.set_orthographic_projection(0.5, 0.1, 100.0);
        assert!((view_height(&cam) - 5.0).abs() < 1e-4, "{}", view_height(&cam));
    }

    #[test]
    fn grid_step_round() {
        assert_eq!(grid_step(1.0), 0.1);
        assert_eq!(grid_step(37.0), 2.0);
        assert_eq!(grid_step(0.003), 0.0002);
        // 5 to 20 lines across any extent
        for e in [0.07_f32, 1.0, 3.3, 9.99, 10.0, 12.5, 480.0, 1.0e6] {
            let lines = e / grid_step(e);
            assert!((5.0..=20.0).contains(&lines), "{e}: {lines} lines");
        }
    }

    /// One primitive of `mesh`, in a red material.
    fn red(mesh: TriMesh) -> CpuModel {
        CpuModel {
            name: String::new(),
            geometries: vec![Primitive {
                name: String::new(),
                transformation: three_d::Mat4::from_scale(1.0),
                animations: vec![],
                geometry: Shape::Triangles(mesh),
                material_index: Some(0),
            }],
            materials: vec![CpuMaterial {
                albedo: Srgba::RED,
                ..Default::default()
            }],
        }
    }

    // the flat copy: every triangle its own three vertices, all with its normal
    #[test]
    fn flat_copy_has_face_normals() {
        let mut quad = TriMesh {
            positions: Positions::F32(vec![
                vec3(0.0, 0.0, 0.0),
                vec3(1.0, 0.0, 0.0),
                vec3(1.0, 1.0, 0.0),
                vec3(0.0, 1.0, 1.0),
            ]),
            indices: Indices::U32(vec![0, 1, 2, 0, 2, 3]),
            ..Default::default()
        };
        quad.compute_normals();
        let flat = flat_normals(&red(quad));
        let t = (flat.geometries.first())
            .and_then(|g| match &g.geometry {
                Shape::Triangles(t) => Some(t),
                Shape::Points(_) => None,
            })
            .unwrap();
        assert_eq!((t.positions.len(), t.indices.len()), (6, None));
        let n = t.normals.as_ref().unwrap();
        assert!(n[..3].iter().all(|v| (v - Vec3::unit_z()).magnitude() < 1e-5), "{n:?}");
        assert!(
            n[3..]
                .iter()
                .all(|v| (v - n[3]).magnitude() < 1e-5 && (v.magnitude() - 1.0).abs() < 1e-5)
        );
        assert!((n[3] - Vec3::unit_z()).magnitude() > 0.1, "the second face isn't flat on z");
    }

    #[cfg(feature = "thumbnail")]
    mod gl {
        use super::*;
        use crate::{
            Item, Purpose, load,
            render::{headless, offscreen},
            test_support::llvmpipe,
        };
        use std::path::Path;

        /// Pixels of `img` that aren't the white background.
        fn drawn(img: &[u8]) -> usize {
            img.as_chunks::<4>().0.iter().filter(|p| p[..3] != [255, 255, 255]).count()
        }

        // the box glb, wire draws its edges only: fewer pixels than its faces
        #[test]
        fn wireframe_on_llvmpipe() {
            llvmpipe();
            let (ctx, _keep) = headless().unwrap();
            let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/data/open3d_box.glb");
            let mut inputs = vec![];
            load(&path, [0.5; 3], Purpose::Thumbnail, &|| false, &mut |item| {
                if let Item::Mesh(m) = item {
                    inputs.push(Input::Mesh(m));
                }
            })
            .unwrap();
            let scene = Scene::new(&ctx, inputs, false, Vec3::unit_y(), [[0.0; 3]; 2], [[0.0; 3]; 5]).unwrap();
            let filled = drawn(&offscreen(&ctx, &scene, 64, Some([1.0; 3]), &[Style::default()]));
            let wire = Style {
                wire: true,
                ..Style::default()
            };
            let lines = drawn(&offscreen(&ctx, &scene, 64, Some([1.0; 3]), &[wire]));
            assert!(lines > 50 && lines * 2 < filled, "wire {lines}, filled {filled}");
            // and back to filled for the next frame
            assert_eq!(drawn(&offscreen(&ctx, &scene, 64, Some([1.0; 3]), &[Style::default()])), filled);
        }

        // one triangle facing down, seen from above: drawn, unless culled
        #[test]
        fn cull_hides_back_faces_on_llvmpipe() {
            llvmpipe();
            let (ctx, _keep) = headless().unwrap();
            // clockwise from +z: its front faces -z
            let mut tri = TriMesh {
                positions: Positions::F32(vec![vec3(0.0, 0.0, 0.0), vec3(0.0, 1.0, 0.0), vec3(1.0, 0.0, 0.0)]),
                ..Default::default()
            };
            tri.compute_normals();
            let scene = Scene::new(
                &ctx,
                vec![Input::Mesh(red(tri))],
                false,
                Vec3::unit_z(),
                [[0.0; 3]; 2],
                [[0.0; 3]; 5],
            )
            .unwrap();
            let both = drawn(&offscreen(&ctx, &scene, 64, Some([1.0; 3]), &[Style::default()]));
            let cull = Style {
                cull: true,
                ..Style::default()
            };
            let front = drawn(&offscreen(&ctx, &scene, 64, Some([1.0; 3]), &[cull]));
            assert!(both > 200 && front == 0, "both sides {both}, front only {front}");
        }

        // the grid: off at the start, on with set_grid, at the bottom of the bbox
        #[test]
        fn grid_on_llvmpipe() {
            llvmpipe();
            let (ctx, _keep) = headless().unwrap();
            let mut tri = TriMesh {
                positions: Positions::F32(vec![vec3(0.0, 0.0, 1.0), vec3(1.0, 0.0, 1.0), vec3(0.0, 1.0, 1.0)]),
                ..Default::default()
            };
            tri.compute_normals();
            let mut scene = Scene::new(
                &ctx,
                vec![Input::Mesh(red(tri))],
                false,
                Vec3::unit_z(),
                [[0.0; 3]; 2],
                [[0.0; 3]; 5],
            )
            .unwrap();
            let without = drawn(&offscreen(&ctx, &scene, 64, Some([1.0; 3]), &[Style::default()]));
            let cam = scene.camera(Viewport::new_at_origo(64, 64));
            assert_eq!(scene.grid_size(&cam), None);
            scene.set_grid(true);
            assert_eq!(scene.grid_size(&cam), Some(grid_step(view_height(&cam))));
            let with = drawn(&offscreen(&ctx, &scene, 64, Some([1.0; 3]), &[Style::default()]));
            assert!(with > without, "grid adds nothing: {with} vs {without}");
            scene.set_grid(false);
            assert_eq!(drawn(&offscreen(&ctx, &scene, 64, Some([1.0; 3]), &[Style::default()])), without);
        }
    }
}

// }}}
