//! A thumbnail's glTF or OBJ too big to read whole: read as a stream in one
//! pass, welded past a budget of triangles (`tridi_formats::Weld`), in
//! memory set by that budget (and 4 bytes per vertex), not by the file.
//!
//! three-d-asset reads a model whole, and holds it several times over (the
//! bytes, its vertex vectors, an OBJ's f64 vertices). Past what a thumbnail
//! may read whole (`Purpose::model_bytes`), the model is read here instead,
//! each primitive's vertices then its triangles. Its colors are kept (vertex
//! colors, glTF's base color, an OBJ material's diffuse), not its textures:
//! at a thumbnail's size the mesh reads by its shape and shading.
//!
//! glTF: the buffers are read where they lie (the GLB's BIN chunk, a .bin
//! beside the model, or a data URI) a few bytes at a time, never whole. A
//! data URI (`Open3D` writes all its GLBs so) is base64 inside the JSON: the
//! JSON is read once, the URIs' text left in the file and replaced by a
//! name, and the base64 decoded from the file when an accessor is read.

// ========================================== Imports ========================================== {{{

use gltf::{
    Gltf, Primitive, Semantic,
    accessor::{DataType, Dimensions},
    buffer::Source as Buffer,
    mesh::Mode,
    scene::Node,
};
use std::{
    collections::HashMap,
    fs::File,
    io::{self, BufRead, BufReader, ErrorKind, Read},
    os::unix::fs::FileExt,
    path::Path,
};
use three_d::{Mat4, Srgba, Vec3, Vec4};
use three_d_asset::{Indices, Positions, TriMesh};
use tridi_formats::{FormatError, Weld, load_obj, open_file};
use wavefront_obj::mtl;

use crate::{
    Folder, LoadResult,
    model::{flat, model},
};

// }}}

// ========================================= Constants ========================================= {{{

const BUFFER: usize = 1 << 16;

/// The most a material library may take: a text file of a few KB, a
/// thousand materials at most in practice.
const MTL_BYTES: u64 = 16 << 20;

/// A GLB's magic, and its chunks' types.
const GLB: u32 = 0x4654_6C67;
const JSON: u32 = 0x4E4F_534A;
const BIN: u32 = 0x004E_4942;

// }}}

// ======================================== Entry point ======================================== {{{

/// The glb, gltf or obj at `path` (`ext`) as one mesh, welded past
/// `triangles`, drawn flat (`model::flat`): its normals aren't read.
pub fn load(path: &Path, ext: &str, triangles: usize) -> LoadResult<three_d::CpuModel> {
    let mesh = if ext == "obj" {
        obj(path, triangles)?
    } else {
        gltf(path, triangles).map_err(|e| match e {
            Error::Io(e) => FormatError::Io(e),
            Error::Invalid(reason) => FormatError::Invalid { format: "glTF", reason },
        })?
    };
    Ok(model(flat(mesh)))
}

