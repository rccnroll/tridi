//! The scene: one layer per opened file (points with eye-dome lighting, or
//! a mesh), the axis triad and the ground grid.

// ========================================== Imports ========================================== {{{

use std::cell::RefCell;
use three_d::{
    AmbientLight, AxisAlignedBoundingBox, Camera as GlCamera, Context, DirectionalLight, HasContext, Program, RenderTarget, Srgba, Vec3,
    context,
};

use super::{
    Input, RenderError, RenderResult, Style,
    bounds::bounds,
    guides::Guides,
    mesh::Mesh,
    points::{self, Edl, Points},
};
use crate::{file_id::FileId, math::Camera};

// }}}

// =========================================== Scene =========================================== {{{

/// What goes on screen: one layer per opened file, by its id, in the order
/// they came, plus the axis triad and the ground grid.
pub struct Scene {
    ctx: Context,
    program: Program,
    edl: Edl,
    layers: Vec<Layer>,
    /// the theme's ramp, low end to high
    ramp: [Vec3; 2],
    /// the theme's scale, low end to high
    scale: [Vec3; 5],
    /// the triad and the grid, over the files' box
    guides: Guides,
}

impl Scene {
    /// The i-th input as the layer of `FileId(i)`. With `axes`, the triad
    /// sits at the min corner of the bounds (size 20% of the largest
    /// extent, like 1.0), its inputs' until `set_bounds` says otherwise.
    /// `ramp` and `scale` are the theme's.
    pub fn new(
        ctx: &Context,
        inputs: Vec<Input<'_>>,
        axes: bool,
        up: Vec3,
        ramp: [[f32; 3]; 2],
        scale: [[f32; 3]; 5],
    ) -> RenderResult<Scene> {
        // SAFETY: a state flag on the context the caller made current
        unsafe { ctx.enable(context::PROGRAM_POINT_SIZE) };
        let mut scene = Scene {
            ctx: ctx.clone(),
            program: Program::from_source(ctx, points::VS, points::FS).map_err(|e| RenderError::Gl {
                step: "build the point shader",
                source: e.into(),
            })?,
            edl: Edl::new(ctx)?,
            layers: vec![],
            ramp: ramp.map(Vec3::from),
            scale: scale.map(Vec3::from),
            guides: Guides::new(ctx, axes, up),
        };
        let mut bb = AxisAlignedBoundingBox::EMPTY;
        for (id, i) in (0..).map(FileId).zip(inputs) {
            bb.expand_with_aabb(bounds(&i));
            scene.add(id, i)?;
        }
        // no inputs, no box: the triad waits for the first `set_bounds`
        if !bb.is_empty() {
            scene.set_bounds(bb);
        }
        Ok(scene)
    }

    /// The file `id`'s piece: a new layer at the end of the draw order; or,
    /// to a mesh layer `id` has, a mesh as another piece of it (a STEP
    /// file's solids, as they come); any other input to a layer `id` has
    /// takes its place.
    pub fn add(&mut self, id: FileId, input: Input<'_>) -> RenderResult<()> {
        let ctx = &self.ctx;
        match (self.layers.iter_mut().find(|l| l.id == id), input) {
            (
                Some(Layer {
                    kind: Kind::Mesh(mesh), ..
                }),
                Input::Mesh(m),
            ) => mesh.get_mut().push(ctx, m),
            (_, input) => self.put(id, input),
        }
    }

    /// `input` as the file `id`'s layer: in the place of the one it has,
    /// else a new one at the end.
    fn put(&mut self, id: FileId, input: Input<'_>) -> RenderResult<()> {
        let kind = match input {
            Input::Points(input) => Kind::Points(Points::new(&self.ctx, input)?),
            Input::Mesh(m) => Kind::Mesh(RefCell::new(Mesh::new(&self.ctx, m)?)),
        };
        match self.layers.iter_mut().find(|l| l.id == id) {
            Some(layer) => layer.kind = kind,
            None => self.layers.push(Layer { id, kind }),
        }
        Ok(())
    }

    /// The files' box: the triad goes to its min corner, the grid to its
    /// lowest point along the up axis.
    pub fn set_bounds(&mut self, bb: AxisAlignedBoundingBox) {
        self.guides.set_bounds(bb);
    }

    /// The files' box, as `set_bounds` last said.
    #[cfg_attr(not(feature = "thumbnail"), expect(dead_code, reason = "a thumbnail frames its scene by it"))]
    pub fn bounds(&self) -> AxisAlignedBoundingBox {
        self.guides.bounds()
    }

    /// The scene's up axis.
    #[cfg_attr(not(feature = "thumbnail"), expect(dead_code, reason = "a thumbnail frames its scene by it"))]
    pub fn up(&self) -> Vec3 {
        self.guides.up()
    }

    /// Another theme's ramp and scale, from the next frame on.
    pub fn set_ramp(&mut self, ramp: [[f32; 3]; 2], scale: [[f32; 3]; 5]) {
        self.ramp = ramp.map(Vec3::from);
        self.scale = scale.map(Vec3::from);
    }

