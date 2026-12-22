//! Meshes made into the one kind the renderer takes, and what is read off
//! their geometry: their count, their normals and their box.

// ========================================== Imports ========================================== {{{

use std::path::Path;
use tridi_formats::{Cloud, FormatError, load_stl, open_file};

use crate::{
    load::{Item, LoadResult, Purpose, asset::Budget},
    math::{
        AxisAlignedBoundingBox, CpuMaterial, CpuModel, Geometry, Indices, InnerSpace, Mat4, Matrix, Positions, Primitive, SquareMatrix,
        Srgba, TriMesh, Vec3,
    },
};

#[cfg(feature = "step")]
use tridi_step::StepMesh;

// }}}

// ========================================== Readers ========================================== {{{

/// An STL, by our own reader: each facet its three corners, which gives it
/// a facet's normal, flat, as the format means (CAD parts, 3D prints: hard
/// edges). The window reads it whole, up to `model_bytes`; a thumbnail welds
/// it past its budget of triangles, whatever its size.
pub(super) fn stl(path: &Path, purpose: Purpose) -> LoadResult<CpuModel> {
    if purpose == Purpose::View {
        let size = open_file(path).and_then(|f| Budget::new(purpose.model_bytes()).charge(&f.metadata()?));
        size.map_err(FormatError::Io)?;
    }
    let stl = load_stl(path, purpose.triangles())?;
    Ok(model(TriMesh {
        positions: Positions::F32(stl.positions.into_iter().map(Vec3::from).collect()),
        indices: Indices::None,
        ..Default::default()
    }))
}

/// A PLY or OFF mesh; flat if it was welded (`flat`).
pub(super) fn from_faces(c: Cloud) -> CpuModel {
    let colors = c.colors.map(|v| v.iter().map(|&[r, g, b]| Srgba::new(r, g, b, 255)).collect());
    let mesh = TriMesh {
        positions: Positions::F32(c.points.into_iter().map(Vec3::from).collect()),
        indices: Indices::U32(c.faces.unwrap_or_default()),
        colors,
        ..Default::default()
    };
    model(if c.sampled_from.is_some() { flat(mesh) } else { mesh })
}

#[cfg(feature = "step")]
pub(super) fn tri_mesh(m: StepMesh) -> TriMesh {
    TriMesh {
        positions: Positions::F32(m.positions.into_iter().map(Vec3::from).collect()),
        normals: Some(m.normals.into_iter().map(Vec3::from).collect()),
        colors: m
            .colors
            .map(|c| c.into_iter().map(|[r, g, b]| Srgba::from([r, g, b, 1.0])).collect()),
        indices: Indices::None,
        ..Default::default()
    }
}

pub(crate) fn model(mesh: TriMesh) -> CpuModel {
    CpuModel {
        name: String::new(),
        geometries: vec![Primitive {
            name: String::new(),
            transformation: Mat4::from_scale(1.0),
            animations: vec![],
            geometry: Geometry::Triangles(mesh),
            material_index: None,
        }],
        materials: vec![],
    }
}

/// `mesh` as a soup, each triangle its own three corners, so that each is
/// given its facet's normal (`finish`): drawn flat, as an STL. For a mesh
/// whose vertices no longer say where its edges are hard. A file splits a
/// vertex where its faces meet at an edge (an OBJ by its `vn`, a glTF or a
/// PLY by a second vertex); welding moves both halves to one cell, and a
/// streamed OBJ or glTF reads no normal: normals averaged over the shared
/// vertex melt a CAD part's edges. At the weld's density a triangle is
/// about a pixel, so a smooth surface drawn flat looks the same. Costs three
/// vertices a triangle, bounded by the weld's budget.
pub(crate) fn flat(mesh: TriMesh) -> TriMesh {
    let Indices::U32(idx) = &mesh.indices else {
        return mesh;
    };
    let at = |i: &u32| usize::try_from(*i).unwrap_or(usize::MAX);
    let pos = mesh.positions.to_f32();
    TriMesh {
        positions: Positions::F32(
            idx.iter()
                .map(|i| pos.get(at(i)).copied().unwrap_or(Vec3::new(0.0, 0.0, 0.0)))
                .collect(),
        ),
        colors: mesh
            .colors
            .as_ref()
            .map(|c| idx.iter().map(|i| c.get(at(i)).copied().unwrap_or(Srgba::WHITE)).collect()),
        indices: Indices::None,
        ..Default::default()
    }
}