/// Why a glTF couldn't be read.
#[derive(Debug)]
enum Error {
    Io(io::Error),
    Invalid(String),
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<&str> for Error {
    fn from(reason: &str) -> Self {
        Self::Invalid(reason.to_owned())
    }
}

// }}}

// ============================================ OBJ ============================================ {{{

/// An OBJ, streamed and welded, each vertex in its vertex color, else in the diffuse
/// color of the material of a kept triangle that uses it.
fn obj(path: &Path, triangles: usize) -> LoadResult<TriMesh> {
    let o = load_obj(path, Some(triangles))?;
    let diffuse = mtl_diffuse(path, &o.libraries, &o.materials);
    let mut colors: Option<Vec<Srgba>> = o
        .colors
        .map(|c| c.into_iter().map(|[r, g, b]| Srgba::from([r, g, b, 1.0])).collect());
    if diffuse.iter().any(Option::is_some) {
        let colors = colors.get_or_insert_with(|| vec![Srgba::WHITE; o.positions.len()]);
        for (t, m) in o.faces.as_chunks::<3>().0.iter().zip(&o.material) {
            let Some(&Some(kd)) = m.and_then(|m| diffuse.get(usize::try_from(m).ok()?)) else {
                continue;
            };
            for &v in t {
                if let Some(c) = usize::try_from(v).ok().and_then(|v| colors.get_mut(v)) {
                    *c = kd;
                }
            }
        }
    }
    Ok(TriMesh {
        positions: Positions::F32(o.positions.into_iter().map(Vec3::from).collect()),
        indices: Indices::U32(o.faces),
        colors,
        ..Default::default()
    })
}

/// Each of `materials`' diffuse color (Kd), from the `libraries` beside the
/// OBJ at `path`; None for one no library defines, or that can't be read.
fn mtl_diffuse(path: &Path, libraries: &[String], materials: &[String]) -> Vec<Option<Srgba>> {
    let mut kd = vec![None; materials.len()];
    let at: HashMap<&str, usize> = materials.iter().enumerate().map(|(i, n)| (n.as_str(), i)).collect();
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let Ok(folder) = Folder::open(dir) else {
        return kd;
    };
    for lib in libraries {
        let text = folder.open_file(Path::new(lib)).and_then(|f| {
            let mut s = String::new();
            f.take(MTL_BYTES).read_to_string(&mut s)?;
            Ok(s)
        });
        let Ok(set) = text
            .map_err(|e| warn!("{}: not reading {lib}: {e}", path.display()))
            .and_then(|t| mtl::parse(t).map_err(|_err| ()))
        else {
            continue;
        };
        for m in set.materials {
            if let Some(&at) = at.get(m.name.as_str()) {
                let c = m.color_diffuse;
                #[expect(clippy::as_conversions, clippy::cast_possible_truncation, reason = "a color 0..1")]
                let rgb = [c.r as f32, c.g as f32, c.b as f32];
                if let Some(slot) = kd.get_mut(at) {
                    *slot = Some(Srgba::from([rgb[0], rgb[1], rgb[2], 1.0]));
                }
            }
        }
    }
    kd
}

// }}}

// =========================================== glTF ============================================ {{{

/// A mesh's primitive placed in the scene: drawn with `matrix`, its
/// vertices numbered from `base` among all of the model's.
struct Placed<'a> {
    prim: Primitive<'a>,
    matrix: Mat4,
    base: u32,
    vertices: u32,
}

/// A glTF (or GLB), streamed and welded: every triangle primitive of its scene, each
/// where its nodes place it, in its base color times its vertex colors.
fn gltf(path: &Path, triangles: usize) -> Result<TriMesh, Error> {
    let file = open_file(path)?;
    let (json, bin) = if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("glb")) {
        glb_chunks(&file)?
    } else {
        ((0, file.metadata()?.len()), None)
    };
    let (text, uris) = without_data_uris(&file, json.0, json.1)?;
    let doc = Gltf::from_slice(text.as_bytes()).map_err(|e| Error::Invalid(e.to_string()))?;
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let folder = Folder::open(dir)?;
    let mut buffers = vec![];
    for b in doc.buffers() {
        buffers.push(match b.source() {
            Buffer::Bin => {
                let (at, len) = bin.ok_or("no BIN chunk")?;
                Bytes::File(file.try_clone()?, at, len)
            }
            Buffer::Uri(uri) => {
                if let Some(k) = uri.strip_prefix("tridi-data:").and_then(|k| k.parse::<usize>().ok()) {
                    let (at, len) = uris.get(k).copied().flatten().ok_or("a data URI that isn't base64")?;
                    Bytes::Base64(file.try_clone()?, at, len)
                } else {
                    let f = folder.open_file(Path::new(uri))?;
                    let len = f.metadata()?.len();
                    Bytes::File(f, 0, len)
                }
            }
        });
    }
    let placed = placed(&doc)?;
    // each primitive's vertices, placed and colored, then its triangles, each
    // vertex numbered among all of the model's
    let mut weld = Weld::new(Some(triangles));
    for p in &placed {
        vertices(&buffers, p, &mut weld)?;
        offer(&buffers, p, &mut weld)?;
    }
    let mesh = weld.finish();
    if mesh.faces.is_empty() {
        return Err("no triangle".into());
    }
    let colored = placed.iter().any(|p| {
        color(p.prim.material().pbr_metallic_roughness().base_color_factor()).is_some() || p.prim.get(&Semantic::Colors(0)).is_some()
    });
    Ok(TriMesh {
        positions: Positions::F32(mesh.positions.into_iter().map(Vec3::from).collect()),
        indices: Indices::U32(mesh.faces.into_flattened()),
        colors: colored.then(|| mesh.attrs.into_iter().map(Srgba::from).collect()),
        ..Default::default()
    })
}

