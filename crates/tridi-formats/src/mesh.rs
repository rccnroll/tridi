//! STL and OBJ meshes, read as a stream: whole, or about a budget of their
//! triangles for a thumbnail, in memory set by that budget, not by the file.
//! For tridi's own use: what three-d-asset reads whole, these read in one
//! pass (STL) or two (OBJ, whose faces name vertices read before them).
//!
//! A sample is uniform over the triangles (`sample.rs`), not weighed by
//! their size: past the budget, at a thumbnail's scale, a triangle is a
//! speck, and the many left out are as many specks.

// ========================================== Imports ========================================== {{{

use std::{
    io::{BufRead, BufReader, SeekFrom},
    path::Path,
};

use crate::{
    FormatError, FormatResult, Lines, ReadError, Source, Triangles, open_file,
    sample::{Reservoir, Slot, wanted},
};

// }}}

// ========================================= Constants ========================================= {{{

const BUFFER: usize = 1 << 16;

/// A binary STL: an 80-byte header, a u32 count, then 50 bytes a facet.
const STL_HEAD: u64 = 84;
const STL_FACET: u64 = 50;

// }}}

// ============================================ STL ============================================ {{{

/// An STL's facets, each its own three corners: the format shares no
/// vertex, and its shading is a facet's, flat.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct Stl {
    /// three corners a facet
    pub positions: Vec<[f32; 3]>,
    /// how many facets the file has when `positions` is a sample of them
    pub sampled_from: Option<usize>,
}

/// The STL at `path`, binary or ascii, about `triangles` of its facets
/// (None: all). Binary when its size is the one its count gives, or when it
/// doesn't start with `solid` (some binary headers do).
pub fn load_stl(path: &Path, triangles: Option<usize>) -> FormatResult<Stl> {
    let f = open_file(path).map_err(FormatError::Io)?;
    let len = f.metadata().map_err(FormatError::Io)?.len();
    let mut r = BufReader::with_capacity(BUFFER, f);
    read_stl(&mut r, len, triangles).map_err(|e| e.of("STL"))
}

/// The reader proper, on a stream of `len` bytes.
pub(crate) fn read_stl(r: &mut dyn Source, len: u64, triangles: Option<usize>) -> Result<Stl, ReadError> {
    let mut head = [0; 84];
    let got = r.read(&mut head)?;
    let count = head.get(80..84).and_then(|b| b.try_into().ok()).map_or(0, u32::from_le_bytes);
    let binary = len == STL_HEAD + STL_FACET * u64::from(count);
    r.seek(SeekFrom::Start(0))?;
    let reservoir = Reservoir::new(triangles);
    let mut kept: Vec<[[f32; 3]; 3]> = vec![];
    let facets = if binary || !head.get(..got).unwrap_or_default().starts_with(b"solid") {
        binary_facets(r, count, reservoir, &mut kept)?
    } else {
        ascii_facets(r, reservoir, &mut kept)?
    };
    if kept.is_empty() {
        return Err("no facet".into());
    }
    Ok(Stl {
        positions: kept.into_flattened(),
        sampled_from: reservoir.of(facets),
    })
}

/// `count` binary facets, those `reservoir` keeps put in `kept`; how many.
fn binary_facets(r: &mut dyn Source, count: u32, reservoir: Reservoir, kept: &mut Vec<[[f32; 3]; 3]>) -> Result<usize, ReadError> {
    r.seek(SeekFrom::Start(STL_HEAD))?;
    let n = usize::try_from(count).map_err(|_err| "bad facet count")?;
    let mut rec = [0; 50];
    for i in 0..n {
        r.read_exact(&mut rec)?;
        let Some(slot) = reservoir.slot(i, kept.len()) else {
            continue;
        };
        // the facet's normal (12 bytes) is left: it is the corners' anyway,
        // or zero, as many writers leave it
        let corner = |c: usize| -> [f32; 3] {
            [0, 1, 2].map(|k| {
                let at = 12 + 12 * c + 4 * k;
                rec.get(at..at + 4)
                    .and_then(|b| b.try_into().ok())
                    .map_or(f32::NAN, f32::from_le_bytes)
            })
        };
        slot.put(kept, [corner(0), corner(1), corner(2)]);
    }
    Ok(n)
}

/// The ascii facets (`facet` ... three `vertex x y z` ... `endfacet`),
/// those `reservoir` keeps put in `kept`; how many there were.
fn ascii_facets(r: &mut dyn BufRead, reservoir: Reservoir, kept: &mut Vec<[[f32; 3]; 3]>) -> Result<usize, ReadError> {
    let mut lines = Lines::new(r, 0);
    let (mut facets, mut slot, mut corners) = (0, None, Vec::with_capacity(3));
    while let Some(line) = lines.next_line()? {
        let mut words = line.split_whitespace();
        match words.next() {
            Some("facet") => {
                slot = reservoir.slot(facets, kept.len());
                facets += 1;
                corners.clear();
            }
            Some("vertex") if slot.is_some() => {
                let mut num = || words.next().and_then(|w| w.parse::<f32>().ok()).ok_or("bad STL vertex");
                corners.push([num()?, num()?, num()?]);
            }
            Some("endfacet") => {
                if let (Some(s), [a, b, c]) = (slot.take(), corners.as_slice()) {
                    s.put(kept, [*a, *b, *c]);
                }
            }
            _ => {}
        }
    }
    Ok(facets)
}

