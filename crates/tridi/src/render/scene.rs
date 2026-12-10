//! The scene: one layer per opened file (points with eye-dome lighting, or
//! a mesh) and the axis triad.

// ========================================== Imports ========================================== {{{

use std::{cell::RefCell, convert::Infallible};
use three_d::{
    AmbientLight, AxisAlignedBoundingBox, Camera, ClearState, Context, CpuModel, DepthTest, DepthTexture2D, DirectionalLight, Geometry,
    HasContext, InnerSpace, Interpolation, Model, PhysicalMaterial, Program, RenderStates, RenderTarget, Srgba, Texture2D, Vec2, Vec3,
    VertexBuffer, Viewer, Viewport, Wrapping, context, degrees, vec2, vec3,
};

use three_d_asset::ProjectionType;

use crate::{
    color::{field_range, range},
    render::{RenderError, RenderResult, px_f32},
};

// }}}

// ========================================= Constants ========================================= {{{

// The color is the layer's style: `mode` 0 its own colors, 1 the flat
// `tint`, 2 the normal's direction as a normal map, 3 a ramp from `rampA` to
// `rampB` over `lo..lo + span` of the coordinate `axis` (0..2) or, with axis
// 3, of the attribute `scalar`. An attribute the mode doesn't read may be
// unbound: GL gives it a constant.
const VS: &str = "
uniform mat4 mvp;
uniform float psize;
uniform int mode;
uniform int axis;
uniform vec3 tint;
uniform vec3 rampA;
uniform vec3 rampB;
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
        col = mix(rampA, rampB, clamp((s - lo) / span, 0.0, 1.0));
    }
}";

const FS: &str = "
in vec3 col;
layout (location = 0) out vec4 outColor;
void main() { outColor = vec4(col, 1.0); }";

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
    outColor = vec4(texture(colorTex, uv).rgb * exp(-strength * s), 1.0);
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
    /// the theme's ramp along an axis, 0 x, 1 y, 2 z
    Axis(usize),
    /// the theme's ramp over a field: its index in `PointsIn::fields`
    Field(usize),
}

/// How a layer is drawn this frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Style {
    /// point size, physical pixels
    pub size: f32,
    pub shade: Shade,
    pub tint: [f32; 3],
    pub wire: bool,
    pub flat: bool,
    pub cull: bool,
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

/// What goes on screen: one layer per opened file, plus the axis triad.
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
    /// the triad, when asked for: remade as layers come in
    with_axes: bool,
    axes: Option<(VertexBuffer<Vec3>, VertexBuffer<Vec3>)>,
    bb: AxisAlignedBoundingBox,
    /// +Z for scans and CAD, +Y when every file is glTF (its convention)
    up: Vec3,
}