/// A base color other than white, as the vertex color it gives.
fn color(factor: [f32; 4]) -> Option<[f32; 4]> {
    factor.iter().any(|v| (v - 1.0).abs() > f32::EPSILON).then_some(factor)
}

/// Where the JSON chunk and the BIN chunk (if any) of a GLB lie: offset
/// and length in the file.
fn glb_chunks(file: &File) -> Result<(Span, Option<Span>), Error> {
    let word = |at: u64| -> Result<u32, Error> {
        let mut b = [0; 4];
        file.read_exact_at(&mut b, at)?;
        Ok(u32::from_le_bytes(b))
    };
    if word(0)? != GLB {
        return Err("not a GLB".into());
    }
    let (json_len, json_type) = (u64::from(word(12)?), word(16)?);
    if json_type != JSON {
        return Err("GLB without a JSON chunk first".into());
    }
    let bin_at = 20 + json_len;
    let bin = match (word(bin_at), word(bin_at + 4)) {
        (Ok(len), Ok(BIN)) => Some((bin_at + 8, u64::from(len))),
        _ => None,
    };
    Ok(((20, json_len), bin))
}

/// Every triangle primitive of the scene (the default one, else every one)
/// with its node's matrix, numbered.
fn placed(doc: &Gltf) -> Result<Vec<Placed<'_>>, Error> {
    let roots: Vec<Node> = match doc.default_scene() {
        Some(s) => s.nodes().collect(),
        None => doc.scenes().flat_map(|s| s.nodes()).collect(),
    };
    let mut todo: Vec<(Node, Mat4)> = roots.into_iter().map(|n| (n, Mat4::from_scale(1.0))).collect();
    let (mut out, mut base) = (vec![], 0_u32);
    // a node met twice (a hostile loop) is drawn twice, not forever: the
    // walk is bounded by the nodes there are, each with its parent
    let mut left = doc.nodes().count().saturating_mul(doc.nodes().count().max(1));
    while let Some((node, parent)) = todo.pop() {
        left = left.checked_sub(1).ok_or("a node loop")?;
        let matrix = parent * Mat4::from(node.transform().matrix());
        for prim in node.mesh().iter().flat_map(gltf::Mesh::primitives) {
            let Some(pos) = prim.get(&Semantic::Positions).filter(|_| prim.mode() == Mode::Triangles) else {
                continue;
            };
            let vertices = u32::try_from(pos.count()).map_err(|_err| "too many vertices")?;
            out.push(Placed {
                prim,
                matrix,
                base,
                vertices,
            });
            base = base.checked_add(vertices).ok_or("too many vertices")?;
        }
        todo.extend(node.children().map(|c| (c, matrix)));
    }
    Ok(out)
}

/// Offers `p`'s triangles to `weld`: its indices three at a time, or its
/// vertices in threes.
fn offer(buffers: &[Bytes], p: &Placed, weld: &mut Weld<[f32; 4]>) -> Result<(), Error> {
    let mut t = [0; 3];
    let mut k = 0;
    let mut add = |i: u32| -> Result<(), Error> {
        if i >= p.vertices {
            return Err("an index past the vertices".into());
        }
        if let Some(slot) = t.get_mut(k) {
            *slot = p.base + i;
        }
        k += 1;
        if k == 3 {
            weld.triangle(t, ())?;
            k = 0;
        }
        Ok(())
    };
    match p.prim.indices() {
        Some(acc) => {
            let mut el = Elements::of(buffers, &acc)?;
            let kind = acc.data_type();
            while let Some(b) = el.next()? {
                add(index(kind, b).ok_or("indices that aren't unsigned integers")?)?;
            }
        }
        None => {
            for i in 0..p.vertices - p.vertices % 3 {
                add(i)?;
            }
        }
    }
    Ok(())
}

