//! What a file is: a cloud, or a mesh (glb/gltf/obj/stl through
//! three-d-asset, ply/off with faces from the readers, step/stp through
//! tridi-step), and which way is up.

// ========================================== Imports ========================================== {{{

use std::{panic, path::Path};
use three_d::{CpuMaterial, CpuModel, Mat4, Srgba, Vec3};
use three_d_asset::{Geometry, Indices, Positions, Primitive, TriMesh, io};
use tridi_formats::{Cloud, FormatError, ScalarField, load_cloud_with_fields};

#[cfg(feature = "step")]
use tridi_step::{StepError, StepMesh};

// }}}

// ========================================== Errors =========================================== {{{

/// Why a file couldn't be opened.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum LoadError {
    #[error(transparent)]
    Format(#[from] FormatError),
    #[cfg(feature = "step")]
    #[error(transparent)]
    Step(#[from] StepError),
    #[error(".{ext} files need tridi's step feature")]
    Unsupported { ext: String },
    #[error("not a valid .{ext} file")]
    Asset {
        ext: String,
        #[source]
        source: three_d_asset::Error,
    },
    /// three-d-asset panicked on it (a .obj that isn't UTF-8, for one).
    #[error("not a valid .{ext} file")]
    Panicked { ext: String },
    #[error("no mesh read")]
    NoMesh,
}

pub(crate) type LoadResult<T> = Result<T, LoadError>;

// }}}

// ========================================== Purpose ========================================== {{{

/// What a file is read for: it sets how a STEP file is tessellated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Purpose {
    /// the window: a fine pass, then a coarse one for what it missed
    View,
    /// a thumbnail: coarse, and what came in 15 s
    #[cfg_attr(not(feature = "thumbnail"), expect(dead_code, reason = "only the thumbnailer reads for one"))]
    Thumbnail,
}

// }}}

// =========================================== Item ============================================ {{{

/// A file read: a cloud to color, with its scalar fields, or a mesh ready
/// for the GPU.
pub enum Item {
    Cloud(Cloud, Vec<ScalarField>),
    Mesh(CpuModel),
}

/// Reads `path` into `part`: in one piece, or a STEP file solid by solid
/// as they're tessellated. `grey` is the color of meshes without a material
/// (the theme's); `purpose` sets how a STEP file is tessellated, and
/// `stop`, looked at while one is, cancels it. Returns how many solids were
/// given up on: 0 but for STEP.
pub fn load(path: &Path, grey: [f32; 3], purpose: Purpose, stop: &dyn Fn() -> bool, part: &mut dyn FnMut(Item)) -> LoadResult<usize> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let model = match ext.as_str() {
        "glb" | "gltf" | "obj" | "stl" => load_asset(path, &ext)?,
        // a solid is never empty: the helper sends only those with triangles
        #[cfg(feature = "step")]
        "step" | "stp" => {
            let purpose = match purpose {
                Purpose::View => tridi_step::Purpose::View,
                Purpose::Thumbnail => tridi_step::Purpose::Thumbnail,
            };
            let solid = |m| part(finish(model(tri_mesh(m)), grey));
            return Ok(tridi_step::load(path, grey, purpose, stop, solid)?);
        }
        #[cfg(not(feature = "step"))]
        "step" | "stp" => {
            // what only STEP reads
            let _ = (purpose, stop);
            return Err(LoadError::Unsupported { ext });
        }
        _ => {
            let (c, fields) = load_cloud_with_fields(path)?;
            if c.faces.is_none() {
                part(Item::Cloud(c, fields));
                return Ok(0);
            }
            from_faces(c)
        }
    };
    if triangles(&model) == 0 {
        return Err(LoadError::NoMesh);
    }
    part(finish(model, grey));
    Ok(0)
}

