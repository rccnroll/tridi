//! STL and OBJ meshes, read as a stream in one pass: whole, or past a
//! budget of triangles welded onto a grid (`weld.rs`) for a thumbnail, in
//! memory set by that budget (and 4 bytes per OBJ vertex), not by the file.
//! For tridi's own use: what three-d-asset reads whole, these stream.

// ========================================== Imports ========================================== {{{

use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Cursor, SeekFrom},
    path::Path,
};

use crate::{FormatError, FormatResult, Lines, ReadError, Source, Weld, open_file};

// }}}

// ========================================= Constants ========================================= {{{

const BUFFER: usize = 1 << 16;

/// A binary STL: an 80-byte header, a u32 count, then 50 bytes a facet.
const STL_HEAD: u64 = 84;
const STL_FACET: u64 = 50;

/// The most material names an OBJ's triangles are told apart by: a model
/// has tens, a few thousand at most. Past it a triangle has none (drawn in
/// the default color), and the names held stop growing with the file.
const MATERIALS: usize = 4096;

// }}}

// ============================================ STL ============================================ {{{

/// An STL's facets, each its own three corners: the format shares no
/// vertex, and its shading is a facet's, flat.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct Stl {
    /// three corners a facet
    pub positions: Vec<[f32; 3]>,
    /// how many facets the file has when `positions` were welded from them
    pub sampled_from: Option<usize>,
}

/// The STL at `path`, binary or ascii, about `triangles` of its facets
/// (None: all). Binary when its size is the one its count gives, or when it
/// doesn't start with `solid`; a `solid` file with no ascii facet is binary
/// too (some binary headers start so). A binary file gives the whole facets
/// it holds: its count's, or all of them when the count is 0 or past the
/// file's end (a writer that never went back to it, a file cut short).
pub fn load_stl(path: &Path, triangles: Option<usize>) -> FormatResult<Stl> {
    let f = open_file(path).map_err(FormatError::Io)?;
    let len = f.metadata().map_err(FormatError::Io)?.len();
    let mut r = BufReader::with_capacity(BUFFER, f);
    read_stl(&mut r, len, triangles).map_err(|e| e.of("STL"))
}

/// Like [`load_stl`], from a file's bytes: what the fuzz target calls.
pub fn parse_stl(raw: &[u8], triangles: Option<usize>) -> FormatResult<Stl> {
    let len = u64::try_from(raw.len()).unwrap_or(u64::MAX);
    read_stl(&mut Cursor::new(raw), len, triangles).map_err(|e| e.of("STL"))
}

/// The reader proper, on a stream of `len` bytes.
pub(crate) fn read_stl(r: &mut dyn Source, len: u64, triangles: Option<usize>) -> Result<Stl, ReadError> {
    let mut head = [0; 84];
    let got = read_up_to(r, &mut head)?;
    let count = head.get(80..84).and_then(|b| b.try_into().ok()).map_or(0, u32::from_le_bytes);
    let binary = len == STL_HEAD + STL_FACET * u64::from(count) || !head.get(..got).unwrap_or_default().starts_with(b"solid");
    let in_file = len.saturating_sub(STL_HEAD).div_euclid(STL_FACET);
    let facets = if count == 0 { in_file } else { in_file.min(u64::from(count)) };
    let pass = |r: &mut dyn Source, each: &mut dyn FnMut([[f32; 3]; 3])| {
        if !binary {
            r.seek(SeekFrom::Start(0))?;
            let mut any = false;
            let ascii = ascii_facets(r, &mut |f| {
                any = true;
                each(f);
            });
            if any || facets == 0 {
                return ascii;
            }
        }
        binary_facets(r, facets, each)
    };
    let mut kept: Vec<[[f32; 3]; 3]> = vec![];
    if triangles.is_none() {
        pass(r, &mut |f| kept.push(f))?;
        return stl(kept, None);
    }
    let mut weld: Weld = Weld::new(triangles);
    pass(r, &mut |f| weld.corners(f, ()))?;
    let mesh = weld.finish();
    let corner = |i: u32| {
        usize::try_from(i)
            .ok()
            .and_then(|i| mesh.positions.get(i))
            .copied()
            .unwrap_or_default()
    };
    kept.extend(mesh.faces.iter().map(|t| t.map(corner)));
    stl(kept, mesh.sampled_from)
}

