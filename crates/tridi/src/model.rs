//! What a file is: a cloud, or a mesh (glb/gltf/obj through three-d-asset,
//! stl and ply/off with faces from the readers, step/stp through
//! tridi-step), and which way is up.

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
use tridi_formats::{Cloud, FormatError, ReadOptions, ScalarField, load_cloud_with_fields, load_stl, open_file};
use wavefront_obj::{mtl, obj};

use crate::{
    folder::Folder,
    math::{CpuMaterial, CpuModel, Geometry, Indices, Mat4, Positions, Primitive, Srgba, TriMesh, Vec3},
    streamed, texture,
};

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

/// The most the window holds of one cloud, in bytes of what it keeps of
/// each point (`ReadOptions::bytes`): 12 of position, 3 of color, 4 a field
/// (normals included). The GPU takes about as much again: 12 + 4 (RGBA),
/// and 4 a field. 40M points with colors fill it: 600 MB here, about 1.2 GB
/// with the GPU's copy, what a laptop with 8 GB can still give one window.
/// A cloud over it shows an even sample, and says so: one whose points
/// carry 64 fields shows 2.2M of them, in the same memory.
const VIEW_BYTES: usize = 40_000_000 * 15;

/// What a file is read for: it sets how a STEP file is tessellated, and how
/// much of a cloud is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Purpose {
    /// the window: a fine pass, then a coarse one for what it missed; every
    /// field, and every point up to `VIEW_BYTES`, past which a sample
    View,
    /// a thumbnail `size` pixels square: coarse, and what came in 60 s; a
    /// sample of the points, no fields
    #[cfg_attr(
        not(any(feature = "thumbnail", test)),
        expect(dead_code, reason = "only the thumbnailer and the tests read for one")
    )]
    Thumbnail { size: u32 },
}

impl Purpose {
    /// The most a glb, gltf or obj and the files it names may hold
    /// together, and the window's STL. three-d-asset keeps the bytes, copies
    /// them into vertex vectors, and the renderer copies those to the GPU:
    /// about three times this at the peak (an OBJ, through `wavefront_obj`'s
    /// f64 vertices, six: a 189 MB OBJ took 1.2 GB). The window: what a
    /// laptop still has. A thumbnail reads a model whole, textures and all,
    /// up to 64 MiB; past it, streamed and welded (`streamed.rs`), without its
    /// textures, in about 200 MB whatever its size.
    fn model_bytes(self) -> u64 {
        match self {
            Self::View => 2 << 30,
            Self::Thumbnail { .. } => 64 << 20,
        }
    }

    /// What of a cloud or a PLY/OFF mesh is read. A thumbnail draws a
    /// sample: rendered against the whole cloud of a 10M-point scan, 1M
    /// points looked the same at 256 pixels and 2M at 512: a million points
    /// per 256 pixels of side, started. A mesh is welded (`triangles`). The
    /// window holds at most `VIEW_BYTES` of a cloud, an even sample of a
    /// bigger one, and every triangle.
    fn read_options(self) -> ReadOptions {
        const POINTS_PER_256_PX: usize = 1_000_000;
        let mut opts = ReadOptions::ALL;
        match self {
            Self::View => opts.bytes = Some(VIEW_BYTES),
            Self::Thumbnail { .. } => {
                opts.points = Some(self.per_256_px(POINTS_PER_256_PX));
                opts.fields = false;
                opts.triangles = self.triangles();
            }
        }
        opts
    }

    /// Of a mesh, how many triangles: all for the window; for a thumbnail,
    /// past this many a mesh is welded to a quarter to all of this many
    /// (`weld.rs`).
    /// Rendered against the whole of a 5M-triangle mesh (STL, OBJ and GLB,
    /// iris and llvmpipe), a mesh welded to 250k triangles differed in no
    /// pixel's coverage and by under 0.1 in mean color at 256 and 512
    /// pixels; twice that, per 256 pixels of side, for margin.
    pub(crate) fn triangles(self) -> Option<usize> {
        const TRIANGLES_PER_256_PX: usize = 500_000;
        match self {
            Self::View => None,
            Self::Thumbnail { .. } => Some(self.per_256_px(TRIANGLES_PER_256_PX)),
        }
    }