    /// X: the triad on or off.
    pub fn set_axes(&mut self, on: bool) {
        self.guides.set_axes(on);
    }

    /// G: the ground grid on or off.
    pub fn set_grid(&mut self, on: bool) {
        self.guides.set_grid(on);
    }

    /// The grid's step through `cam`, the side of its squares in the files'
    /// units, while it's shown: it follows the zoom, 8 to 19 squares across
    /// the view's height at the target.
    pub fn grid_size(&self, cam: &Camera) -> Option<f32> {
        self.guides.grid_size(cam)
    }

    /// Draws the layers in their order, each with its file's style in
    /// `styles`, none whose file isn't there; then the triad and the grid.
    pub fn render(&self, target: &RenderTarget, cam: &Camera, styles: &[(FileId, Style)]) {
        // headlight from above-left of the camera: faces turned different ways
        // get different shades (white parts would read flat with the light
        // straight from the eye), and nothing facing us is ever in the dark
        let ctx = &self.ctx;
        let gl_cam = gl_camera(cam);
        let ambient = AmbientLight::new(ctx, 0.35, Srgba::WHITE);
        let (view, up) = (cam.view_direction(), cam.up());
        let key = DirectionalLight::new(ctx, 1.6, Srgba::WHITE, view - up * 0.5 + view.cross(up) * 0.35);
        for (l, style) in shown(&self.layers, styles) {
            if let Kind::Mesh(mesh) = &l.kind {
                mesh.borrow_mut().draw(ctx, target, &gl_cam, &[&ambient, &key], style);
            }
        }
        if shown(&self.layers, styles).any(|(l, _)| matches!(l.kind, Kind::Points(_))) {
            let clouds = shown(&self.layers, styles).filter_map(|(l, style)| match &l.kind {
                Kind::Points(points) => Some((points, style)),
                Kind::Mesh(_) => None,
            });
            self.edl.render(&self.program, self.ramp, &self.scale, target, cam, clouds);
        }
        self.guides.draw(target, &self.program, cam, self.ramp[0]);
    }
}

// }}}

// ========================================== Camera =========================================== {{{

/// `cam` as three-d's own draws (the meshes') take it: its `Camera` is
/// three-d-asset's, the one tridi holds, plus a tone and a color mapping,
/// left at three-d's defaults.
fn gl_camera(cam: &Camera) -> GlCamera {
    // no constructor takes three-d-asset's: any camera, then `cam` over it
    let mut gl = GlCamera::new_2d(cam.viewport());
    *gl = cam.clone();
    gl
}

// }}}

// =========================================== Layer =========================================== {{{

/// The layers drawn, in their order, each with its style: those whose file
/// `styles` has one for.
fn shown<'a>(layers: &'a [Layer], styles: &'a [(FileId, Style)]) -> impl Iterator<Item = (&'a Layer, Style)> {
    layers
        .iter()
        .filter_map(|l| styles.iter().find(|(id, _)| *id == l.id).map(|(_, s)| (l, *s)))
}

/// A file's layer: what it draws.
struct Layer {
    id: FileId,
    kind: Kind,
}

enum Kind {
    Points(Points),
    /// behind a cell so a style can be set as it's drawn
    Mesh(RefCell<Mesh>),
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    #[cfg(feature = "thumbnail")]
    mod gl {
        use super::super::*;
        use crate::render::{guides::grid_step, mesh::tests::red, view_height};
        use crate::{
            model::{Item, Purpose, load},
            render::{PointsIn, headless, offscreen},
            test_support::{framed, iso, llvmpipe},
        };
        use std::path::Path;
        use three_d::{Viewport, vec3};
        use three_d_asset::{Positions, TriMesh};

        /// Pixels of `img` that aren't the white background.
        fn drawn(img: &[u8]) -> usize {
            img.as_chunks::<4>().0.iter().filter(|p| p[..3] != [255, 255, 255]).count()
        }

        /// A 0.5 × 0.5 square of points in `rgb` on the z = 0 plane, its
        /// low x at `x`.
        fn square(x: f32, rgb: [f32; 3]) -> Input<'static> {
            let points: Vec<[f32; 3]> = (0..40_u16)
                .flat_map(|r| (0..40_u16).map(move |c| [x + f32::from(c) / 80.0, f32::from(r) / 80.0 - 0.25, 0.0]))
                .collect();
            let colors = Some(vec![rgb.map(tridi_formats::color_byte); points.len()]);
            Input::Points(PointsIn {
                points: points.into(),
                colors,
                normals: None,
                fields: vec![],
            })
        }

        const RED: [f32; 3] = [1.0, 0.0, 0.0];
        const BLUE: [f32; 3] = [0.0, 0.0, 1.0];

        /// A red square as `FileId(0)` and a blue one beside it as `FileId(1)`.
        fn two_squares(ctx: &Context) -> Scene {
            let inputs = vec![square(-1.0, RED), square(0.5, BLUE)];
            Scene::new(ctx, inputs, false, Vec3::unit_z(), [[0.0; 3]; 2], [[0.0; 3]; 5]).unwrap()
        }