/// The facets kept as an `Stl`, an error if there are none.
fn stl(kept: Vec<[[f32; 3]; 3]>, sampled_from: Option<usize>) -> Result<Stl, ReadError> {
    if kept.is_empty() {
        return Err("no facet".into());
    }
    Ok(Stl {
        positions: kept.into_flattened(),
        sampled_from,
    })
}

/// Fills `buf` from `r` as far as `r` goes; how many bytes.
fn read_up_to(r: &mut dyn Source, buf: &mut [u8]) -> Result<usize, ReadError> {
    let mut got = 0;
    while got < buf.len() {
        match r.read(buf.get_mut(got..).unwrap_or_default())? {
            0 => break,
            n => got += n,
        }
    }
    Ok(got)
}

/// `count` binary facets, each given to `each`.
fn binary_facets(r: &mut dyn Source, count: u64, each: &mut dyn FnMut([[f32; 3]; 3])) -> Result<(), ReadError> {
    r.seek(SeekFrom::Start(STL_HEAD))?;
    let mut rec = [0; 50];
    for _ in 0..count {
        r.read_exact(&mut rec)?;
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
        each([corner(0), corner(1), corner(2)]);
    }
    Ok(())
}

/// The ascii facets (`facet` ... three `vertex x y z` ... `endfacet`), each
/// given to `each`.
fn ascii_facets(r: &mut dyn BufRead, each: &mut dyn FnMut([[f32; 3]; 3])) -> Result<(), ReadError> {
    let mut lines = Lines::new(r, 0);
    let mut corners = Vec::with_capacity(3);
    while let Some(line) = lines.next_line()? {
        let mut words = line.split_whitespace();
        match words.next() {
            Some("facet") => corners.clear(),
            Some("vertex") => {
                let mut num = || words.next().and_then(|w| w.parse::<f32>().ok()).ok_or("bad STL vertex");
                corners.push([num()?, num()?, num()?]);
            }
            Some("endfacet") => {
                if let [a, b, c] = corners.as_slice() {
                    each([*a, *b, *c]);
                }
            }
            _ => {}
        }
    }
    Ok(())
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
    /// the names `usemtl` gave, in order of first use; the first 4096
    pub materials: Vec<String>,
    /// the `mtllib` files, as written
    pub libraries: Vec<String>,
    /// how many triangles the file has when `faces` were welded from them
    pub sampled_from: Option<usize>,
}

/// The OBJ at `path`, whole, or past `triangles` welded (`weld.rs`), in one
/// pass.
pub fn load_obj(path: &Path, triangles: Option<usize>) -> FormatResult<Obj> {
    let f = open_file(path).map_err(FormatError::Io)?;
    let mut r = BufReader::with_capacity(BUFFER, f);
    read_obj(&mut r, triangles).map_err(|e| e.of("OBJ"))
}

/// Like [`load_obj`], from a file's bytes: what the fuzz target calls.
pub fn parse_obj(raw: &[u8], triangles: Option<usize>) -> FormatResult<Obj> {
    read_obj(&mut Cursor::new(raw), triangles).map_err(|e| e.of("OBJ"))
}

