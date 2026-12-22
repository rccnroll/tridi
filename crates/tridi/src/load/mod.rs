//! What a file is: a cloud, or a mesh (glb/gltf/obj through three-d-asset,
//! stl and ply/off with faces from the readers, step/stp through
//! tridi-step), and which way is up.

// ======================================== Sub-modules ======================================== {{{

mod asset;
mod buffers;
mod folder;
pub(crate) mod merge;
pub(crate) mod mesh;
mod purpose;
mod streamed;
mod texture;

// }}}

// ======================================== Re-exports ========================================= {{{

pub use folder::Folder;
pub(crate) use purpose::Purpose;

// }}}

// ========================================== Imports ========================================== {{{

use std::{mem, path::Path};
use tridi_formats::{Cloud, FormatError, ScalarField, load_cloud_with_fields};

use crate::{
    load::{
        asset::load_asset,
        mesh::{finish, from_faces, stl, triangles},
    },
    math::{CpuModel, Vec3},
};

#[cfg(feature = "step")]
use crate::load::mesh::{model, tri_mesh};
#[cfg(feature = "step")]
use tridi_step::StepError;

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
        "stl" => stl(path, purpose)?,
        "glb" | "gltf" | "obj" => match load_asset(path, &ext, purpose)? {
            Some(m) => m,
            // only a thumbnail's is ever None: the window's is read whole
            None => streamed::load(path, &ext, purpose.triangles().unwrap_or(usize::MAX))?,
        },
        // a solid is never empty: the helper sends only those with triangles
        #[cfg(feature = "step")]
        "step" | "stp" => {
            let purpose = match purpose {
                Purpose::View => tridi_step::Purpose::View,
                Purpose::Thumbnail { .. } => tridi_step::Purpose::Thumbnail,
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
            let (c, fields) = load_cloud_with_fields(path, purpose.read_options())?;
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

// ========================================== Normals ========================================== {{{

/// The file's normals, taken out of its fields: `normal_x/y/z` (PCL) or
/// `nx/ny/nz` (`Open3D`), all three or none. They color the normals mode and
/// aren't a ramp on their own.
#[must_use]
pub(crate) fn split_normals(fields: Vec<ScalarField>) -> (Option<Vec<[f32; 3]>>, Vec<ScalarField>) {
    for names in [["normal_x", "normal_y", "normal_z"], ["nx", "ny", "nz"]] {
        if !names.iter().all(|n| fields.iter().any(|f| f.name == *n)) {
            continue;
        }
        let (mut normal, rest): (Vec<_>, Vec<_>) = fields.into_iter().partition(|f| names.contains(&f.name.as_str()));
        let [x, y, z] = names.map(|n| {
            let f = normal.iter_mut().find(|f| f.name == n);
            f.map(|f| mem::take(&mut f.values)).unwrap_or_default()
        });
        return (Some(x.into_iter().zip(y).zip(z).map(|((x, y), z)| [x, y, z]).collect()), rest);
    }
    (None, fields)
}

// }}}

// =========================================== Tests =========================================== {{{

/// Fixtures for the tests of `load/`.
#[cfg(test)]
pub(crate) mod tests_support {
    use super::*;
    use crate::load::streamed::{BIN, GLB, JSON};
    use std::{env, fs, path::PathBuf, process};

    /// A fresh folder for one test's model and the files it names.
    pub(crate) fn folder(name: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("tridi-refs-{}-{name}", process::id()));
        if dir.exists() {
            fs::remove_dir_all(&dir).unwrap();
        }
        fs::create_dir_all(dir.join("tex")).unwrap();
        dir
    }

    /// The glb, gltf or obj at `path` read whole, by three-d-asset.
    pub(crate) fn whole(path: &Path) -> CpuModel {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        load_asset(path, ext, Purpose::View).unwrap().unwrap()
    }

    /// A GLB of `json` and, if given, a BIN chunk.
    pub(crate) fn glb(json: &str, bin: Option<&[u8]>) -> Vec<u8> {
        let mut js = json.as_bytes().to_vec();
        js.resize(js.len().next_multiple_of(4), b' ');
        let mut body = [u32::try_from(js.len()).unwrap().to_le_bytes(), JSON.to_le_bytes()].concat();
        body.extend(js);
        if let Some(b) = bin {
            let mut b = b.to_vec();
            b.resize(b.len().next_multiple_of(4), 0);
            body.extend(u32::try_from(b.len()).unwrap().to_le_bytes());
            body.extend(BIN.to_le_bytes());
            body.extend(b);
        }
        let mut out = [
            GLB.to_le_bytes(),
            2_u32.to_le_bytes(),
            u32::try_from(12 + body.len()).unwrap().to_le_bytes(),
        ]
        .concat();
        out.extend(body);
        out
    }

    /// Standard base64, as a data URI writes it.
    pub(crate) fn base64(b: &[u8]) -> String {
        const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut s = String::new();
        for c in b.chunks(3) {
            let v = c.iter().enumerate().fold(0_u32, |v, (k, &x)| v | u32::from(x) << (16 - 8 * k));
            for k in 0..4 {
                let ch = if k <= c.len() {
                    char::from(ABC[usize::try_from(v >> (18 - 6 * k) & 63).unwrap()])
                } else {
                    '='
                };
                s.push(ch);
            }
        }
        s
    }

    /// A file that isn't STEP, in its one piece.
    pub(super) fn load(path: &Path, grey: [f32; 3]) -> LoadResult<Item> {
        let mut item = None;
        super::load(path, grey, Purpose::View, &|| false, &mut |i| item = Some(i))?;
        Ok(item.unwrap())
    }

    /// The triangles of a mesh, None for a cloud.
    pub(super) fn tris(item: Item) -> Option<usize> {
        match item {
            Item::Mesh(m) => Some(triangles(&m)),
            Item::Cloud(..) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{tests_support::load, *};
    use crate::{color::theme::LIGHT, test_support::tmp};
    use std::{env, ffi::CString, fs, os::unix::ffi::OsStrExt, process, sync::mpsc, thread, time::Duration};
    use tridi_formats::{ReadOptions, parse_cloud_with_fields};

    // a pipe named like a model, with no writer: an error at once, never a
    // read that waits for one (a file manager's thumbnailer would hang)
    #[test]
    fn a_pipe_is_refused_not_waited_on() {
        let dir = env::temp_dir().join(format!("tridi-fifo-{}", process::id()));
        fs::create_dir_all(&dir).unwrap();
        for ext in ["pcd", "ply", "xyz", "off", "stl", "glb", "step"] {
            let path = dir.join(format!("pipe.{ext}"));
            let c = CString::new(path.as_os_str().as_bytes()).unwrap();
            // SAFETY: a valid C string
            assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0, "mkfifo");
            let (tx, rx) = mpsc::channel();
            thread::spawn(move || tx.send(load(&path, LIGHT.mesh).is_err()));
            let refused = rx.recv_timeout(Duration::from_secs(10));
            assert_eq!(refused, Ok(true), ".{ext}: still waiting after 10 s, or read");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn broken_mesh_is_error() {
        assert!(load(&tmp("bad.glb", b"glTF garbage"), LIGHT.mesh).is_err());
        assert!(load(&tmp("bad.stl", b"solid x\nendsolid x\n"), LIGHT.mesh).is_err());
        assert!(load(&tmp("bad.off", b"OFF\n3 1 0\n0 0 0\n"), LIGHT.mesh).is_err());
        // a Windows object file, not a mesh: three-d-asset panics on it
        assert!(load(&tmp("coff.obj", b"d\x86\x07\x00\xff\xfe"), LIGHT.mesh).is_err());
    }

    /// The scalar fields of an ascii PCD with one point and these columns.
    fn fields(names: &[&str]) -> Vec<ScalarField> {
        let cols = names.join(" ");
        let ones = vec!["4"; names.len()].join(" ");
        let types = vec!["F"; names.len()].join(" ");
        let counts = vec!["1"; names.len()].join(" ");
        let vals: Vec<String> = (0..names.len()).map(|i| i.to_string()).collect();
        let pcd = format!(
            "VERSION 0.7\nFIELDS x y z {cols}\nSIZE 4 4 4 {ones}\nTYPE F F F {types}\nCOUNT 1 1 1 {counts}\nWIDTH 1\nHEIGHT 1\nPOINTS 1\nDATA ascii\n0 0 0 {}\n",
            vals.join(" ")
        );
        parse_cloud_with_fields(pcd.as_bytes(), "pcd", ReadOptions::ALL).unwrap().1
    }

    #[test]
    fn normals_taken_out_of_fields() {
        let (n, rest) = split_normals(fields(&["nx", "ny", "nz", "intensity"]));
        assert_eq!(n, Some(vec![[0.0, 1.0, 2.0]]));
        assert_eq!(rest.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["intensity"]);
        let (n, rest) = split_normals(fields(&["curvature", "normal_x", "normal_y", "normal_z"]));
        assert_eq!(n, Some(vec![[1.0, 2.0, 3.0]]));
        assert_eq!(rest.len(), 1);
        // a normal missing a coordinate isn't one: the fields stay as they are
        let some = fields(&["nx", "ny", "intensity"]);
        let (n, rest) = split_normals(some.clone());
        assert_eq!((n, rest), (None, some));
    }
}

// }}}
