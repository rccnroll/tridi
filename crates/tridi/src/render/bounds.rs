//! A file's box as the GPU scene places it. Pure math, no GL.

// ========================================== Imports ========================================== {{{

use three_d::{AxisAlignedBoundingBox, CpuModel, Mat4, SquareMatrix, Vec3};
use three_d_asset::Geometry;

use super::Input;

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

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::PointsIn;
    use three_d::{CpuModel, Deg, Mat4, vec3};
    use three_d_asset::{Positions, Primitive, TriMesh};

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