/// Normals where missing, and the grey for a primitive without a material,
/// which would be white on white.
fn finish(mut model: CpuModel, grey: [f32; 3]) -> Item {
    let slot = model.materials.len();
    let mut used = false;
    for g in &mut model.geometries {
        if let Geometry::Triangles(t) = &mut g.geometry
            && t.normals.is_none()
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

// }}}

// ========================================== Up axis ========================================== {{{

/// Whether `p` is glTF, whose standard is Y-up.
#[must_use]
pub fn is_gltf(p: &Path) -> bool {
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    ext == "glb" || ext == "gltf"
}

/// glTF is Y-up by its standard (followed even though `Open3D`
/// writes scan GLBs Z-up); scans and CAD are Z-up.
#[must_use]
pub fn up_for(gltf: bool) -> Vec3 {
    if gltf { Vec3::unit_y() } else { Vec3::unit_z() }
}

// }}}

// ========================================== Helpers ========================================== {{{

fn load_asset(path: &Path, ext: &str) -> LoadResult<CpuModel> {
    let asset = |source| LoadError::Asset {
        ext: ext.to_owned(),
        source,
    };
    let mut raw = io::load(&[path]).map_err(asset)?;
    // three-d-asset picks the reader from the extension, case-sensitively:
    // SolidWorks writes .STL, so file it under a lowercase name
    let key = path.with_extension(ext);
    if key != path {
        let bytes = raw.remove(path).map_err(asset)?;
        raw.insert(&key, bytes);
    }
    // three-d-asset panics on some files (unwrap on a .obj that isn't UTF-8):
    // make it an error so the other files still open
    // ponytail: the panic message still reaches stderr through the host's hook; the hook is
    // global and the loaders run in parallel, so it isn't swapped for a quiet one
    let r = panic::catch_unwind(panic::AssertUnwindSafe(|| raw.deserialize::<CpuModel>(&key)));
    #[expect(clippy::map_err_ignore, reason = "the panic payload says nothing a user can act on")]
    let model = r.map_err(|_| LoadError::Panicked { ext: ext.to_owned() })?;
    model.map_err(asset)
}

fn from_faces(c: Cloud) -> CpuModel {
    let colors = c.colors.map(|v| v.iter().map(|c| Srgba::from([c[0], c[1], c[2], 1.0])).collect());
    model(TriMesh {
        positions: Positions::F32(c.points.into_iter().map(Vec3::from).collect()),
        indices: Indices::U32(c.faces.unwrap_or_default()),
        colors,
        ..Default::default()
    })
}

#[cfg(feature = "step")]
fn tri_mesh(m: StepMesh) -> TriMesh {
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

fn model(mesh: TriMesh) -> CpuModel {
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

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{test_support::tmp, theme::LIGHT};
    use std::fs;

    /// A file that isn't STEP, in its one piece.
    fn load(path: &Path, grey: [f32; 3]) -> LoadResult<Item> {
        let mut item = None;
        super::load(path, grey, Purpose::View, &|| false, &mut |i| item = Some(i))?;
        Ok(item.unwrap())
    }

    /// The triangles of a mesh, None for a cloud.
    fn tris(item: Item) -> Option<usize> {
        match item {
            Item::Mesh(m) => Some(triangles(&m)),
            Item::Cloud(..) => None,
        }
    }

    // 8. GLB written by Open3D: data in the JSON chunk as data URIs, no BIN
    //    chunk. assimp can't read it back (1.0 needed a workaround); here it
    //    must be a mesh with its 12 box triangles
    #[test]
    fn open3d_glb() {
        let f = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/data/open3d_box.glb");
        let raw = fs::read(&f).unwrap();
        let json_len = usize::try_from(u32::from_le_bytes(raw[12..16].try_into().unwrap())).unwrap();
        assert!(20 + json_len >= raw.len(), "the fixture has a BIN chunk: the case isn't tested");
        assert_eq!(tris(load(&f, LIGHT.mesh).unwrap()), Some(12));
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

    #[test]
    fn broken_mesh_is_error() {
        assert!(load(&tmp("bad.glb", b"glTF garbage"), LIGHT.mesh).is_err());
        assert!(load(&tmp("bad.stl", b"solid x\nendsolid x\n"), LIGHT.mesh).is_err());
        assert!(load(&tmp("bad.off", b"OFF\n3 1 0\n0 0 0\n"), LIGHT.mesh).is_err());
        // a Windows object file, not a mesh: three-d-asset panics on it
        assert!(load(&tmp("coff.obj", b"d\x86\x07\x00\xff\xfe"), LIGHT.mesh).is_err());
    }
}

// }}}