// }}}

// ============================================ OBJ ============================================ {{{

/// An OBJ's triangles (polygons fan-triangulated), its vertices those they
/// use, and the material each was drawn with.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct Obj {
    pub positions: Vec<[f32; 3]>,
    /// the `v` lines' colors (`v x y z r g b`, 0..1), when every one has them
    pub colors: Option<Vec<[f32; 3]>>,
    /// three indices into `positions` a triangle
    pub faces: Vec<u32>,
    /// each triangle's material, an index into `materials`; None before
    /// the first `usemtl`
    pub material: Vec<Option<u32>>,
    /// the names `usemtl` gave, in order of first use
    pub materials: Vec<String>,
    /// the `mtllib` files, as written
    pub libraries: Vec<String>,
    /// how many triangles the file has when `faces` is a sample of them
    pub sampled_from: Option<usize>,
}

/// The OBJ at `path`, about `triangles` of its triangles (None: all), in
/// two passes: the faces, then the vertices the kept ones use.
pub fn load_obj(path: &Path, triangles: Option<usize>) -> FormatResult<Obj> {
    let f = open_file(path).map_err(FormatError::Io)?;
    let mut r = BufReader::with_capacity(BUFFER, f);
    read_obj(&mut r, triangles).map_err(|e| e.of("OBJ"))
}

/// The reader proper.
pub(crate) fn read_obj(r: &mut dyn Source, triangles: Option<usize>) -> Result<Obj, ReadError> {
    let mut obj = Obj::default();
    let mut tris: Triangles<Option<u32>> = Triangles::new(triangles);
    // pass 1: the faces, and how many vertices came before each
    let mut lines = Lines::new(r, 0);
    let (mut vertices, mut material, mut idx) = (0_u32, None, vec![]);
    while let Some(line) = lines.next_line()? {
        let mut words = line.split_whitespace();
        match words.next() {
            Some("v") => vertices = vertices.checked_add(1).ok_or("too many vertices")?,
            Some("f") => {
                idx.clear();
                for w in words {
                    idx.push(vertex(w, vertices)?);
                }
                tris.polygon(&idx, material);
            }
            Some("usemtl") => {
                let name = words.next().unwrap_or("").to_owned();
                let at = obj.materials.iter().position(|m| *m == name).unwrap_or(obj.materials.len());
                if at == obj.materials.len() {
                    obj.materials.push(name);
                }
                material = u32::try_from(at).ok();
            }
            Some("mtllib") => obj.libraries.extend(words.map(str::to_owned)),
            _ => {}
        }
    }
    if tris.is_empty() {
        return Err("no face".into());
    }
    // pass 2: the vertices the kept faces use, every one if none was left out
    let needed = tris.needed();
    if needed.as_ref().and_then(|v| v.last()).is_some_and(|&k| k >= vertices) {
        return Err("OBJ face index out of range".into());
    }
    r.seek(SeekFrom::Start(0))?;
    obj_vertices(r, needed.as_deref(), &mut obj)?;
    let total = u32::try_from(obj.positions.len()).unwrap_or(u32::MAX);
    obj.sampled_from = tris.sampled_from();
    for (t, m) in tris.into_kept(needed.as_deref()) {
        if t.iter().any(|&k| k >= total) {
            return Err("OBJ face index out of range".into());
        }
        obj.faces.extend(t);
        obj.material.push(m);
    }
    Ok(obj)
}

/// The `v` lines `needed` names (all when None) into `obj`, with their
/// colors while each has one.
fn obj_vertices(r: &mut dyn BufRead, needed: Option<&[u32]>, obj: &mut Obj) -> Result<(), ReadError> {
    let mut wants = wanted(needed);
    let mut lines = Lines::new(r, 0);
    let (mut row, mut colors) = (0, Some(vec![]));
    while let Some(line) = lines.next_line()? {
        let mut words = line.split_whitespace();
        if words.next() != Some("v") {
            continue;
        }
        row += 1;
        if !wants(row - 1) {
            continue;
        }
        let nums: Vec<f32> = words.map_while(|w| w.parse().ok()).collect();
        let [x, y, z, ref rgb @ ..] = *nums.as_slice() else {
            return Err("OBJ vertex with fewer than 3 numbers".into());
        };
        Slot::Push.put(&mut obj.positions, [x, y, z]);
        colors = colors.and_then(|mut c: Vec<[f32; 3]>| {
            c.push(rgb.get(..3)?.try_into().ok()?);
            Some(c)
        });
    }
    obj.colors = colors.filter(|c| c.len() == obj.positions.len());
    Ok(())
}