/// Offers the vertices of `placed` to `weld`, placed by its matrix, each in
/// its base color times its vertex color.
fn vertices(buffers: &[Bytes], placed: &Placed, weld: &mut Weld<[f32; 4]>) -> Result<(), Error> {
    let pos = placed.prim.get(&Semantic::Positions).ok_or("no positions")?;
    let mut pos_el = Elements::of(buffers, &pos)?;
    let col = placed.prim.get(&Semantic::Colors(0));
    let mut col_el = col.as_ref().map(|acc| Elements::of(buffers, acc)).transpose()?;
    let factor = placed.prim.material().pbr_metallic_roughness().base_color_factor();
    for _ in 0..placed.vertices {
        let xyz = values(&pos, pos_el.next()?.ok_or("truncated positions")?);
        let rgba = match (&mut col_el, &col) {
            (Some(el), Some(acc)) => Some(values(acc, el.next()?.ok_or("truncated colors")?)),
            _ => None,
        };
        let [x, y, z, ..] = xyz[..] else {
            return Err("positions that aren't three numbers".into());
        };
        let p = (placed.matrix * Vec4::new(x, y, z, 1.0)).truncate();
        // the base color times the vertex color (alpha 1 if it has none)
        let mut px = factor;
        for (v, own) in px.iter_mut().zip(rgba.into_iter().flatten()) {
            *v *= own;
        }
        weld.vertex(p.into(), px);
    }
    Ok(())
}

/// An index of `kind` from its bytes; None if `kind` isn't an unsigned
/// integer type.
fn index(kind: DataType, b: &[u8]) -> Option<u32> {
    Some(match kind {
        DataType::U8 => u32::from(*b.first()?),
        DataType::U16 => u32::from(u16::from_le_bytes(b.get(..2)?.try_into().ok()?)),
        DataType::U32 => u32::from_le_bytes(b.get(..4)?.try_into().ok()?),
        DataType::I8 | DataType::I16 | DataType::F32 => return None,
    })
}

/// An element's components as numbers: a float as it is, an integer as
/// glTF says (0..1 or -1..1 when normalized).
fn values(acc: &gltf::Accessor, b: &[u8]) -> Vec<f32> {
    let norm = acc.normalized();
    let size = acc.data_type().size();
    b.chunks_exact(size)
        .map(|c| {
            #[expect(clippy::as_conversions, clippy::cast_precision_loss, reason = "a coordinate or a color")]
            let v = match acc.data_type() {
                DataType::F32 => f32::from_le_bytes(c.try_into().unwrap_or_default()),
                DataType::U8 => f32::from(c.first().copied().unwrap_or(0)) / if norm { 255.0 } else { 1.0 },
                DataType::I8 => (f32::from(i8::from_le_bytes(c.try_into().unwrap_or_default())) / if norm { 127.0 } else { 1.0 }).max(-1.0),
                DataType::U16 => f32::from(u16::from_le_bytes(c.try_into().unwrap_or_default())) / if norm { 65535.0 } else { 1.0 },
                DataType::I16 => {
                    (f32::from(i16::from_le_bytes(c.try_into().unwrap_or_default())) / if norm { 32767.0 } else { 1.0 }).max(-1.0)
                }
                DataType::U32 => u32::from_le_bytes(c.try_into().unwrap_or_default()) as f32,
            };
            v
        })
        .take(match acc.dimensions() {
            Dimensions::Scalar => 1,
            Dimensions::Vec2 => 2,
            Dimensions::Vec3 => 3,
            Dimensions::Vec4 | Dimensions::Mat2 | Dimensions::Mat3 | Dimensions::Mat4 => 4,
        })
        .collect()
}

