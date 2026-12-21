//! A file's box as the GPU scene places it. Pure math, no GL.

// ========================================== Imports ========================================== {{{

use three_d_asset::{AxisAlignedBoundingBox, Geometry, Mat4, Model as CpuModel, SquareMatrix, Vec3};

use super::Input;

// }}}

// ========================================== Bounds =========================================== {{{

/// The box `input` takes in the scene: a cloud's points; a mesh's parts
/// each as three-d's `Model` boxes it, its local box with the corners
/// placed by the part's transformation. Not the tight box of the placed
/// vertices, which is what a file's extent says.
pub(super) fn bounds(input: &Input<'_>) -> AxisAlignedBoundingBox {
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

/// The box `m` takes in the scene: each part's own box with its corners
/// placed, not the tight one of its placed vertices.
pub fn mesh_bounds(m: &CpuModel) -> AxisAlignedBoundingBox {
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
    use three_d::Deg;
    use three_d_asset::{Positions, Primitive, TriMesh, vec3};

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
        use crate::render::fixtures::{on_llvmpipe, the_box};
        use three_d::{Geometry as _, Model, PhysicalMaterial};

        /// The box's corners as bits: equal only if equal to the bit.
        fn bits(bb: &AxisAlignedBoundingBox) -> [u32; 6] {
            let (lo, hi) = (bb.min(), bb.max());
            [lo.x, lo.y, lo.z, hi.x, hi.y, hi.z].map(f32::to_bits)
        }

        /// 40 points, a cloud as the scene takes it.
        fn cloud() -> Input<'static> {
            let points: Vec<[f32; 3]> = (0..40_u8).map(f32::from).map(|i| [0.5 * i, -i, i * i / 10.0]).collect();
            Input::Points(PointsIn {
                points: points.into(),
                colors: None,
                normals: None,
                fields: vec![],
            })
        }

        // the box framing reads is the one three-d's GPU parts report,
        // a turned glTF node's too, and a cloud's is its points'
        #[test]
        fn bounds_match_the_gpu_scene() {
            let gl = on_llvmpipe();
            let cloud = cloud();
            let points: Vec<Vec3> = match &cloud {
                Input::Points(c) => c.points.iter().copied().map(Vec3::from).collect(),
                Input::Mesh(_) => vec![],
            };
            // as the scene grew its box with a cloud's points
            let mut want = AxisAlignedBoundingBox::EMPTY;
            want.expand(&points);
            assert!(!want.is_empty(), "a cloud");
            assert_eq!(bits(&bounds(&cloud)), bits(&want), "cloud");
            let glb = the_box();
            let mut turned = glb.clone();
            for g in &mut turned.geometries {
                g.transformation = Mat4::from_angle_z(Deg(30.0)) * g.transformation;
            }
            for (what, m) in [("glb", &glb), ("turned glb", &turned)] {
                let mut want = AxisAlignedBoundingBox::EMPTY;
                for part in Model::<PhysicalMaterial>::new(&gl.ctx, m).unwrap().iter() {
                    want.expand_with_aabb(part.aabb());
                }
                assert!(!want.is_empty(), "{what}");
                assert_eq!(bits(&bounds(&Input::Mesh(m.clone()))), bits(&want), "{what}");
            }
        }
    }
}

// }}}
