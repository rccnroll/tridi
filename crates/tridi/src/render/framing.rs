//! Framing: where a camera goes to show a box, how big a box and a view
//! are, and a file's box as the GPU scene places it. Pure math, no GL: the
//! viewer and the thumbnails share it.

// ========================================== Imports ========================================== {{{

use three_d::{AxisAlignedBoundingBox, CpuModel, InnerSpace, Mat4, SquareMatrix, Vec3, Viewport, degrees, vec3};
use three_d_asset::{Geometry, ProjectionType};

use super::{FOV, Input, px_f32};
use crate::math::Camera;

// }}}

// ========================================== Bounds =========================================== {{{

/// The box `input` takes in the scene: a cloud's points; a mesh's parts
/// each as three-d's `Model` boxes it, its local box with the corners
/// placed by the part's transformation. Not the tight box of the placed
/// vertices, which is what a file's extent says.
pub(crate) fn bounds(input: &Input<'_>) -> AxisAlignedBoundingBox {
    match input {
        Input::Points(p) => {
            let mut bb = AxisAlignedBoundingBox::EMPTY;
            for &pt in p.points.iter() {
                bb.expand(&[Vec3::from(pt)]);
            }
            bb
        }
        Input::Mesh(m) => mesh_bounds(m),
    }
}

/// A mesh's box, as `bounds` gives it.
pub(crate) fn mesh_bounds(m: &CpuModel) -> AxisAlignedBoundingBox {
    let mut bb = AxisAlignedBoundingBox::EMPTY;
    for g in &m.geometries {
        if let Geometry::Triangles(t) = &g.geometry {
            // three-d's part: the primitive's transformation, times
            // the animation's, the identity until one plays
            bb.expand_with_aabb(t.compute_aabb().transformed(g.transformation * Mat4::identity()));
        }
    }
    bb
}

/// Half the diagonal of `bounds`: the scene's size.
pub(crate) fn radius(bounds: &AxisAlignedBoundingBox) -> f32 {
    ((bounds.max() - bounds.min()).magnitude() * 0.5).max(1e-3)
}

// }}}

// ========================================== Cameras ========================================== {{{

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

/// Three-quarter view of `bounds` from the front-right, above, `up` its up
/// axis, as close as it can be with all eight corners on screen (and a
/// small margin).
#[cfg_attr(
    not(any(test, feature = "thumbnail")),
    expect(dead_code, reason = "a thumbnail frames its scene with it")
)]
pub(crate) fn iso(bounds: &AxisAlignedBoundingBox, up: Vec3, vp: Viewport) -> Camera {
    fit(bounds, vp, iso_dir(up), up, FOV)
}