/// Normals where missing or not one per vertex (a loader's normals of the
/// wrong length the renderer refuses or misreads), and the grey for a
/// primitive without a material, which would be white on white.
pub(super) fn finish(mut model: CpuModel, grey: [f32; 3]) -> Item {
    let slot = model.materials.len();
    let mut used = false;
    for g in &mut model.geometries {
        if let Geometry::Triangles(t) = &mut g.geometry
            && t.normals.as_ref().is_none_or(|n| n.len() != t.vertex_count())
        {
            t.compute_normals();
        }
        if g.material_index.is_none() {
            g.material_index = Some(slot);
            used = true;
        }
    }
    if used {
        let white = model
            .geometries
            .iter()
            .any(|g| matches!(&g.geometry, Geometry::Triangles(t) if t.colors.is_some()));
        // with vertex colors the albedo multiplies them: keep it white
        let albedo = if white {
            Srgba::WHITE
        } else {
            Srgba::from([grey[0], grey[1], grey[2], 1.0])
        };
        model.materials.push(CpuMaterial {
            albedo,
            roughness: 0.6,
            metallic: 0.0,
            ..Default::default()
        });
    }
    Item::Mesh(model)
}

// }}}

// ========================================= Geometry ========================================== {{{

#[must_use]
pub fn triangles(m: &CpuModel) -> usize {
    m.geometries
        .iter()
        .map(|g| match &g.geometry {
            Geometry::Triangles(t) => t.triangle_count(),
            Geometry::Points(_) => 0,
        })
        .sum()
}

/// A mesh's vertices where it places them and their normals, the ones
/// shading uses (the loader fills in those a file lacks), one per vertex. A
/// piece without normals, or whose placement can't be inverted (it squashes
/// it flat), is left out.
pub(crate) fn vertex_normals(m: &CpuModel) -> (Vec<[f32; 3]>, Vec<[f32; 3]>) {
    let (mut vertices, mut normals) = (vec![], vec![]);
    for g in &m.geometries {
        let Geometry::Triangles(t) = &g.geometry else { continue };
        // normals move by the inverse transpose, so a stretched mesh's stay
        // across its faces
        let (Some(n), Some(inv)) = (&t.normals, g.transformation.invert()) else {
            continue;
        };
        let to_normal = inv.transpose();
        let p = t.positions.to_f32();
        for (p, n) in p.into_iter().zip(n) {
            vertices.push((g.transformation * p.extend(1.0)).truncate().into());
            let n = (to_normal * n.extend(0.0)).truncate();
            normals.push(n.normalize().into());
        }
    }
    (vertices, normals)
}