        /// The scene as a thumbnail on white, its first two files in their own colors.
        fn image(ctx: &Context, scene: &Scene) -> Vec<u8> {
            offscreen(
                ctx,
                scene,
                64,
                Some([1.0; 3]),
                &[Style::default(), Style::default()],
                &framed(scene),
            )
        }

        /// The pixels of `img` whose color is mostly `rgb`'s channel.
        fn of(img: &[u8], rgb: [f32; 3]) -> Vec<usize> {
            let c = rgb.iter().position(|&v| v > 0.5).unwrap();
            (img.as_chunks::<4>().0.iter().enumerate())
                .filter(|(_, p)| (0..3).all(|o| o == c || i32::from(p[c]) > i32::from(p[o]) + 80))
                .map(|(i, _)| i)
                .collect()
        }

        /// The box glb's meshes, as the thumbnailer reads them.
        fn the_box() -> Vec<Input<'static>> {
            let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/data/open3d_box.glb");
            let mut inputs = vec![];
            load(&path, [0.5; 3], Purpose::Thumbnail { size: 256 }, &|| false, &mut |item| {
                if let Item::Mesh(m) = item {
                    inputs.push(Input::Mesh(m));
                }
            })
            .unwrap();
            inputs
        }

        // a window may open before any file: nothing but the background,
        // the triad included, until a file comes in and is drawn as any other
        #[test]
        fn an_empty_scene_draws_the_background() {
            llvmpipe();
            let (ctx, _keep) = headless().unwrap();
            let mut scene = Scene::new(&ctx, vec![], true, Vec3::unit_z(), [[0.0; 3]; 2], [[0.0; 3]; 5]).unwrap();
            assert!(scene.bounds().is_empty());
            assert_eq!(drawn(&image(&ctx, &scene)), 0, "only the clear color");
            let input = square(-0.25, RED);
            let bb = bounds(&input);
            scene.add(FileId(0), input).unwrap();
            scene.set_bounds(bb);
            assert_ne!(of(&image(&ctx, &scene), RED), Vec::<usize>::new());
        }

        // only the files the styles name are drawn
        #[test]
        fn ids_not_listed_are_not_drawn() {
            llvmpipe();
            let (ctx, _keep) = headless().unwrap();
            let scene = two_squares(&ctx);
            let img = offscreen(&ctx, &scene, 64, Some([1.0; 3]), &[Style::default()], &framed(&scene));
            assert_ne!(of(&img, RED), Vec::<usize>::new());
            assert_eq!(of(&img, BLUE), Vec::<usize>::new());
        }

        // the box glb, wire draws its edges only: fewer pixels than its faces
        #[test]
        fn wireframe_on_llvmpipe() {
            llvmpipe();
            let (ctx, _keep) = headless().unwrap();
            let scene = Scene::new(&ctx, the_box(), false, Vec3::unit_y(), [[0.0; 3]; 2], [[0.0; 3]; 5]).unwrap();
            let filled = drawn(&offscreen(&ctx, &scene, 64, Some([1.0; 3]), &[Style::default()], &framed(&scene)));
            let wire = Style {
                wire: true,
                ..Style::default()
            };
            let lines = drawn(&offscreen(&ctx, &scene, 64, Some([1.0; 3]), &[wire], &framed(&scene)));
            assert!(lines > 50 && lines * 2 < filled, "wire {lines}, filled {filled}");
            // and back to filled for the next frame
            assert_eq!(
                drawn(&offscreen(&ctx, &scene, 64, Some([1.0; 3]), &[Style::default()], &framed(&scene))),
                filled
            );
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
            let both = drawn(&offscreen(&ctx, &scene, 64, Some([1.0; 3]), &[Style::default()], &framed(&scene)));
            let cull = Style {
                cull: true,
                ..Style::default()
            };
            let front = drawn(&offscreen(&ctx, &scene, 64, Some([1.0; 3]), &[cull], &framed(&scene)));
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
            let without = drawn(&offscreen(&ctx, &scene, 64, Some([1.0; 3]), &[Style::default()], &framed(&scene)));
            let cam = iso(&scene.bounds(), scene.up(), Viewport::new_at_origo(64, 64));
            assert_eq!(scene.grid_size(&cam), None);
            scene.set_grid(true);
            assert_eq!(scene.grid_size(&cam), Some(grid_step(view_height(&cam))));
            let with = drawn(&offscreen(&ctx, &scene, 64, Some([1.0; 3]), &[Style::default()], &framed(&scene)));
            assert!(with > without, "grid adds nothing: {with} vs {without}");
            scene.set_grid(false);
            assert_eq!(
                drawn(&offscreen(&ctx, &scene, 64, Some([1.0; 3]), &[Style::default()], &framed(&scene))),
                without
            );
        }
    }
}

// }}}