    /// The widest a texture is kept: what a window shows of it on a 4K
    /// screen (and what any GPU takes); what a thumbnail's 512 pixels at
    /// most could show of it, twice.
    fn texture_side(self) -> u32 {
        match self {
            Self::View => 8192,
            Self::Thumbnail { .. } => 1024,
        }
    }

    /// `n` per 256 pixels of a thumbnail's side, started; `n` for the window.
    fn per_256_px(self, n: usize) -> usize {
        let Self::Thumbnail { size } = self else {
            return n;
        };
        usize::try_from(size.div_ceil(256).max(1)).unwrap_or(1).saturating_mul(n)
    }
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

/// Normals where missing or not one per vertex (a loader's normals of the
/// wrong length the renderer refuses or misreads), and the grey for a
/// primitive without a material, which would be white on white.
fn finish(mut model: CpuModel, grey: [f32; 3]) -> Item {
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
fn load_asset(path: &Path, ext: &str, purpose: Purpose) -> LoadResult<Option<CpuModel>> {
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

/// An STL, by our own reader: each facet its three corners, which gives it
/// a facet's normal, flat, as the format means (CAD parts, 3D prints: hard
/// edges). The window reads it whole, up to `model_bytes`; a thumbnail welds
/// it past its budget of triangles, whatever its size.
fn stl(path: &Path, purpose: Purpose) -> LoadResult<CpuModel> {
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
fn from_faces(c: Cloud) -> CpuModel {
    let colors = c.colors.map(|v| v.iter().map(|&[r, g, b]| Srgba::new(r, g, b, 255)).collect());
    let mesh = TriMesh {
        positions: Positions::F32(c.points.into_iter().map(Vec3::from).collect()),
        indices: Indices::U32(c.faces.unwrap_or_default()),
        colors,
        ..Default::default()
    };
    model(if c.sampled_from.is_some() { flat(mesh) } else { mesh })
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

// }}}

// ========================================== Budget =========================================== {{{

/// What one model's files, its own and those it names, may still take:
/// all together `left` bytes, each file once whatever its names (a link loop or hard links
/// would name one big file many times).
struct Budget {
    left: u64,
    read: HashSet<(u64, u64)>,
}

impl Budget {
    fn new(total: u64) -> Self {
        Self {
            left: total,
            read: HashSet::new(),
        }
    }

    /// Takes the file `m` describes from the budget, and returns its size;
    /// an error, taking nothing, if it doesn't fit or was taken already.
    fn charge(&mut self, m: &Metadata) -> io::Result<u64> {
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

/// Fixtures for the tests of this module and of `streamed`.
#[cfg(test)]
pub(crate) mod tests_support {
    use super::*;
    use crate::streamed::{BIN, GLB, JSON};
    use std::{env, fs, process};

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
}

#[cfg(test)]
mod tests {
    use super::{
        tests_support::{base64, folder, glb},
        *,
    };
    use crate::{math, test_support::tmp, theme::LIGHT};
    use std::{
        env,
        ffi::{CString, OsStr},
        fmt::Write as _,
        fs::{self, File},
        io::{Cursor, Write},
        os::unix::{
            ffi::{OsStrExt, OsStringExt},
            fs::symlink,
        },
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
                super::load(&dir.join(model), LIGHT.mesh, purpose, &|| false, &mut |i| {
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
        let r = super::load(&stl, LIGHT.mesh, purpose, &|| false, &mut |i| drawn = tris(i));
        assert!(r.is_ok(), "{r:?}");
        let budget = purpose.triangles().unwrap();
        assert!(
            drawn.is_some_and(|n| n > budget.div_euclid(10) && n <= budget),
            "{drawn:?} of {budget}"
        );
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