pub(crate) fn bbox<I: Iterator<Item = Vec3>>(pts: I) -> AxisAlignedBoundingBox {
    let mut bb = AxisAlignedBoundingBox::EMPTY;
    // one point at a time: a cloud's points are not copied to get its box
    for p in pts {
        bb.expand(&[p]);
    }
    bb
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        color::theme::LIGHT,
        load::{
            self, streamed,
            tests_support::{folder, load, tris},
        },
        math,
        test_support::tmp,
    };
    use std::{
        fmt::Write as _,
        fs::{self, File},
        io::{self, Write},
    };

    // a stretched mesh's normals stay across its faces: a slope 1 in x
    // stretched twice along x tilts less
    #[test]
    fn mesh_normals_where_it_is_placed() {
        use crate::math::{Indices, Mat4, Positions, Primitive, TriMesh, vec3};
        let n = vec3(-1.0, 0.0, 1.0).normalize();
        let mesh = TriMesh {
            positions: Positions::F32(vec![vec3(0.0, 0.0, 0.0), vec3(1.0, 0.0, 1.0), vec3(0.0, 1.0, 0.0)]),
            normals: Some(vec![n; 3]),
            indices: Indices::None,
            ..Default::default()
        };
        let m = CpuModel {
            name: String::new(),
            geometries: vec![Primitive {
                name: String::new(),
                transformation: Mat4::from_translation(vec3(0.0, 0.0, 5.0)) * Mat4::from_nonuniform_scale(2.0, 1.0, 1.0),
                animations: vec![],
                geometry: Geometry::Triangles(mesh),
                material_index: None,
            }],
            materials: vec![],
        };
        let (vertices, normals) = vertex_normals(&m);
        assert_eq!(vertices, [[0.0, 0.0, 5.0], [2.0, 0.0, 6.0], [0.0, 1.0, 5.0]]);
        let want = vec3(-1.0, 0.0, 2.0).normalize();
        for got in normals {
            assert!((Vec3::from(got) - want).magnitude() < 1e-5, "{got:?}");
        }
    }

    #[test]
    fn ply_with_faces_is_a_mesh() {
        // a quad as one 4-sided face: fan-triangulated into 2
        let ascii = b"ply\nformat ascii 1.0\nelement vertex 4\nproperty float x\nproperty float y\nproperty float z\nelement face 1\nproperty list uchar int vertex_indices\nend_header\n0 0 0\n1 0 0\n1 1 0\n0 1 0\n4 0 1 2 3\n";
        assert_eq!(tris(load(&tmp("q.ply", ascii), LIGHT.mesh).unwrap()), Some(2));

        let mut bin = b"ply\nformat binary_little_endian 1.0\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\nelement face 1\nproperty list uchar uint vertex_indices\nend_header\n".to_vec();
        for v in [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
            bin.extend(v.to_le_bytes());
        }
        bin.push(3);
        for i in [0_u32, 1, 2] {
            bin.extend(i.to_le_bytes());
        }
        assert_eq!(tris(load(&tmp("t.ply", &bin), LIGHT.mesh).unwrap()), Some(1));

        let bad = b"ply\nformat ascii 1.0\nelement vertex 1\nproperty float x\nproperty float y\nproperty float z\nelement face 1\nproperty list uchar int vertex_indices\nend_header\n0 0 0\n3 0 1 2\n";
        assert!(load(&tmp("bad_face.ply", bad), LIGHT.mesh).is_err(), "face index out of range");
    }

    #[test]
    fn off_and_coff() {
        let off = b"OFF\n# a triangle\n3 1 0\n0 0 0\n1 0 0\n0 1 0\n3 0 1 2\n";
        assert_eq!(tris(load(&tmp("t.off", off), LIGHT.mesh).unwrap()), Some(1));
        let coff = b"COFF 4 1 0\n0 0 0 255 0 0 255\n1 0 0 0 255 0 255\n1 1 0 0 0 255 255\n0 1 0 9 9 9 255\n4 0 1 2 3\n";
        assert_eq!(tris(load(&tmp("q.off", coff), LIGHT.mesh).unwrap()), Some(2));
    }

    #[test]
    fn stl_and_obj() {
        let stl = b"solid t\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid t\n";
        assert_eq!(tris(load(&tmp("t.stl", stl), LIGHT.mesh).unwrap()), Some(1));
        // SolidWorks' uppercase extension counts as .stl
        assert_eq!(tris(load(&tmp("T.STL", stl), LIGHT.mesh).unwrap()), Some(1));
        let obj = b"v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nf 1 2 3 4\n";
        assert_eq!(tris(load(&tmp("q.obj", obj), LIGHT.mesh).unwrap()), Some(2));
    }

    /// The vertices and normals of a mesh read from `stl`.
    fn stl_normals(name: &str, stl: &str) -> (usize, Vec<Vec3>) {
        match load(&tmp(name, stl.as_bytes()), LIGHT.mesh) {
            Ok(Item::Mesh(m)) => match &m.geometries[0].geometry {
                Geometry::Triangles(t) => {
                    let normals = t.normals.clone().unwrap_or_default();
                    let facets = normals.as_chunks::<3>().0;
                    assert!(
                        matches!(t.indices, Indices::None) && facets.iter().all(|[a, b, c]| a == b && b == c),
                        "a soup, one normal a facet: {:?} {normals:?}",
                        t.indices
                    );
                    (t.vertex_count(), normals)
                }
                Geometry::Points(_) => (0, vec![]),
            },
            _ => (0, vec![]),
        }
    }

    /// An ascii STL of `facets`, each three corners; its normals left 0, as
    /// many writers do.
    fn stl_of(facets: &[[[f32; 3]; 3]]) -> String {
        let mut s = "solid s\n".to_owned();
        for f in facets {
            s += "facet normal 0 0 0\nouter loop\n";
            for [x, y, z] in f {
                writeln!(s, "vertex {x} {y} {z}").unwrap();
            }
            s += "endloop\nendfacet\n";
        }
        s + "endsolid s\n"
    }

    // the renderer takes a normal per vertex, and an open surface (a flat
    // quad, 2 facets over 4 corners) once made it panic
    #[test]
    fn an_stl_has_a_normal_per_vertex() {
        let (vertices, normals) = stl_normals(
            "q.stl",
            &stl_of(&[
                [[0., 0., 0.], [1., 0., 0.], [1., 1., 0.]],
                [[0., 0., 0.], [1., 1., 0.], [0., 1., 0.]],
            ]),
        );
        assert_eq!((vertices, normals.len()), (6, 6));
        assert!(
            normals.iter().all(|n| math::InnerSpace::magnitude2(n - Vec3::unit_z()) < 1e-12),
            "{normals:?}"
        );
    }

    // an STL is drawn flat: each corner has its facet's normal, so a cube's
    // faces are three flat shades, not a blob smoothed over its edges
    #[test]
    fn an_stl_is_flat() {
        let corner = |i: u8| [i & 1, i >> 1 & 1, i >> 2 & 1].map(f32::from);
        // each face of the unit cube as two facets, wound outwards
        let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
        let facets: Vec<[[f32; 3]; 3]> = quads
            .iter()
            .flat_map(|&[a, b, c, d]| [[a, b, c], [a, c, d]])
            .map(|t| t.map(corner))
            .collect();
        let (vertices, normals) = stl_normals("cube.stl", &stl_of(&facets));
        assert_eq!((vertices, normals.len()), (36, 36));
        let axis = |n: &Vec3| [n.x, n.y, n.z].iter().filter(|v| v.abs() > 1.0 - 1e-6).count() == 1;
        assert!(normals.iter().all(axis), "{normals:?}");
    }

    /// Whether every normal of `item`, once finished, lies along an axis: a
    /// cube's faces drawn flat.
    fn axis_normals(item: Item) -> bool {
        let Item::Mesh(m) = item else { return false };
        m.geometries.iter().all(|g| match &g.geometry {
            Geometry::Triangles(t) => t.normals.as_ref().is_some_and(|n| {
                n.len() == t.vertex_count()
                    && n.iter()
                        .all(|n| [n.x, n.y, n.z].iter().filter(|v| v.abs() > 1.0 - 1e-6).count() == 1)
            }),
            Geometry::Points(_) => false,
        })
    }

    // a streamed OBJ or glTF (its normals not read) and a welded mesh (whose
    // vertices a hard edge no longer splits) are drawn flat, as an STL: a
    // cube sharing its corners between faces is three flat shades, not a
    // blob smoothed over its edges
    #[test]
    fn a_streamed_or_welded_mesh_is_flat() {
        let corner = |i: u8| [i & 1, i >> 1 & 1, i >> 2 & 1].map(f32::from);
        let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
        let tris: Vec<[u32; 3]> = quads.iter().flat_map(|&[a, b, c, d]| [[a, b, c], [a, c, d]]).collect();
        let dir = folder("flat");
        let mut obj = String::new();
        for i in 0..8 {
            let [x, y, z] = corner(i);
            writeln!(obj, "v {x} {y} {z}").unwrap();
        }
        for [a, b, c] in &tris {
            writeln!(obj, "f {} {} {}", a + 1, b + 1, c + 1).unwrap();
        }
        fs::write(dir.join("cube.obj"), obj).unwrap();
        let streamed = streamed::load(&dir.join("cube.obj"), "obj", usize::MAX).unwrap();
        assert!(axis_normals(finish(streamed, LIGHT.mesh)), "the streamed OBJ is smoothed");
        let mut welded = Cloud::default();
        welded.points = (0..8).map(corner).collect();
        welded.faces = Some(tris.into_flattened());
        welded.sampled_from = Some(8);
        assert!(axis_normals(finish(from_faces(welded), LIGHT.mesh)), "the welded PLY is smoothed");
        fs::remove_dir_all(dir).unwrap();
    }

    // a thumbnail of a mesh of any size: one over the old 256 MiB cap is
    // drawn welded to about the budget, not refused
    #[test]
    fn a_thumbnail_reads_a_mesh_of_any_size() {
        let dir = folder("thumb-big");
        let stl = dir.join("big.stl");
        // a sheet of 2700 x 1000 squares, two facets each
        let (wide, high) = (2700_u16, 1000_u16);
        let facets = 2 * u32::from(wide) * u32::from(high);
        let mut out = io::BufWriter::new(File::create(&stl).unwrap());
        out.write_all(&[[0; 80].as_slice(), &facets.to_le_bytes()].concat()).unwrap();
        let p = |x: u16, y: u16| [f32::from(x), f32::from(y), 0.0];
        for y in 0..high {
            for x in 0..wide {
                for tri in [[p(x, y), p(x + 1, y), p(x + 1, y + 1)], [p(x, y), p(x + 1, y + 1), p(x, y + 1)]] {
                    let mut rec = [0; 50];
                    for (at, v) in tri.iter().flatten().enumerate() {
                        rec[12 + 4 * at..16 + 4 * at].copy_from_slice(&v.to_le_bytes());
                    }
                    out.write_all(&rec).unwrap();
                }
            }
        }
        drop(out);
        assert!(fs::metadata(&stl).unwrap().len() > 256 << 20);
        let purpose = Purpose::Thumbnail { size: 256 };
        let mut drawn = None;
        let r = load::load(&stl, LIGHT.mesh, purpose, &|| false, &mut |i| drawn = tris(i));
        assert!(r.is_ok(), "{r:?}");
        let budget = purpose.triangles().unwrap();
        assert!(
            drawn.is_some_and(|n| n > budget.div_euclid(10) && n <= budget),
            "{drawn:?} of {budget}"
        );
        fs::remove_dir_all(dir).unwrap();
    }
}

// }}}