// }}}

// ========================================== Buffers ========================================== {{{

/// Where bytes lie in a file: offset, length.
type Span = (u64, u64);

/// Where a buffer's bytes lie: in a file from an offset, as they are or as
/// base64 text; with its length there (bytes, or base64 characters).
enum Bytes {
    File(File, u64, u64),
    Base64(File, u64, u64),
}

impl Bytes {
    /// The decoded bytes from `from` on.
    fn read_from(&self, from: u64) -> io::Result<Box<dyn Read + '_>> {
        Ok(match self {
            Self::File(f, at, len) => Box::new(BufReader::with_capacity(
                BUFFER,
                At {
                    file: f,
                    pos: at + from,
                    end: at + len,
                },
            )),
            Self::Base64(f, at, len) => {
                // 4 characters a 3-byte group: from `from`'s group, its
                // bytes before `from` dropped
                let text = BufReader::with_capacity(
                    BUFFER,
                    At {
                        file: f,
                        pos: at + from.div_euclid(3) * 4,
                        end: at + len,
                    },
                );
                let mut r = Base64 {
                    text,
                    out: [0; 3],
                    have: 0,
                    used: 0,
                };
                io::copy(&mut (&mut r).take(from.rem_euclid(3)), &mut io::sink())?;
                Box::new(r)
            }
        })
    }
}

/// A file read from `pos` up to `end`, by offset: no shared file position.
struct At<'a> {
    file: &'a File,
    pos: u64,
    end: u64,
}

impl Read for At<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = usize::try_from(self.end.saturating_sub(self.pos)).unwrap_or(usize::MAX);
        let buf = buf.get_mut(..left.min(buf.len())).unwrap_or_default();
        let n = self.file.read_at(buf, self.pos)?;
        self.pos += u64::try_from(n).unwrap_or(0);
        Ok(n)
    }
}

/// Base64 text decoded as it is read, 4 characters to 3 bytes.
struct Base64<R> {
    text: R,
    out: [u8; 3],
    have: usize,
    used: usize,
}

impl<R: BufRead> Read for Base64<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.used == self.have {
            let mut quad = [0; 4];
            let got = read_up_to(&mut self.text, &mut quad)?;
            if got == 0 {
                return Ok(0);
            }
            let mut bits = 0_u32;
            let mut n = 0_u32;
            for &c in quad.get(..got).unwrap_or_default() {
                let v = match c {
                    b'A'..=b'Z' => c - b'A',
                    b'a'..=b'z' => c - b'a' + 26,
                    b'0'..=b'9' => c - b'0' + 52,
                    b'+' | b'-' => 62,
                    b'/' | b'_' => 63,
                    b'=' => break,
                    _ => return Err(io::Error::new(ErrorKind::InvalidData, "not base64")),
                };
                bits = bits << 6 | u32::from(v);
                n += 1;
            }
            bits <<= 6 * (4 - n);
            let [_, a, b, c] = bits.to_be_bytes();
            self.out = [a, b, c];
            // 6 bits a character: 2 make a byte, 3 two, 4 three
            self.have = usize::try_from(n.saturating_sub(1)).unwrap_or(0);
            self.used = 0;
        }
        let n = (self.have - self.used).min(buf.len());
        buf.get_mut(..n)
            .unwrap_or_default()
            .copy_from_slice(self.out.get(self.used..self.used + n).unwrap_or_default());
        self.used += n;
        Ok(n)
    }
}

/// Fills `buf` from `r` as far as `r` goes; how many bytes.
fn read_up_to(r: &mut dyn Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut got = 0;
    while got < buf.len() {
        match r.read(buf.get_mut(got..).unwrap_or_default())? {
            0 => break,
            n => got += n,
        }
    }
    Ok(got)
}

/// An accessor's elements, one at a time, from where its view puts them.
struct Elements<'a> {
    r: Box<dyn Read + 'a>,
    elem: Vec<u8>,
    gap: u64,
    left: usize,
}