impl Scene {
    /// With `axes`, the triad sits at the min corner of the bbox (size 20% of
    /// the largest extent, like 1.0).
    pub fn new(ctx: &Context, inputs: Vec<Input>, axes: bool, up: Vec3, ramp: [[f32; 3]; 2]) -> RenderResult<Scene> {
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
            with_axes: axes,
            axes: None,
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
                    normal: vec3s(input.normals),
                    fields: fields.collect(),
                    axes,
                    n,
                })
            }
            Input::Mesh(m) => Layer::Mesh(RefCell::new(vec![self.model(&m)?])),
        };
        self.layers.push(layer);
        self.visible.push(true);
        self.place_axes();
        Ok(self.layers.len() - 1)
    }

    /// Adds a mesh to layer `i`: a STEP file's solids, as they come. A
    /// layer of points takes none.
    pub fn add_to(&mut self, i: usize, m: &CpuModel) -> RenderResult<()> {
        let model = self.model(m)?;
        if let Some(Layer::Mesh(models)) = self.layers.get_mut(i) {
            models.get_mut().push(model);
            self.place_axes();
        }
        Ok(())
    }

    /// The mesh on the GPU, the bbox grown to hold it, and its parts' own
    /// albedo, which a tint replaces only while it's on.
    fn model(&mut self, m: &CpuModel) -> RenderResult<(Model<PhysicalMaterial>, Vec<Srgba>)> {
        let model = Model::<PhysicalMaterial>::new(&self.ctx, m).map_err(RenderError::Mesh)?;
        for part in model.iter() {
            self.bb.expand_with_aabb(part.aabb());
        }
        let albedo = model.iter().map(|part| part.material.albedo).collect();
        Ok((model, albedo))
    }

    /// The triad at the bbox's min corner, if asked for.
    fn place_axes(&mut self) {
        let ctx = &self.ctx;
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
        Camera::new_perspective(
            vp,
            center + dir * d,
            center,
            cam_up,
            degrees(fov),
            radius * 0.01,
            d + radius * 20.0,
        )
    }

    /// Draws the shown layers, layer i with `styles[i]` (the default style
    /// past the end), and the triad.
    pub fn render(&self, target: &RenderTarget, cam: &Camera, styles: &[Style]) {
        let style = |i: usize| styles.get(i).copied().unwrap_or_default();
        // a mesh's tint is its albedo for as long as it's asked for
        for (i, l) in self.shown() {
            if let Layer::Mesh(models) = l {
                let s = style(i);
                let [r, g, b] = s.tint;
                let tint = (s.shade == Shade::Tint).then(|| Srgba::from([r, g, b, 1.0]));
                for (model, albedo) in models.borrow_mut().iter_mut() {
                    for (part, own) in model.iter_mut().zip(albedo.iter()) {
                        part.material.albedo = tint.unwrap_or(*own);
                    }
                }
            }
        }
        // headlight from above-left of the camera: faces turned different ways
        // get different shades (white parts would read flat with the light
        // straight from the eye), and nothing facing us is ever in the dark
        let ctx = &self.ctx;
        let ambient = AmbientLight::new(ctx, 0.35, Srgba::WHITE);
        let (view, up) = (cam.view_direction(), cam.up());
        let key = DirectionalLight::new(ctx, 1.6, Srgba::WHITE, view - up * 0.5 + view.cross(up) * 0.35);
        let meshes: Vec<_> = self
            .shown()
            .filter_map(|(_, l)| match l {
                Layer::Mesh(m) => Some(m.borrow()),
                Layer::Points(_) => None,
            })
            .collect();
        let parts = meshes.iter().flat_map(|m| m.iter()).flat_map(|(model, _)| model.into_iter());
        target.render(cam, parts, &[&ambient, &key]);
        if self.shown().any(|(_, l)| matches!(l, Layer::Points(_))) {
            self.render_points(target, cam, &style);
        }
        let prog = &self.program;
        let Ok(_) = target.write::<Infallible>(|| {
            if let Some((pos, col)) = &self.axes {
                prog.use_uniform("mvp", cam.projection() * cam.view());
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
    /// a file's meshes: one, or a STEP file's solids, each with its parts'
    /// own albedo; behind a cell so a tint can be set as it's drawn
    Mesh(RefCell<Vec<(Model<PhysicalMaterial>, Vec<Srgba>)>>),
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
    /// What the layer lacks draws as the Z ramp, today's rule without colors.
    fn draw(&self, prog: &Program, ctx: &Context, vp: Viewport, style: Style) {
        prog.use_uniform("psize", style.size);
        prog.use_vertex_attribute("pos", &self.pos);
        let z_ramp = (3_i32, 2_i32, self.axes[2]);
        let (mode, axis, (lo, span)) = match style.shade {
            Shade::Rgb => self.color.as_ref().map_or(z_ramp, |c| {
                prog.use_vertex_attribute("color", c);
                (0, 0, (0.0, 1.0))
            }),
            Shade::Tint => (1, 0, (0.0, 1.0)),
            Shade::Normals => self.normal.as_ref().map_or(z_ramp, |nb| {
                prog.use_vertex_attribute("normal", nb);
                (2, 0, (0.0, 1.0))
            }),
            Shade::Axis(a) => match (i32::try_from(a), self.axes.get(a)) {
                (Ok(axis), Some(r)) => (3, axis, *r),
                _ => z_ramp,
            },
            Shade::Field(f) => self.fields.get(f).and_then(Option::as_ref).map_or(z_ramp, |f| {
                prog.use_vertex_attribute("scalar", &f.values);
                (3, 3, f.range)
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