/// The camera on the side `dir` points to from the center of `bounds` (a
/// unit vector), `cam_up` up and `fov` degrees of field of view, as close
/// as it can be with all eight corners on screen (and a small margin).
pub(crate) fn fit(bounds: &AxisAlignedBoundingBox, vp: Viewport, dir: Vec3, cam_up: Vec3, fov: f32) -> Camera {
    let right = cam_up.cross(dir).normalize();
    let up = dir.cross(right);
    let ty = (fov.to_radians() / 2.0).tan() / 1.08;
    let tx = ty * px_f32(vp.width) / px_f32(vp.height.max(1));
    let (lo, hi, radius) = (bounds.min(), bounds.max(), radius(bounds));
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

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::PointsIn;
    use three_d::{CpuModel, Deg, Mat4};
    use three_d_asset::{Positions, Primitive, TriMesh};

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

    // the start's view is the fit along the iso side at the default fov
    #[test]
    fn iso_is_the_default_fit() {
        let bb = AxisAlignedBoundingBox::new_with_positions(&[vec3(0.0, 0.0, 0.0), vec3(1.0, 2.0, 3.0)]);
        let vp = Viewport::new_at_origo(800, 600);
        let (a, b) = (
            iso(&bb, Vec3::unit_z(), vp),
            fit(&bb, vp, iso_dir(Vec3::unit_z()), Vec3::unit_z(), FOV),
        );
        assert_eq!((a.position(), a.target(), a.z_far()), (b.position(), b.target(), b.z_far()));
        assert!((radius(&bb) - 14.0_f32.sqrt() / 2.0).abs() < 1e-6, "{}", radius(&bb));
    }

    // a placed mesh: its box is its local box's corners placed, wider than
    // the tight box of its placed vertices a file's extent says
    #[test]
    fn a_turned_mesh_frames_its_placed_box() {
        let tri = TriMesh {
            positions: Positions::F32(vec![vec3(0.0, 0.0, 0.0), vec3(1.0, 0.0, 0.0), vec3(0.0, 1.0, 0.0)]),
            ..Default::default()
        };
        let turn = Mat4::from_angle_z(Deg(45.0));
        let m = CpuModel {
            name: String::new(),
            geometries: vec![Primitive {
                name: String::new(),
                transformation: turn,
                animations: vec![],
                geometry: Geometry::Triangles(tri),
                material_index: None,
            }],
            materials: vec![],
        };
        let bb = bounds(&Input::Mesh(m));
        // the local unit square's corner (1, 1) turns to (0, √2)
        assert!((bb.max().y - 2.0_f32.sqrt()).abs() < 1e-6, "{bb:?}");
        // the triangle's own vertices reach √2 / 2 at most
        let tight =
            AxisAlignedBoundingBox::new_with_transformed_positions(&[vec3(0.0, 0.0, 0.0), vec3(1.0, 0.0, 0.0), vec3(0.0, 1.0, 0.0)], turn);
        assert!(tight.max().y < bb.max().y, "{tight:?} vs {bb:?}");
    }

    // a cloud's box: its points'
    #[test]
    fn a_cloud_is_its_points() {
        let input = Input::Points(PointsIn {
            points: vec![[1.0, -2.0, 0.5], [-1.0, 3.0, 0.0]].into(),
            colors: None,
            normals: None,
            fields: vec![],
        });
        let bb = bounds(&input);
        assert_eq!((bb.min(), bb.max()), (vec3(-1.0, -2.0, 0.0), vec3(1.0, 3.0, 0.5)));
    }

    #[cfg(feature = "thumbnail")]
    mod gl {
        use super::*;
        use crate::{
            model::{Item, Purpose, load},
            render::headless,
            test_support::llvmpipe,
        };
        use std::path::Path;
        use three_d::{Geometry as _, Model, PhysicalMaterial};

        /// The box's corners as bits: equal only if equal to the bit.
        fn bits(bb: &AxisAlignedBoundingBox) -> [u32; 6] {
            let (lo, hi) = (bb.min(), bb.max());
            [lo.x, lo.y, lo.z, hi.x, hi.y, hi.z].map(f32::to_bits)
        }

        /// What `name` loads into: its clouds and meshes, as the scene takes them.
        fn inputs(name: &str) -> Vec<Input<'static>> {
            let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/data").join(name);
            let mut inputs = vec![];
            load(&path, [0.5; 3], Purpose::Thumbnail { size: 256 }, &|| false, &mut |item| {
                inputs.push(match item {
                    Item::Cloud(c, _) => Input::Points(PointsIn {
                        points: c.points.into(),
                        colors: None,
                        normals: None,
                        fields: vec![],
                    }),
                    Item::Mesh(m) => Input::Mesh(m),
                });
            })
            .unwrap();
            inputs
        }

        // the box framing reads is the one three-d's GPU parts report,
        // a turned glTF node's too, and a cloud's is its points'
        #[test]
        fn bounds_match_the_gpu_scene() {
            llvmpipe();
            let (ctx, _keep) = headless().unwrap();
            let cloud = inputs("rgb_ascii.pcd").pop().unwrap();
            let points: Vec<Vec3> = match &cloud {
                Input::Points(c) => c.points.iter().copied().map(Vec3::from).collect(),
                Input::Mesh(_) => vec![],
            };
            // as the scene grew its box with a cloud's points
            let mut want = AxisAlignedBoundingBox::EMPTY;
            want.expand(&points);
            assert!(!want.is_empty(), "a cloud");
            assert_eq!(bits(&bounds(&cloud)), bits(&want), "cloud");
            let glb = match inputs("open3d_box.glb").pop().unwrap() {
                Input::Mesh(m) => Some(m),
                Input::Points(_) => None,
            }
            .unwrap();
            let mut turned = glb.clone();
            for g in &mut turned.geometries {
                g.transformation = Mat4::from_angle_z(Deg(30.0)) * g.transformation;
            }
            for (what, m) in [("glb", &glb), ("turned glb", &turned)] {
                let mut want = AxisAlignedBoundingBox::EMPTY;
                for part in Model::<PhysicalMaterial>::new(&ctx, m).unwrap().iter() {
                    want.expand_with_aabb(part.aabb());
                }
                assert!(!want.is_empty(), "{what}");
                assert_eq!(bits(&bounds(&Input::Mesh(m.clone()))), bits(&want), "{what}");
            }
        }
    }
}

// }}}