impl<'a> Elements<'a> {
    fn of(buffers: &'a [Bytes], acc: &gltf::Accessor) -> Result<Self, Error> {
        let view = acc.view().ok_or("an accessor without a view (sparse)")?;
        let size = acc.size();
        let stride = view.stride().unwrap_or(size).max(size);
        let count = acc.count();
        let start = view.offset() + acc.offset();
        let span = count.checked_sub(1).map_or(Some(0), |c| c.checked_mul(stride)?.checked_add(size));
        let end = span.and_then(|s| start.checked_add(s)).ok_or("an accessor too long")?;
        if end > view.offset() + view.length() || end > view.buffer().length() {
            return Err("an accessor past its buffer".into());
        }
        let bytes = buffers.get(view.buffer().index()).ok_or("no such buffer")?;
        Ok(Self {
            r: bytes.read_from(u64::try_from(start).unwrap_or(u64::MAX))?,
            elem: vec![0; size],
            gap: u64::try_from(stride - size).unwrap_or(0),
            left: count,
        })
    }

    /// The next element's bytes; None after the last.
    fn next(&mut self) -> Result<Option<&[u8]>, Error> {
        if self.left == 0 {
            return Ok(None);
        }
        self.left -= 1;
        self.r.read_exact(&mut self.elem)?;
        if self.left > 0 && self.gap > 0 {
            io::copy(&mut (&mut self.r).take(self.gap), &mut io::sink())?;
        }
        Ok(Some(&self.elem))
    }
}

/// The JSON at `at`, `len` bytes of `file`, with each data URI's text
/// replaced by `tridi-data:K`, and where the K-th one's base64 lies (None if
/// it isn't base64). Read once, a buffer at a time: the URIs are never held.
fn without_data_uris(file: &File, at: u64, len: u64) -> Result<(String, Vec<Option<Span>>), Error> {
    let mut r = BufReader::with_capacity(
        BUFFER,
        At {
            file,
            pos: at,
            end: at + len,
        },
    );
    let (mut out, mut uris) = (Vec::new(), vec![]);
    let mut pos = at;
    let mut state = State::Out;
    // a data URI's media type, up to its comma
    let mut media = Vec::new();
    loop {
        let buf = r.fill_buf()?;
        if buf.is_empty() {
            break;
        }
        let n = buf.len();
        for &c in buf {
            state = match (state, c) {
                (State::Out, b'"') => {
                    out.push(c);
                    State::Head(0)
                }
                (State::Out, _) => {
                    out.push(c);
                    State::Out
                }
                // the first characters of a string: is it `data:`?
                (State::Head(k), _) if b"data:".get(k) == Some(&c) => {
                    media.clear();
                    if k + 1 == 5 { State::Media } else { State::Head(k + 1) }
                }
                (State::Head(k), _) => {
                    out.extend(b"data:".get(..k).unwrap_or_default());
                    string(&mut out, c)
                }
                (State::In, _) => string(&mut out, c),
                (State::Escape, _) => {
                    out.push(c);
                    State::In
                }
                (State::Media, b',') => State::Data(media.ends_with(b";base64"), pos + 1),
                (State::Media, b'"') => return Err("a data URI without data".into()),
                (State::Media, _) => {
                    if media.len() < 256 {
                        media.push(c);
                    }
                    State::Media
                }
                (State::Data(b64, start), b'"') => {
                    out.extend(format!("tridi-data:{}\"", uris.len()).bytes());
                    uris.push(b64.then_some((start, pos - start)));
                    State::Out
                }
                (State::Data(_, start), b'\\') => State::Data(false, start),
                (s @ State::Data(..), _) => s,
            };
            pos += 1;
        }
        r.consume(n);
    }
    let text = String::from_utf8(out).map_err(|_err| "a JSON that isn't UTF-8")?;
    Ok((text, uris))
}

