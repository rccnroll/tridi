//! glb, gltf and obj through three-d-asset, which reads them and the files
//! they name whole, within a budget of bytes.

// ========================================== Imports ========================================== {{{

use data_url::DataUrl;
use gltf::{Glb, Gltf, buffer::Source as Buffer, image::Source as Image, json::serialize};
use std::{
    borrow::Cow,
    collections::HashSet,
    fs::{File, Metadata},
    io::{self, ErrorKind, Read},
    os::unix::fs::MetadataExt,
    panic,
    path::{Path, PathBuf},
    str,
};
use three_d_asset::io::RawAssets;
use tridi_formats::open_file;
use wavefront_obj::{mtl, obj};

use crate::{
    load::{Folder, LoadError, LoadResult, Purpose, texture},
    math::CpuModel,
};

// }}}

// =========================================== Asset =========================================== {{{

/// Reads a glb, gltf or obj, and the files it names beside itself
/// (glTF buffers and images, an OBJ's material library and its textures).
///
/// Not three-d-asset's `io::load`, which opens whatever path a model names:
/// a downloaded `"uri": "/dev/zero"` filled the memory, a pipe blocked the
/// thumbnailer for good. A named file is read only if `beside` allows it;
/// otherwise it's left out, and three-d-asset's error names it. The model's
/// own file and those it names share `purpose`'s budget (`model_bytes`),
/// and its textures, beside it or inside it (`embedded`), its pixels.
/// None for a thumbnail's model over that budget: too big to read whole,
/// it is streamed and welded (`streamed`).
pub(super) fn load_asset(path: &Path, ext: &str, purpose: Purpose) -> LoadResult<Option<CpuModel>> {
    let asset = |source| LoadError::Asset {
        ext: ext.to_owned(),
        source,
    };
    let failed = |p: &Path, e| asset(three_d_asset::Error::FailedLoading(p.display().to_string(), e));
    let streamed = |e: &io::Error| purpose.triangles().is_some() && e.kind() == ErrorKind::FileTooLarge;
    let mut budget = Budget::new(purpose.model_bytes());
    let bytes = match open_file(path).and_then(|f| read_charged(f, &mut budget)) {
        Ok(b) => b,
        Err(e) if streamed(&e) => return Ok(None),
        Err(e) => return Err(failed(path, e)),
    };
    // the model under a name of its own: three-d-asset panics on a path that
    // isn't UTF-8, and picks the reader from the extension, case-sensitively
    // (SolidWorks writes .STL). The files it names are then relative to ""
    let key = PathBuf::from(format!("model.{ext}"));
    // a bare file name's folder is the current one
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let folder = Folder::open(dir).map_err(|e| failed(dir, e))?;
    let mut raw = RawAssets::new();
    let mut seen = HashSet::from([key.clone()]);
    let mut todo = vec![(key.clone(), bytes)];
    while let Some((name, bytes)) = todo.pop() {
        for r in references(&name, &bytes) {
            if !seen.insert(r.clone()) {
                continue;
            }
            match beside(&folder, &r, &mut budget) {
                // an image costs its pixels, not its bytes
                Ok(b) if is_image(&r) => {
                    let small = texture::reduced(&b, purpose.texture_side(), &mut budget.left);
                    todo.push((r, small.unwrap_or(b)));
                }
                Ok(b) => todo.push((r, b)),
                Err(e) if streamed(&e) => return Ok(None),
                Err(e) => warn!("{}: not reading {}: {e}", path.display(), r.display()),
            }
        }
        let bytes = if name == key && (ext == "glb" || ext == "gltf") {
            embedded(bytes, &mut raw, purpose.texture_side(), &mut budget.left)
        } else {
            bytes
        };
        raw.insert(&name, bytes);
    }
    // three-d-asset panics on some files (unwrap on a .obj that isn't UTF-8):
    // make it an error so the other files still open
    // ponytail: the panic message still reaches stderr through the host's hook; the hook is
    // global and the loaders run in parallel, so it isn't swapped for a quiet one
    let r = panic::catch_unwind(panic::AssertUnwindSafe(|| raw.deserialize::<CpuModel>(&key)));
    #[expect(clippy::map_err_ignore, reason = "the panic payload says nothing a user can act on")]
    let model = r.map_err(|_| LoadError::Panicked { ext: ext.to_owned() })?;
    model.map(Some).map_err(asset)
}

