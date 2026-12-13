//! What a file is: a cloud, or a mesh (glb/gltf/obj/stl through
//! three-d-asset, ply/off with faces from the readers, step/stp through
//! tridi-step), and which way is up.

// ========================================== Imports ========================================== {{{

use gltf::{Gltf, buffer::Source as Buffer, image::Source as Image};
use std::{
    collections::HashSet,
    fs::{self, OpenOptions},
    io::Read,
    os::unix::fs::OpenOptionsExt,
    panic,
    path::{Component, Path, PathBuf},
    str,
};
use three_d::{CpuMaterial, CpuModel, Mat4, Srgba, Vec3};
use three_d_asset::{Geometry, Indices, Positions, Primitive, TriMesh, io::RawAssets};
use tridi_formats::{Cloud, FormatError, ScalarField, load_cloud_with_fields};
use wavefront_obj::{mtl, obj};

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

/// Reads a glb, gltf, obj or stl, and the files it names beside itself
/// (glTF buffers and images, an OBJ's material library and its textures).
///
/// Not three-d-asset's `io::load`, which opens whatever path a model names:
/// a downloaded `"uri": "/dev/zero"` filled the memory, a pipe blocked the
/// thumbnailer for good. A named file is read only if `beside` allows it;
/// otherwise it's left out, and three-d-asset's error names it.
fn load_asset(path: &Path, ext: &str) -> LoadResult<CpuModel> {
    let asset = |source| LoadError::Asset {
        ext: ext.to_owned(),
        source,
    };
    let bytes = fs::read(path).map_err(|e| asset(three_d_asset::Error::FailedLoading(path.display().to_string(), e)))?;
    // the model under a name of its own: three-d-asset panics on a path that
    // isn't UTF-8, and picks the reader from the extension, case-sensitively
    // (SolidWorks writes .STL). The files it names are then relative to ""
    let key = PathBuf::from(format!("model.{ext}"));
    let dir = path.parent().unwrap_or(Path::new(""));
    let mut raw = RawAssets::new();
    let mut seen = HashSet::from([key.clone()]);
    let mut todo = vec![(key.clone(), bytes)];
    while let Some((name, bytes)) = todo.pop() {
        for r in references(&name, &bytes) {
            if !seen.insert(r.clone()) {
                continue;
            }
            if let Some(b) = beside(dir, &r) {
                todo.push((r, b));
            } else {
                warn!(
                    "{}: not reading {}: missing, outside its folder, or not a file",
                    path.display(),
                    r.display()
                );
            }
        }
        raw.insert(&name, bytes);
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

/// The files the model file `name` names, as three-d-asset will ask for
/// them: relative to `name`'s folder. Only what its readers use: glTF
/// buffers and texture images, an OBJ's material library, a material's
/// diffuse and bump maps; data URIs are inline.
fn references(name: &Path, bytes: &[u8]) -> Vec<PathBuf> {
    let uris: Vec<String> = match name.extension().and_then(|e| e.to_str()) {
        Some("gltf" | "glb") => Gltf::from_slice(bytes).map_or_else(
            |_err| vec![],
            |g| {
                let buffers = g.buffers().filter_map(|b| match b.source() {
                    Buffer::Uri(uri) => Some(uri),
                    Buffer::Bin => None,
                });
                let images = g.textures().filter_map(|t| match t.source().source() {
                    Image::Uri { uri, .. } => Some(uri),
                    Image::View { .. } => None,
                });
                buffers.chain(images).map(str::to_owned).collect()
            },
        ),
        Some("obj") => str::from_utf8(bytes)
            .ok()
            .and_then(|s| obj::parse(s).ok())
            .and_then(|o| o.material_library)
            .into_iter()
            .collect(),
        Some("mtl") => str::from_utf8(bytes)
            .ok()
            .and_then(|s| mtl::parse(s).ok())
            .map(|m| {
                m.materials
                    .into_iter()
                    .flat_map(|m| [m.diffuse_map, m.bump_map])
                    .flatten()
                    .collect()
            })
            .unwrap_or_default(),
        _ => vec![],
    };
    let base = name.parent().unwrap_or(Path::new(""));
    uris.into_iter().filter(|u| !u.starts_with("data:")).map(|u| base.join(u)).collect()
}

/// The bytes of `rel` in `dir`, if it names a regular file there: a
/// relative path without `..`, whose last component isn't a link, and what
/// it opens is a file, not a device or a pipe (opened without blocking,
/// then asked what it is). None for anything else, or a file that can't be
/// read.
fn beside(dir: &Path, rel: &Path) -> Option<Vec<u8>> {
    if !rel.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir)) {
        return None;
    }
    let mut f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join(rel))
        .ok()?;
    if !f.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    #[expect(clippy::verbose_file_reads, reason = "fs::read would follow the link and block on a pipe")]
    f.read_to_end(&mut bytes).ok()?;
    Some(bytes)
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
    use std::{
        env,
        ffi::{CString, OsStr},
        fs,
        io::Cursor,
        os::unix::ffi::{OsStrExt, OsStringExt},
        path::PathBuf,
        process,
        sync::mpsc,
        thread,
        time::Duration,
    };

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

    /// A red material, textured with tex/a.png if `textured`.
    fn mtl(textured: bool) -> String {
        let map = if textured { "map_Kd tex/a.png\n" } else { "" };
        format!("newmtl m\nNs 10\nKa 0 0 0\nKd 1 0 0\nKs 0 0 0\nd 1\nillum 2\n{map}")
    }

    /// A fresh folder for one test's model and the files it names.
    fn folder(name: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("tridi-refs-{}-{name}", process::id()));
        if dir.exists() {
            fs::remove_dir_all(&dir).unwrap();
        }
        fs::create_dir_all(dir.join("tex")).unwrap();
        dir
    }

    /// A glTF triangle whose positions are in the file `bin` names, textured
    /// with the image `image` names.
    fn gltf(bin: &str, image: &str) -> String {
        format!(
            r#"{{"asset":{{"version":"2.0"}},"buffers":[{{"uri":"{bin}","byteLength":36}}],
            "bufferViews":[{{"buffer":0,"byteLength":36}}],
            "accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]}}],
            "images":[{{"uri":"{image}"}}],"textures":[{{"source":0}}],
            "materials":[{{"pbrMetallicRoughness":{{"baseColorTexture":{{"index":0}}}}}}],
            "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"material":0}}]}}],
            "nodes":[{{"mesh":0}}],"scenes":[{{"nodes":[0]}}],"scene":0}}"#
        )
    }

    /// The triangle's positions, and a 1x1 PNG.
    fn write_bin_and_png(dir: &Path) {
        let bin: Vec<u8> = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        fs::write(dir.join("tri.bin"), bin).unwrap();
        let mut png = Vec::new();
        image::RgbaImage::new(1, 1)
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        fs::write(dir.join("tex/a.png"), png).unwrap();
    }

    /// `load` on another thread: a reader stuck on a pipe fails the test
    /// instead of hanging it.
    fn load_within(path: PathBuf, secs: u64) -> Option<LoadResult<Option<usize>>> {
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || tx.send(load(&path, LIGHT.mesh).map(tris)));
        rx.recv_timeout(Duration::from_secs(secs)).ok()
    }

    // the files a glTF or OBJ names beside itself still load
    #[test]
    fn model_with_relative_files_loads() {
        let dir = folder("ok");
        write_bin_and_png(&dir);
        fs::write(dir.join("m.gltf"), gltf("tri.bin", "tex/a.png")).unwrap();
        assert_eq!(tris(load(&dir.join("m.gltf"), LIGHT.mesh).unwrap()), Some(1));
        fs::write(dir.join("m.mtl"), mtl(true)).unwrap();
        fs::write(dir.join("m.obj"), "mtllib m.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\nusemtl m\nf 1 2 3\n").unwrap();
        assert_eq!(tris(load(&dir.join("m.obj"), LIGHT.mesh).unwrap()), Some(1));
        // a folder whose name isn't UTF-8 (Latin-1, from an old zip): three-d-asset
        // unwraps such paths, and panicked on its way out with a missing texture
        let latin = dir.join(OsStr::from_bytes(b"caf\xe9"));
        fs::create_dir_all(latin.join("tex")).unwrap();
        write_bin_and_png(&latin);
        fs::write(latin.join("m.gltf"), gltf("tri.bin", "tex/a.png")).unwrap();
        assert_eq!(tris(load(&latin.join("m.gltf"), LIGHT.mesh).unwrap()), Some(1));
        fs::write(latin.join("m.gltf"), gltf("tri.bin", "tex/gone.png")).unwrap();
        assert!(load(&latin.join("m.gltf"), LIGHT.mesh).is_err(), "a missing texture");
        fs::remove_dir_all(dir).unwrap();
    }

    // a downloaded model must not make the reader open files elsewhere
    // (an absolute path, or `..`): /dev/zero would fill the memory
    #[test]
    fn model_reads_no_file_outside_its_folder() {
        let (dir, other) = (folder("in"), folder("out"));
        write_bin_and_png(&dir);
        write_bin_and_png(&other);
        let abs = other.join("tri.bin");
        let up = format!("../{}/tri.bin", other.file_name().unwrap().to_str().unwrap());
        for bin in [abs.to_str().unwrap(), &up, "/dev/zero"] {
            fs::write(dir.join("m.gltf"), gltf(bin, "tex/a.png")).unwrap();
            assert!(load(&dir.join("m.gltf"), LIGHT.mesh).is_err(), "{bin} was read");
        }
        fs::write(other.join("m.mtl"), mtl(false)).unwrap();
        let obj = format!("mtllib {}\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n", other.join("m.mtl").display());
        fs::write(dir.join("m.obj"), obj).unwrap();
        assert!(load(&dir.join("m.obj"), LIGHT.mesh).is_err(), "the outside .mtl was read");
        fs::write(dir.join("z.obj"), "mtllib /dev/zero\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();
        assert!(matches!(load_within(dir.join("z.obj"), 5), Some(Err(_))), "/dev/zero was read");
        fs::remove_dir_all(dir).unwrap();
        fs::remove_dir_all(other).unwrap();
    }

    // a pipe (or a device) named as a buffer: an error, not a reader that
    // blocks forever
    #[test]
    fn model_reads_only_regular_files() {
        let dir = folder("fifo");
        write_bin_and_png(&dir);
        let fifo = CString::new(dir.join("pipe.bin").into_os_string().into_vec()).unwrap();
        // SAFETY: a valid C string, alive for the call
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0, "mkfifo");
        fs::write(dir.join("m.gltf"), gltf("pipe.bin", "tex/a.png")).unwrap();
        let r = load_within(dir.join("m.gltf"), 5);
        assert!(matches!(r, Some(Err(_))), "the pipe was opened: {r:?}");
        fs::remove_dir_all(dir).unwrap();
    }
}

// }}}