/// Where `without_data_uris` is in the JSON.
#[derive(Clone, Copy)]
enum State {
    Out,
    /// in a string, after its first k characters, which are `data:`'s
    Head(usize),
    In,
    Escape,
    /// in a data URI's media type
    Media,
    /// in a data URI's data, from that offset; whether it's base64
    Data(bool, u64),
}

/// `c` in a string that isn't a data URI.
fn string(out: &mut Vec<u8>, c: u8) -> State {
    out.push(c);
    match c {
        b'\\' => State::Escape,
        b'"' => State::Out,
        _ => State::In,
    }
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::tests_support::{folder, whole};
    use std::{fmt::Write as _, fs};
    use three_d::CpuModel;
    use three_d_asset::Geometry;

    /// Each triangle of `m` as its three corners, placed, rounded to 1/1000,
    /// sorted: what two reads of one model must agree on.
    fn corners(m: &CpuModel) -> Vec<[[i64; 3]; 3]> {
        #[expect(clippy::as_conversions, clippy::cast_possible_truncation, reason = "rounded")]
        let round = |p: [f32; 3]| p.map(|v| (v * 1000.0).round() as i64);
        let mut out: Vec<[[i64; 3]; 3]> = placed(m)
            .into_iter()
            .map(|t| {
                let mut tri = t.map(round);
                tri.sort_unstable();
                tri
            })
            .collect();
        out.sort_unstable();
        out
    }

    /// Each triangle of `m` as its three corners, placed, in its order.
    fn placed(m: &CpuModel) -> Vec<[[f32; 3]; 3]> {
        let mut out = vec![];
        for g in &m.geometries {
            let Geometry::Triangles(t) = &g.geometry else { continue };
            let pos = t.positions.to_f32();
            let at = |i: usize| {
                let p = (g.transformation * pos[i].extend(1.0)).truncate();
                [p.x, p.y, p.z]
            };
            t.for_each_triangle(|a, b, c| out.push([at(a), at(b), at(c)]));
        }
        out
    }

    /// The vector area of `m`'s triangles: the sum of their cross products,
    /// halved. Its length is the area of a flat model, its direction where
    /// the model faces.
    fn facing(m: &CpuModel) -> [f64; 3] {
        let mut sum = [0.0; 3];
        for [a, b, c] in placed(m) {
            let (u, v) = ([0, 1, 2].map(|k| f64::from(b[k] - a[k])), [0, 1, 2].map(|k| f64::from(c[k] - a[k])));
            let cross = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
            for (s, x) in sum.iter_mut().zip(cross) {
                *s += x / 2.0;
            }
        }
        sum
    }

    /// A strip of `n` triangles along x, 50 high, as positions and u16
    /// indices.
    fn strip(n: u16) -> (Vec<u8>, Vec<u8>) {
        let mut pos = vec![];
        for x in 0..=n {
            for y in [0_u16, 50] {
                pos.extend([f32::from(x), f32::from(y), 0.0].iter().flat_map(|v| v.to_le_bytes()));
            }
        }
        let mut idx = vec![];
        for x in 0..n {
            let [a, b] = [2 * x, 2 * x + 2];
            idx.extend([a, b, b + 1].iter().flat_map(|i| i.to_le_bytes()));
        }
        (pos, idx)
    }

    /// A glTF of `strip`, its node turned 90 degrees about x, its buffer
    /// named `uri` (None: a GLB's BIN chunk). The views start 4 bytes in:
    /// not on a 3-byte group of base64.
    fn json(n: u16, uri: Option<&str>, len: usize) -> String {
        let pos_len = (usize::from(n) + 1) * 2 * 12;
        let uri = uri.map_or(String::new(), |u| format!(r#","uri":"{u}""#));
        format!(
            r#"{{"asset":{{"version":"2.0"}},"buffers":[{{"byteLength":{len}{uri}}}],
            "bufferViews":[{{"buffer":0,"byteOffset":4,"byteLength":{pos_len}}},{{"buffer":0,"byteOffset":{},"byteLength":{}}}],
            "accessors":[{{"bufferView":0,"componentType":5126,"count":{},"type":"VEC3","min":[0,0,0],"max":[{n},50,0]}},
            {{"bufferView":1,"componentType":5123,"count":{},"type":"SCALAR"}}],
            "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"indices":1}}]}}],
            "nodes":[{{"mesh":0,"rotation":[0.7071068,0,0,0.7071068]}}],"scenes":[{{"nodes":[0]}}],"scene":0}}"#,
            pos_len + 4,
            usize::from(n) * 6,
            (usize::from(n) + 1) * 2,
            usize::from(n) * 3
        )
    }

    /// A GLB of `json` and, if given, a BIN chunk.
    fn glb(json: &str, bin: Option<&[u8]>) -> Vec<u8> {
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
    fn base64(b: &[u8]) -> String {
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

    // a streamed read of each kind of model gives what the whole read gives
    // when the budget keeps all, and welded triangles of its own vertices,
    // facing as they did, when it doesn't
    #[test]
    fn a_streamed_model_is_the_model_or_welded() {
        let dir = folder("streamed");
        let n = 500;
        let (pos, idx) = strip(n);
        let blob = [vec![0; 4], pos, idx].concat();
        fs::write(dir.join("m.bin"), &blob).unwrap();
        fs::write(dir.join("m.gltf"), json(n, Some("m.bin"), blob.len())).unwrap();
        fs::write(dir.join("bin.glb"), glb(&json(n, None, blob.len()), Some(&blob))).unwrap();
        let uri = format!("data:application/octet-stream;base64,{}", base64(&blob));
        fs::write(dir.join("o3d.glb"), glb(&json(n, Some(&uri), blob.len()), None)).unwrap();
        let mut obj = "mtllib m.mtl\nusemtl red\n".to_owned();
        for x in 0..=n {
            writeln!(obj, "v {x} 0 0\nv {x} 50 0").unwrap();
        }
        for x in 1..=u32::from(n) {
            writeln!(obj, "f {} {} {}", 2 * x - 1, 2 * x + 1, 2 * x + 2).unwrap();
        }
        fs::write(dir.join("m.obj"), obj).unwrap();
        fs::write(dir.join("m.mtl"), "newmtl red\nNs 10\nKa 0 0 0\nKd 1 0 0\nKs 0 0 0\nd 1\nillum 2\n").unwrap();
        for file in ["m.gltf", "bin.glb", "o3d.glb", "m.obj"] {
            let path = dir.join(file);
            let ext = path.extension().unwrap().to_str().unwrap();
            let all = load(&path, ext, usize::MAX).unwrap();
            assert_eq!(corners(&all), corners(&whole(&path)), "{file}");
            let sample = load(&path, ext, 50).unwrap();
            let kept = corners(&sample);
            assert!(!kept.is_empty() && kept.len() <= 50, "{file}: {} triangles", kept.len());
            let every: Vec<[i64; 3]> = corners(&all).into_iter().flatten().collect();
            assert!(
                kept.iter().flatten().all(|p| every.contains(p)),
                "{file}: a corner that isn't the model's"
            );
            // the strip lies in x-z, facing -y: so does what is drawn of it
            let (welded, model) = (facing(&sample), facing(&all));
            let dot = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
            let ratio = dot(welded, model) / dot(model, model);
            assert!(ratio > 0.5 && ratio < 1.5, "{file}: {ratio} of the model's area, facing its way");
            if file == "m.obj" {
                // each corner drawn in the material's color
                let mut red = true;
                for t in sample.geometries.iter().filter_map(|g| match &g.geometry {
                    Geometry::Triangles(t) => Some(t),
                    Geometry::Points(_) => None,
                }) {
                    let colors = t.colors.clone().unwrap_or_default();
                    t.for_each_triangle(|a, b, c| red &= [a, b, c].iter().all(|&i| colors.get(i) == Some(&Srgba::new(255, 0, 0, 255))));
                }
                assert!(red, "{file}: the material's color");
            }
        }
        fs::remove_dir_all(dir).unwrap();
    }
}

// }}}
