//! The scene: one layer per opened file (points with eye-dome lighting, or
//! a mesh), the axis triad and the ground grid.

// ========================================== Imports ========================================== {{{

use std::cell::RefCell;
use three_d::{
    AmbientLight, AxisAlignedBoundingBox, Camera, Context, DirectionalLight, HasContext, Mat4, Program, RenderTarget, SquareMatrix, Srgba,
    Vec3, context,
};

use super::{
    Input, RenderError, RenderResult, Style,
    framing::bounds,
    guides::Guides,
    mesh::Mesh,
    points::{self, Edl, Points},
};
use crate::FileId;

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
    pub fn new(ctx: &Context, inputs: Vec<Input>, axes: bool, up: Vec3, ramp: [[f32; 3]; 2], scale: [[f32; 3]; 5]) -> RenderResult<Scene> {
        // SAFETY: a state flag on the context the caller made current
        unsafe { ctx.enable(context::PROGRAM_POINT_SIZE) };
        let mut scene = Scene {
            ctx: ctx.clone(),
            program: Program::from_source(ctx, points::VS, points::FS).map_err(|source| RenderError::Gl {
                step: "build the point shader",
                source,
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
    /// takes its place, as `replace`.
    pub fn add(&mut self, id: FileId, input: Input) -> RenderResult<()> {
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

    /// The file `id`'s layer made anew from `input`, in its place in the
    /// draw order and where it's placed; a new one at the end if it has none.
    #[cfg_attr(not(all(test, feature = "thumbnail")), expect(dead_code, reason = "live updates call it"))]
    pub fn replace(&mut self, id: FileId, input: Input) -> RenderResult<()> {
        self.put(id, input)
    }

    /// The file `id`'s layer taken out; false if it had none.
    #[cfg_attr(not(all(test, feature = "thumbnail")), expect(dead_code, reason = "live updates call it"))]
    pub fn remove(&mut self, id: FileId) -> bool {
        let before = self.layers.len();
        self.layers.retain(|l| l.id != id);
        self.layers.len() < before
    }

    /// The file `id`'s layer placed by `m`, from the next frame on; false
    /// if it has none.
    #[cfg_attr(not(all(test, feature = "thumbnail")), expect(dead_code, reason = "live updates call it"))]
    pub fn set_transform(&mut self, id: FileId, m: Mat4) -> bool {
        let Some(layer) = self.layer_mut(id) else { return false };
        layer.transform = m;
        if let Kind::Mesh(mesh) = &mut layer.kind {
            mesh.get_mut().set_transform(m);
        }
        true
    }

    /// Whether the file `id` has a layer.
    #[cfg_attr(not(all(test, feature = "thumbnail")), expect(dead_code, reason = "live updates call it"))]
    pub fn contains(&self, id: FileId) -> bool {
        self.layers.iter().any(|l| l.id == id)
    }

    /// `input` as the file `id`'s layer: in the place and at the transform
    /// of the one it has, else a new one at the end.
    fn put(&mut self, id: FileId, input: Input) -> RenderResult<()> {
        let transform = self.layer_mut(id).map_or_else(Mat4::identity, |l| l.transform);
        let kind = match input {
            Input::Points(input) => Kind::Points(Points::new(&self.ctx, input)?),
            Input::Mesh(m) => {
                let mut mesh = Mesh::new(&self.ctx, m)?;
                mesh.set_transform(transform);
                Kind::Mesh(RefCell::new(mesh))
            }
        };
        match self.layer_mut(id) {
            Some(layer) => layer.kind = kind,
            None => self.layers.push(Layer { id, transform, kind }),
        }
        Ok(())
    }

    fn layer_mut(&mut self, id: FileId) -> Option<&mut Layer> {
        self.layers.iter_mut().find(|l| l.id == id)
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
        let ambient = AmbientLight::new(ctx, 0.35, Srgba::WHITE);
        let (view, up) = (cam.view_direction(), cam.up());
        let key = DirectionalLight::new(ctx, 1.6, Srgba::WHITE, view - up * 0.5 + view.cross(up) * 0.35);
        for (l, style) in shown(&self.layers, styles) {
            if let Kind::Mesh(mesh) = &l.kind {
                mesh.borrow_mut().draw(ctx, target, cam, &[&ambient, &key], style);
            }
        }
        if shown(&self.layers, styles).any(|(l, _)| matches!(l.kind, Kind::Points(_))) {
            let clouds = shown(&self.layers, styles).filter_map(|(l, style)| match &l.kind {
                Kind::Points(points) => Some((points, style, l.transform)),
                Kind::Mesh(_) => None,
            });
            self.edl.render(&self.program, self.ramp, &self.scale, target, cam, clouds);
        }
        self.guides.draw(target, &self.program, cam, self.ramp[0]);
    }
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

/// A file's layer: what it draws and where it's placed.
struct Layer {
    id: FileId,
    /// the model matrix: the identity until `set_transform`
    transform: Mat4,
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
        use crate::render::{framing::view_height, guides::grid_step, mesh::tests::red};
        use crate::{
            Item, Purpose, load,
            render::{PointsIn, framing::iso, headless, offscreen},
            test_support::llvmpipe,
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
        fn square(x: f32, rgb: [f32; 3]) -> Input {
            let points: Vec<[f32; 3]> = (0..40_u16)
                .flat_map(|r| (0..40_u16).map(move |c| [x + f32::from(c) / 80.0, f32::from(r) / 80.0 - 0.25, 0.0]))
                .collect();
            let colors = Some(vec![rgb; points.len()]);
            Input::Points(PointsIn {
                points,
                colors,
                normals: None,
                fields: vec![],
            })
        }

        const RED: [f32; 3] = [1.0, 0.0, 0.0];
        const GREEN: [f32; 3] = [0.0, 1.0, 0.0];
        const BLUE: [f32; 3] = [0.0, 0.0, 1.0];

        /// A red square as `FileId(0)` and a blue one beside it as `FileId(1)`.
        fn two_squares(ctx: &Context) -> Scene {
            let inputs = vec![square(-1.0, RED), square(0.5, BLUE)];
            Scene::new(ctx, inputs, false, Vec3::unit_z(), [[0.0; 3]; 2], [[0.0; 3]; 5]).unwrap()
        }

        /// The scene as a thumbnail on white, its first two files in their own colors.
        fn image(ctx: &Context, scene: &Scene) -> Vec<u8> {
            offscreen(ctx, scene, 64, Some([1.0; 3]), &[Style::default(), Style::default()])
        }

        /// The pixels of `img` whose color is mostly `rgb`'s channel.
        fn of(img: &[u8], rgb: [f32; 3]) -> Vec<usize> {
            let c = rgb.iter().position(|&v| v > 0.5).unwrap();
            (img.as_chunks::<4>().0.iter().enumerate())
                .filter(|(_, p)| (0..3).all(|o| o == c || i32::from(p[c]) > i32::from(p[o]) + 80))
                .map(|(i, _)| i)
                .collect()
        }

        /// The mean row and column of the pixels drawn on white, in a 64 px image.
        fn centroid(img: &[u8]) -> (f32, f32) {
            let at = |i: usize| f32::from(u16::try_from(i).unwrap());
            let px: Vec<(f32, f32)> = (img.as_chunks::<4>().0.chunks(64).enumerate())
                .flat_map(|(row, px)| px.iter().enumerate().map(move |(col, p)| (row, col, p)))
                .filter(|(_, _, p)| p[..3] != [255, 255, 255])
                .map(|(row, col, _)| (at(row), at(col)))
                .collect();
            assert_ne!(px, [], "nothing drawn");
            let n = at(px.len());
            (px.iter().map(|p| p.0).sum::<f32>() / n, px.iter().map(|p| p.1).sum::<f32>() / n)
        }

        /// The box glb's meshes, as the thumbnailer reads them.
        fn the_box() -> Vec<Input> {
            let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/data/open3d_box.glb");
            let mut inputs = vec![];
            load(&path, [0.5; 3], Purpose::Thumbnail, &|| false, &mut |item| {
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

        // one file taken out: the other drawn as it was
        #[test]
        fn remove_drops_only_that_layer() {
            llvmpipe();
            let (ctx, _keep) = headless().unwrap();
            let mut scene = two_squares(&ctx);
            let before = image(&ctx, &scene);
            assert_ne!(of(&before, RED), Vec::<usize>::new());
            assert_ne!(of(&before, BLUE), Vec::<usize>::new());
            assert!(scene.remove(FileId(1)));
            assert!(!scene.contains(FileId(1)) && scene.contains(FileId(0)));
            assert!(!scene.remove(FileId(1)), "nothing left to take out");
            let after = image(&ctx, &scene);
            assert_eq!(of(&after, BLUE), Vec::<usize>::new());
            assert_eq!(of(&after, RED), of(&before, RED));
        }

        // a file's layer made anew: where it was in the draw order and in
        // the scene; a cloud added to a file that has one replaces it too
        #[test]
        fn replace_keeps_its_place() {
            llvmpipe();
            let (ctx, _keep) = headless().unwrap();
            let mut scene = two_squares(&ctx);
            let red = of(&image(&ctx, &scene), RED);
            let moved = Mat4::from_translation(vec3(0.0, 0.0, 1.0));
            assert!(scene.set_transform(FileId(0), moved));
            scene.replace(FileId(0), square(-1.0, GREEN)).unwrap();
            let ids: Vec<FileId> = scene.layers.iter().map(|l| l.id).collect();
            assert_eq!(ids, [FileId(0), FileId(1)]);
            assert_eq!(scene.layers[0].transform, moved);
            scene.set_transform(FileId(0), Mat4::identity());
            let img = image(&ctx, &scene);
            assert_eq!(of(&img, RED), Vec::<usize>::new());
            assert_eq!(of(&img, GREEN), red);
            scene.add(FileId(1), square(0.5, GREEN)).unwrap();
            assert_eq!(scene.layers.len(), 2);
            assert_eq!(of(&image(&ctx, &scene), BLUE), Vec::<usize>::new());
        }

        // a layer moved up the up axis: its pixels go up the image, a
        // cloud's and a mesh's; another piece of the mesh comes in moved too
        #[test]
        fn transform_moves_points_and_meshes() {
            llvmpipe();
            let (ctx, _keep) = headless().unwrap();
            let mut cloud = Scene::new(&ctx, vec![square(-0.25, RED)], false, Vec3::unit_z(), [[0.0; 3]; 2], [[0.0; 3]; 5]).unwrap();
            let mut mesh = Scene::new(&ctx, the_box(), false, Vec3::unit_y(), [[0.0; 3]; 2], [[0.0; 3]; 5]).unwrap();
            for (scene, up) in [(&mut cloud, Vec3::unit_z()), (&mut mesh, Vec3::unit_y())] {
                let (row, col) = centroid(&image(&ctx, scene));
                assert!(scene.set_transform(FileId(0), Mat4::from_translation(up * 0.3)));
                let (moved_row, moved_col) = centroid(&image(&ctx, scene));
                assert!(
                    moved_row < row - 3.0 && (moved_col - col).abs() < 2.0,
                    "{row}, {col} to {moved_row}, {moved_col}"
                );
            }
            assert!(!cloud.set_transform(FileId(7), Mat4::identity()), "no such layer");
            // the box again as another piece of the moved one: drawn over it
            let before = image(&ctx, &mesh);
            for piece in the_box() {
                mesh.add(FileId(0), piece).unwrap();
            }
            assert_eq!(mesh.layers.len(), 1);
            assert_eq!(centroid(&image(&ctx, &mesh)), centroid(&before));
        }

        // the identity, set or set back: today's image to the byte
        #[test]
        fn identity_is_todays_image() {
            llvmpipe();
            let (ctx, _keep) = headless().unwrap();
            let clouds = two_squares(&ctx);
            let mesh = Scene::new(&ctx, the_box(), false, Vec3::unit_y(), [[0.0; 3]; 2], [[0.0; 3]; 5]).unwrap();
            for mut scene in [clouds, mesh] {
                let today = image(&ctx, &scene);
                scene.set_transform(FileId(0), Mat4::identity());
                assert!(image(&ctx, &scene) == today, "the identity set");
                scene.set_transform(FileId(0), Mat4::from_translation(vec3(0.1, 0.2, 0.3)));
                assert!(image(&ctx, &scene) != today, "moved");
                scene.set_transform(FileId(0), Mat4::identity());
                assert!(image(&ctx, &scene) == today, "set back");
            }
        }

        // only the files the styles name are drawn
        #[test]
        fn ids_not_listed_are_not_drawn() {
            llvmpipe();
            let (ctx, _keep) = headless().unwrap();
            let scene = two_squares(&ctx);
            let img = offscreen(&ctx, &scene, 64, Some([1.0; 3]), &[Style::default()]);
            assert_ne!(of(&img, RED), Vec::<usize>::new());
            assert_eq!(of(&img, BLUE), Vec::<usize>::new());
        }

        // the box glb, wire draws its edges only: fewer pixels than its faces
        #[test]
        fn wireframe_on_llvmpipe() {
            llvmpipe();
            let (ctx, _keep) = headless().unwrap();
            let scene = Scene::new(&ctx, the_box(), false, Vec3::unit_y(), [[0.0; 3]; 2], [[0.0; 3]; 5]).unwrap();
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
            let cam = iso(&scene.bounds(), scene.up(), Viewport::new_at_origo(64, 64));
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