/// The files the model file `name` names, as three-d-asset will ask for
/// them: relative to `name`'s folder. Only what its readers use: glTF
/// buffers and texture images, an OBJ's material library, a material's
/// diffuse and bump maps; data URIs are inline.
///
/// NOTE: a copy of three-d-asset 0.10's own lists, in `io/gltf.rs`
/// (`dependencies`: every `buffers[].uri`, every `textures[].source` image
/// `uri`) and `io/obj.rs` (`dependencies_obj`: `mtllib`;
/// `dependencies_mtl`: `map_Kd`, `map_bump`). When three-d-asset is
/// upgraded, check those functions: a file kind they add is missing here
/// until it's added, and the model fails with `NotLoaded`. The `gltf` and
/// `wavefront_obj` versions in Cargo.toml follow three-d-asset's.
fn references(name: &Path, bytes: &[u8]) -> Vec<PathBuf> {
    let uris: Vec<String> = match name.extension().and_then(|e| e.to_str()) {
        // of a GLB, only its JSON chunk: `Gltf::from_slice` would copy the
        // binary one, the whole model
        Some("gltf" | "glb") => Gltf::from_slice(&Glb::from_slice(bytes).map_or(Cow::Borrowed(bytes), |g| g.json)).map_or_else(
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

/// The glTF or GLB `model` as three-d-asset will be given it, its own
/// images (in a buffer, or a data URI) counted and reduced as those beside
/// it are (`texture::reduced`): three-d-asset would decode them whole. A
/// reduced one is put in `raw` under a name of its own, which the model
/// then names instead. A GLB with one is split: its JSON, rewritten, is the
/// model, and its BIN chunk a buffer by that name. The JSON is rewritten
/// through `gltf::json`, which keeps what three-d-asset's reader (the same
/// crate, with the same features) can see. Only after the files the model
/// names were read into `raw`: an image may lie in one of its buffers.
fn embedded(model: Vec<u8>, raw: &mut RawAssets, side: u32, left: &mut u64) -> Vec<u8> {
    const BIN: &str = "tridi-bin";
    // where a GLB's JSON and BIN chunks lie; a .gltf is all JSON
    let (json, bin) = match Glb::from_slice(&model) {
        Ok(g) => {
            let bin_at = 20 + g.json.len() + 8;
            (20..20 + g.json.len(), g.bin.map(|b| bin_at..bin_at + b.len()))
        }
        Err(_) => (0..model.len(), None),
    };
    let Some(Ok(Gltf { document, .. })) = model.get(json).map(Gltf::from_slice) else {
        return model;
    };
    let mut root = document.into_json();
    let mut images: Vec<usize> = root.textures.iter().map(|t| t.source.value()).collect();
    images.sort_unstable();
    images.dedup();
    let mut changed = false;
    for i in images {
        let Some(image) = root.images.get(i) else { continue };
        let bytes = match (&image.uri, image.buffer_view) {
            (Some(uri), _) if uri.starts_with("data:") => data_uri(uri),
            (None, Some(view)) => root.buffer_views.get(view.value()).and_then(|v| {
                let start = usize::try_from(v.byte_offset.map_or(0, |o| o.0)).ok()?;
                let range = start..start.checked_add(usize::try_from(v.byte_length.0).ok()?)?;
                let buffer: Cow<'_, [u8]> = match &root.buffers.get(v.buffer.value())?.uri {
                    None => Cow::Borrowed(model.get(bin.clone()?)?),
                    Some(uri) if uri.starts_with("data:") => Cow::Owned(data_uri(uri)?),
                    Some(uri) => Cow::Borrowed(raw.get(Path::new(uri)).ok()?),
                };
                Some(buffer.get(range)?.to_vec())
            }),
            _ => None,
        };
        let Some(small) = bytes.and_then(|b| texture::reduced(&b, side, left)) else {
            continue;
        };
        let name = format!("tridi-image-{i}.png");
        raw.insert(&name, small);
        if let Some(image) = root.images.get_mut(i) {
            (image.uri, image.buffer_view, image.mime_type) = (Some(name), None, None);
        }
        changed = true;
    }
    if !changed {
        return model;
    }
    // the GLB's own buffer (the one without a URI) by a name
    if bin.is_some() {
        for b in root.buffers.iter_mut().filter(|b| b.uri.is_none()) {
            b.uri = Some(BIN.to_owned());
        }
    }
    let Ok(rewritten) = serialize::to_vec(&root) else {
        return model;
    };
    if let Some(range) = bin {
        // the BIN chunk's bytes moved out of the model's, not copied
        let mut bytes = model;
        bytes.truncate(range.end);
        bytes.drain(..range.start);
        raw.insert(BIN, bytes);
    }
    rewritten
}

/// The bytes of a data URI; None if it isn't one.
fn data_uri(uri: &str) -> Option<Vec<u8>> {
    DataUrl::process(uri).ok()?.decode_to_vec().ok().map(|(bytes, _)| bytes)
}

/// Whether `name` is an image three-d-asset decodes (a texture).
fn is_image(name: &Path) -> bool {
    let ext = name.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    matches!(ext.as_str(), "png" | "jpg" | "jpeg")
}

/// The bytes of the regular file `rel` beneath `folder` (see `Folder` for
/// the rule), charged to `budget`. An error, with nothing read, for
/// anything else, a file over the budget or one read already under another
/// name.
fn beside(folder: &Folder, rel: &Path, budget: &mut Budget) -> io::Result<Vec<u8>> {
    read_charged(folder.open_file(rel)?, budget)
}

/// The bytes of `f`, charged to `budget`; an error, with nothing read, if
/// it's over the budget or was read already.
fn read_charged(f: File, budget: &mut Budget) -> io::Result<Vec<u8>> {
    let size = budget.charge(&f.metadata()?)?;
    let mut bytes = Vec::with_capacity(usize::try_from(size).map_err(io::Error::other)?);
    // `take`: a file that grew since it was measured is read as measured
    f.take(size).read_to_end(&mut bytes)?;
    Ok(bytes)
}

// }}}

// ========================================== Budget =========================================== {{{

/// What one model's files, its own and those it names, may still take:
/// all together `left` bytes, each file once whatever its names (a link loop or hard links
/// would name one big file many times).
pub(super) struct Budget {
    left: u64,
    read: HashSet<(u64, u64)>,
}

impl Budget {
    pub(super) fn new(total: u64) -> Self {
        Self {
            left: total,
            read: HashSet::new(),
        }
    }

    /// Takes the file `m` describes from the budget, and returns its size;
    /// an error, taking nothing, if it doesn't fit or was taken already.
    pub(super) fn charge(&mut self, m: &Metadata) -> io::Result<u64> {
        let size = m.len();
        if size > self.left {
            let why = format!("{size} bytes, over the {} left to the files the model names", self.left);
            return Err(io::Error::new(ErrorKind::FileTooLarge, why));
        }
        if !self.read.insert((m.dev(), m.ino())) {
            return Err(io::Error::other("read already, under another name"));
        }
        self.left -= size;
        Ok(size)
    }
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        color::theme::LIGHT,
        load::{
            self, Item,
            tests_support::{base64, folder, glb, load, tris},
        },
    };
    use std::{
        env,
        ffi::{CString, OsStr},
        fs::{self, File},
        io::{Cursor, Write},
        os::unix::{
            ffi::{OsStrExt, OsStringExt},
            fs::symlink,
        },
        sync::mpsc,
        thread,
        time::Duration,
    };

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

    /// A red material, textured with tex/a.png if `textured`.
    fn mtl(textured: bool) -> String {
        let map = if textured { "map_Kd tex/a.png\n" } else { "" };
        format!("newmtl m\nNs 10\nKa 0 0 0\nKd 1 0 0\nKs 0 0 0\nd 1\nillum 2\n{map}")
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

    // a link anywhere on the way, to a folder or to the file itself, is not
    // followed: an extracted archive or a cloned repository can hold one
    // pointing at /etc or /dev, and the files there are not the model's
    #[test]
    fn model_reads_through_no_link() {
        let (dir, other) = (folder("links"), folder("linked"));
        write_bin_and_png(&dir);
        write_bin_and_png(&other);
        fs::write(other.join("m.mtl"), mtl(false)).unwrap();
        symlink(&other, dir.join("sub")).unwrap();
        symlink("/dev", dir.join("dev")).unwrap();
        symlink(other.join("tri.bin"), dir.join("out.bin")).unwrap();
        symlink("tri.bin", dir.join("in.bin")).unwrap();
        for bin in ["sub/tri.bin", "dev/zero", "out.bin", "in.bin"] {
            fs::write(dir.join("m.gltf"), gltf(bin, "tex/a.png")).unwrap();
            let r = load_within(dir.join("m.gltf"), 5);
            assert!(matches!(r, Some(Err(_))), "{bin} was read: {r:?}");
        }
        fs::write(dir.join("m.obj"), "mtllib sub/m.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();
        assert!(load(&dir.join("m.obj"), LIGHT.mesh).is_err(), "the linked folder's .mtl was read");
        fs::remove_dir_all(dir).unwrap();
        fs::remove_dir_all(other).unwrap();
    }

    /// A glTF whose triangle is in `tri.bin`, naming the other files `more`
    /// as buffers too, as three-d-asset reads every buffer named.
    fn gltf_naming(more: &[String]) -> String {
        let more = more
            .iter()
            .map(|u| format!(r#",{{"uri":"{u}","byteLength":1}}"#))
            .collect::<Vec<_>>()
            .concat();
        gltf("tri.bin", "tex/a.png").replacen(r#""byteLength":36}"#, &format!(r#""byteLength":36}}{more}"#), 1)
    }

    // a file bigger than a model's files may be is refused before it's read:
    // a sparse file costs nothing on disk and its size in memory
    #[test]
    fn model_reads_no_file_over_its_cap() {
        let dir = folder("sparse");
        write_bin_and_png(&dir);
        File::create(dir.join("big.bin"))
            .unwrap()
            .set_len(Purpose::View.model_bytes() + 1)
            .unwrap();
        fs::write(dir.join("m.gltf"), gltf_naming(&["big.bin".to_owned()])).unwrap();
        let r = load_within(dir.join("m.gltf"), 20);
        assert!(matches!(r, Some(Err(_))), "the sparse file was read: {r:?}");
        fs::remove_dir_all(dir).unwrap();
    }

    // a texture is counted in pixels, not bytes: a few KB of PNG can say
    // 16384 x 8192 (half a GiB decoded); a thumbnail's is reduced to what it
    // draws, a row at a time, the window's kept as it is up to its side.
    // Wherever it is: beside the model, inside a GLB, in a data URI
    #[test]
    fn a_texture_is_reduced_to_what_is_drawn() {
        let dir = folder("big-texture");
        write_bin_and_png(&dir);
        let (w, h) = (4096, 2048);
        let mut enc = png::Encoder::new(File::create(dir.join("tex/a.png")).unwrap(), w, h);
        enc.set_color(png::ColorType::Rgba);
        let mut png = enc.write_header().unwrap();
        let mut rows = png.stream_writer().unwrap();
        let row: Vec<u8> = (0..w).flat_map(|x| [u8::try_from(x % 256).unwrap(), 0, 0, 255]).collect();
        for _ in 0..h {
            rows.write_all(&row).unwrap();
        }
        rows.finish().unwrap();
        png.finish().unwrap();
        fs::write(dir.join("m.gltf"), gltf("tri.bin", "tex/a.png")).unwrap();
        // the same PNG after the triangle in a GLB's BIN chunk, and as a data URI
        let png = fs::read(dir.join("tex/a.png")).unwrap();
        let bin = [fs::read(dir.join("tri.bin")).unwrap(), png.clone()].concat();
        let inside = gltf("tri.bin", "tex/a.png")
            .replace(
                r#"{"uri":"tri.bin","byteLength":36}"#,
                &format!(r#"{{"byteLength":{}}}"#, bin.len()),
            )
            .replace(
                r#"[{"buffer":0,"byteLength":36}]"#,
                &format!(
                    r#"[{{"buffer":0,"byteLength":36}},{{"buffer":0,"byteOffset":36,"byteLength":{}}}]"#,
                    png.len()
                ),
            )
            .replace(r#"{"uri":"tex/a.png"}"#, r#"{"bufferView":1,"mimeType":"image/png"}"#);
        fs::write(dir.join("m.glb"), glb(&inside, Some(&bin))).unwrap();
        fs::write(
            dir.join("d.gltf"),
            gltf("tri.bin", &format!("data:image/png;base64,{}", base64(&png))),
        )
        .unwrap();
        for model in ["m.gltf", "m.glb", "d.gltf"] {
            for (purpose, side) in [(Purpose::Thumbnail { size: 256 }, (1024, 512)), (Purpose::View, (4096, 2048))] {
                let mut texture = None;
                load::load(&dir.join(model), LIGHT.mesh, purpose, &|| false, &mut |i| {
                    if let Item::Mesh(m) = i {
                        texture = m
                            .materials
                            .iter()
                            .find_map(|m| m.albedo_texture.as_ref().map(|t| (t.width, t.height)));
                    }
                })
                .unwrap();
                assert_eq!(texture, Some(side), "{model}, {purpose:?}");
            }
        }
        fs::remove_dir_all(dir).unwrap();
    }

    // one file named many times, by its hard links, is read once: the names
    // are many, the memory one file's. The glTF's second buffer is then
    // missing, and three-d-asset refuses the model; read under each name,
    // it opens. (`./big.bin` would be no test: three-d-asset fails to find
    // such a name whether it was read or not)
    #[test]
    fn model_reads_a_file_once() {
        let dir = folder("aliases");
        write_bin_and_png(&dir);
        File::create(dir.join("big.bin")).unwrap().set_len(64 << 20).unwrap();
        let mut aliases = vec!["big.bin".to_owned()];
        for n in 0..7 {
            let name = format!("hard{n}.bin");
            fs::hard_link(dir.join("big.bin"), dir.join(&name)).unwrap();
            aliases.push(name);
        }
        fs::write(dir.join("m.gltf"), gltf_naming(&aliases)).unwrap();
        let r = load_within(dir.join("m.gltf"), 20);
        assert!(matches!(r, Some(Err(_))), "the aliases were read: {r:?}");
        fs::remove_dir_all(dir).unwrap();
    }

    // each file once, all under the total, one big file as well as small
    // ones; a refused file takes nothing from what's left
    #[test]
    fn budget_takes_each_file_once() {
        let dir = folder("budget");
        for (name, len) in [("a", 10), ("b", 10), ("c", 11), ("d", 5), ("e", 4)] {
            fs::write(dir.join(name), vec![0; len]).unwrap();
        }
        fs::hard_link(dir.join("a"), dir.join("hard")).unwrap();
        let folder = Folder::open(&dir).unwrap();
        let mut budget = Budget::new(25);
        let mut read = |name: &str| beside(&folder, Path::new(name), &mut budget).map(|b| b.len());
        assert_eq!(read("a").unwrap(), 10);
        assert!(read("hard").is_err(), "a's hard link was read again, with 15 left");
        assert_eq!(read("c").unwrap(), 11, "one file may take most of the total");
        assert!(read("d").is_err(), "5 bytes, over the 4 left");
        assert_eq!(read("e").unwrap(), 4, "what's left");
        // read into a buffer of the file's size, not one doubled as it grew
        let mut budget = Budget::new(25);
        let b = beside(&folder, Path::new("b"), &mut budget).unwrap();
        assert_eq!(b.capacity(), b.len(), "the buffer is the file's size");
        fs::remove_dir_all(dir).unwrap();
    }
}

// }}}