/// The reader proper.
pub(crate) fn read_obj(r: &mut dyn BufRead, triangles: Option<usize>) -> Result<Obj, ReadError> {
    let mut obj = Obj::default();
    let mut weld: Weld<Option<[f32; 3]>, Option<u32>> = Weld::new(triangles);
    let mut lines = Lines::new(r, 0);
    let (mut vertices, mut colored, mut material, mut idx) = (0_u32, true, None, vec![]);
    // each name's number in `obj.materials`
    let mut named: HashMap<String, u32> = HashMap::new();
    while let Some(line) = lines.next_line()? {
        let mut words = line.split_whitespace();
        match words.next() {
            Some("v") => {
                vertices = vertices.checked_add(1).ok_or("too many vertices")?;
                let nums: Vec<f32> = words.map_while(|w| w.parse().ok()).collect();
                let [x, y, z, ref rgb @ ..] = *nums.as_slice() else {
                    return Err("OBJ vertex with fewer than 3 numbers".into());
                };
                let rgb: Option<[f32; 3]> = rgb.get(..3).and_then(|c| c.try_into().ok());
                colored &= rgb.is_some();
                weld.vertex([x, y, z], rgb);
            }
            Some("f") => {
                idx.clear();
                for w in words {
                    idx.push(vertex(w, vertices)?);
                }
                weld.polygon(&idx, material)?;
            }
            Some("usemtl") => {
                let name = words.next().unwrap_or("");
                material = named.get(name).copied();
                if material.is_none() && obj.materials.len() < MATERIALS {
                    let at = u32::try_from(obj.materials.len()).ok();
                    if let Some(at) = at {
                        named.insert(name.to_owned(), at);
                    }
                    obj.materials.push(name.to_owned());
                    material = at;
                }
            }
            Some("mtllib") => obj.libraries.extend(words.map(str::to_owned)),
            _ => {}
        }
    }
    let mesh = weld.finish();
    if mesh.faces.is_empty() {
        return Err("no face".into());
    }
    if mesh.faces.iter().flatten().any(|&k| k >= vertices) {
        return Err("OBJ face index out of range".into());
    }
    obj.colors = colored.then(|| mesh.attrs.iter().map(|c| c.unwrap_or_default()).collect());
    obj.positions = mesh.positions;
    obj.faces = mesh.faces.into_flattened();
    obj.material = mesh.tags;
    obj.sampled_from = mesh.sampled_from;
    Ok(obj)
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

    /// A `k` x `k` sheet of unit squares, two triangles each facing +z, as
    /// binary STL, ascii STL and OBJ (quads, so fans; every other one named
    /// by indices counted back from the last vertex).
    fn sheet(k: u16) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let (mut bin, mut ascii, mut obj) = (vec![0; 80], "solid s\n".to_owned(), String::new());
        bin.extend((2 * u32::from(k) * u32::from(k)).to_le_bytes());
        let p = |x: u16, y: u16| [f32::from(x), f32::from(y), 0.0];
        for y in 0..k {
            for x in 0..k {
                for tri in [[p(x, y), p(x + 1, y), p(x + 1, y + 1)], [p(x, y), p(x + 1, y + 1), p(x, y + 1)]] {
                    bin.extend([0; 12]);
                    bin.extend(tri.iter().flatten().flat_map(|v| v.to_le_bytes()));
                    bin.extend([0; 2]);
                    ascii += "facet normal 0 0 1\nouter loop\n";
                    for [x, y, z] in tri {
                        writeln!(ascii, "vertex {x} {y} {z}").unwrap();
                    }
                    ascii += "endloop\nendfacet\n";
                }
            }
        }
        let row = i64::from(k) + 1;
        for y in 0..=k {
            for x in 0..=k {
                writeln!(obj, "v {x} {y} 0").unwrap();
            }
        }
        let total = row * row;
        for y in 0..i64::from(k) {
            for x in 0..i64::from(k) {
                let at = |x: i64, y: i64| y * row + x + 1;
                let corners = [at(x, y), at(x + 1, y), at(x + 1, y + 1), at(x, y + 1)];
                let back = (x + y) % 2 == 1;
                let words: Vec<String> = corners
                    .iter()
                    .map(|&c| if back { (c - total - 1).to_string() } else { format!("{c}//1") })
                    .collect();
                writeln!(obj, "f {}", words.join(" ")).unwrap();
            }
        }
        (bin, ascii.into_bytes(), obj.into_bytes())
    }

    /// The area triangles cover, facing +z; each three corners.
    fn area(tris: &[[[f32; 3]; 3]]) -> f32 {
        tris.iter()
            .map(|[a, b, c]| ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])) / 2.0)
            .sum()
    }

    // past the budget a mesh is welded: what it covers stays covered, each
    // triangle facing as it did, in about the budget
    #[test]
    fn an_stl_is_read_whole_or_welded() {
        let (bin, ascii, _) = sheet(100);
        for (name, file) in [("binary", bin), ("ascii", ascii)] {
            let len = u64::try_from(file.len()).unwrap();
            let read = |t| read_stl(&mut Cursor::new(&file), len, t).unwrap();
            let whole = read(None);
            assert_eq!((whole.positions.len(), whole.sampled_from), (60_000, None), "{name}");
            assert_eq!(whole.positions[1], [1.0, 0.0, 0.0], "{name}");
            let welded = read(Some(1000));
            assert!(welded.positions.len() <= 3000, "{name}");
            assert_eq!(welded.sampled_from, Some(20_000), "{name}");
            let covered = area(welded.positions.as_chunks::<3>().0);
            assert!(covered > 100.0 * 100.0 * 0.85 && covered <= 100.0 * 100.0, "{name}: {covered}");
        }
    }

    #[test]
    fn an_obj_is_read_whole_or_welded() {
        let (_, _, obj) = sheet(100);
        let read = |t| read_obj(&mut Cursor::new(&obj), t).unwrap();
        let tris = |o: &Obj| -> Vec<[[f32; 3]; 3]> {
            o.faces
                .as_chunks::<3>()
                .0
                .iter()
                .map(|t| t.map(|i| o.positions[usize::try_from(i).unwrap()]))
                .collect()
        };
        let whole = read(None);
        assert_eq!(
            (whole.faces.len(), whole.positions.len(), whole.sampled_from),
            (60_000, 10_201, None)
        );
        assert!((area(&tris(&whole)) - 10_000.0).abs() < 0.5, "negative indices");
        let welded = read(Some(1000));
        assert!(welded.faces.len() <= 3000 && welded.positions.len() <= 1000);
        assert_eq!(welded.sampled_from, Some(20_000));
        let covered = area(&tris(&welded));
        assert!(covered > 100.0 * 100.0 * 0.85 && covered <= 100.0 * 100.0, "{covered}");
        assert!(read_obj(&mut Cursor::new(b"v 0 0 0\nf 1 2 3\n"), Some(1)).is_err(), "out of range");
    }

    // a binary STL whose count lies still gives the facets it holds: a count
    // of 0 (a writer that never went back to it), a file cut short, a
    // `solid` header (SolidWorks) with bytes after the last facet
    #[test]
    fn a_binary_stl_gives_the_facets_it_holds() {
        let (bin, _, _) = strip(100);
        let mut zero = bin.clone();
        zero[80..84].copy_from_slice(&[0; 4]);
        let cut = bin[..84 + 50 * 40 + 20].to_vec();
        let mut solid = bin.clone();
        solid[..6].copy_from_slice(b"solid ");
        solid.extend([0, 0]);
        for (name, file, facets) in [("count 0", zero, 100), ("cut", cut, 40), ("solid, trailing", solid, 100)] {
            let len = u64::try_from(file.len()).unwrap();
            let stl = read_stl(&mut Cursor::new(&file), len, None);
            assert_eq!(stl.map(|s| s.positions.len()).ok(), Some(3 * facets), "{name}");
        }
    }

    // each material name is looked up, not searched for; past `MATERIALS`
    // names a triangle has none, and the names held stop growing
    #[test]
    fn materials_past_the_cap_are_none() {
        let mut obj = "v 0 0 0\nv 1 0 0\nv 0 1 0\n".to_owned();
        for m in 0..MATERIALS + 10 {
            writeln!(obj, "usemtl m{m}\nf 1 2 3").unwrap();
        }
        obj += "usemtl m0\nf 1 2 3\n";
        let o = read_obj(&mut Cursor::new(&obj), None).unwrap();
        assert_eq!(o.materials.len(), MATERIALS);
        assert_eq!(o.material[MATERIALS - 1], u32::try_from(MATERIALS - 1).ok());
        assert_eq!(o.material[MATERIALS], None);
        assert_eq!(o.material.last(), Some(&Some(0)), "a name seen before is found");
    }

    // a big facet among many small ones is kept whole: its corners land in
    // three cells
    #[test]
    fn a_welded_stl_keeps_a_big_facet_whole() {
        let (_, ascii, _) = strip(1000);
        let mut file = ascii;
        file.extend(b"facet normal 0 0 0\nouter loop\nvertex 0 0 0\nvertex 1000 0 0\nvertex 1000 900 0\nendloop\nendfacet\n");
        let len = u64::try_from(file.len()).unwrap();
        let welded = read_stl(&mut Cursor::new(&file), len, Some(10)).unwrap();
        assert!(welded.positions.len() <= 33 && welded.sampled_from == Some(1001));
        assert!(welded.positions.contains(&[1000.0, 900.0, 0.0]), "the big facet was left out");
    }
}

// }}}