/// The vertex a face's word names (`v`, `v/t`, `v/t/n`, `v//n`), counted
/// from 0; a negative one counts back from `before`, the vertices so far.
fn vertex(word: &str, before: u32) -> Result<u32, ReadError> {
    let v: i64 = word.split('/').next().unwrap_or("").parse().map_err(|_err| "bad OBJ face")?;
    let i = if v < 0 { i64::from(before) + v } else { v - 1 };
    u32::try_from(i).map_err(|_err| "OBJ face index out of range".into())
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fmt::Write as _, io::Cursor};

    /// A strip of `n` triangles along x: triangle `i` has corners at x = i,
    /// i + 1 and i + 1, as binary STL, ascii STL and OBJ (quads, so fans).
    #[expect(clippy::integer_division, reason = "two triangles a quad")]
    fn strip(n: u16) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let tri = |i: u16| [[i, 0], [i + 1, 0], [i + 1, 1]].map(|[x, y]| [f32::from(x), f32::from(y), 0.0]);
        let mut bin = vec![0; 80];
        bin.extend(u32::from(n).to_le_bytes());
        let mut ascii = "solid s\n".to_owned();
        for i in 0..n {
            bin.extend([0; 12]);
            bin.extend(tri(i).iter().flatten().flat_map(|v| v.to_le_bytes()));
            bin.extend([0; 2]);
            ascii += "facet normal 0 0 1\nouter loop\n";
            for [x, y, z] in tri(i) {
                writeln!(ascii, "vertex {x} {y} {z}").unwrap();
            }
            ascii += "endloop\nendfacet\n";
        }
        // two vertices a column, a quad (two triangles) a cell
        let mut obj = String::new();
        for x in 0..=n / 2 {
            writeln!(obj, "v {x} 0 0\nv {x} 1 0").unwrap();
        }
        for c in 1..=u32::from(n / 2) {
            // 1-based, the second quad's corners counted back from the end
            writeln!(obj, "f {}/1/1 {}//1 {} {}", 2 * c - 1, 2 * c + 1, 2 * c + 2, 2 * c).unwrap();
        }
        (bin, ascii.into_bytes(), obj.into_bytes())
    }

    #[test]
    #[expect(clippy::float_cmp, reason = "small whole numbers: exact in f32")]
    fn an_stl_is_read_whole_or_sampled() {
        let (bin, ascii, _) = strip(1000);
        for (name, file) in [("binary", bin), ("ascii", ascii)] {
            let len = u64::try_from(file.len()).unwrap();
            let read = |t| read_stl(&mut Cursor::new(&file), len, t).unwrap();
            let whole = read(None);
            assert_eq!((whole.positions.len(), whole.sampled_from), (3000, None), "{name}");
            assert_eq!(whole.positions[3], [1.0, 0.0, 0.0], "{name}");
            let sample = read(Some(100));
            assert_eq!((sample.positions.len(), sample.sampled_from), (300, Some(1000)), "{name}");
            // each kept facet is one of the file's, its corners together
            for [a, b, c] in sample.positions.as_chunks::<3>().0 {
                assert!(a[0] + 1.0 == b[0] && b[0] == c[0] && c[1] == 1.0, "{name}: {a:?} {b:?} {c:?}");
            }
        }
    }

    #[test]
    #[expect(clippy::float_cmp, reason = "small whole numbers: exact in f32")]
    fn an_obj_sample_keeps_whole_triangles_and_their_vertices() {
        let (_, _, obj) = strip(1000);
        let read = |t| read_obj(&mut Cursor::new(&obj), t).unwrap();
        let whole = read(None);
        assert_eq!((whole.faces.len(), whole.positions.len(), whole.sampled_from), (3000, 1002, None));
        let sample = read(Some(100));
        assert_eq!((sample.faces.len(), sample.sampled_from), (300, Some(1000)));
        assert!(sample.positions.len() <= 300, "{} vertices kept", sample.positions.len());
        // a triangle of a quad: two corners at one x, one at the next
        for t in sample.faces.as_chunks::<3>().0 {
            let mut xs = t.map(|i| sample.positions[usize::try_from(i).unwrap()][0]);
            xs.sort_by(f32::total_cmp);
            assert!(xs[2] - xs[0] == 1.0 && (xs[1] == xs[0] || xs[1] == xs[2]), "{xs:?}");
        }
        assert!(read_obj(&mut Cursor::new(b"v 0 0 0\nf 1 2 3\n"), Some(1)).is_err(), "out of range");
    }
}

// }}}
