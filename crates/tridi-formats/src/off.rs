//! OFF and COFF: a mesh, or a cloud when it has no faces, read a line at a
//! time.

// ========================================== Imports ========================================== {{{

use crate::{
    Cloud, Lines, ReadError, ReadOptions, Source, Weld, color_byte,
    sample::{Reservoir, Slot},
};

// }}}

// ============================================ OFF ============================================ {{{

/// OFF / COFF: counts, then vertices (COFF adds r g b a, 0..255 or 0..1),
/// then faces as `k i0 i1 ...`; `#` starts a comment. `len` bytes at most.
/// Without faces it is a cloud, sampled as `opts.points` and `opts.bytes`
/// say; a mesh past `opts.triangles` is welded (`weld.rs`). One pass
/// either way.
pub(crate) fn read(r: &mut dyn Source, len: usize, opts: ReadOptions) -> Result<Cloud, ReadError> {
    let mut lines = Lines::new(r, 0);
    let head = header(&mut lines)?;
    let mesh = head.m > 0;
    let points = opts.most_points(head.colored, 0);
    let reservoir = Reservoir::new(points.filter(|_| !mesh));
    // capped by the file's size, as in pcd.rs, and a sample's by its budget
    let budget = if mesh { opts.triangles } else { points };
    let cap = head.n.min(len).min(budget.unwrap_or(usize::MAX));
    let welded = mesh && opts.triangles.is_some();
    let mut kept = Kept {
        points: Vec::with_capacity(if welded { 0 } else { cap }),
        colors: head.colored.then(|| Vec::with_capacity(if welded { 0 } else { cap })),
    };
    let mut weld = Weld::new(opts.triangles.filter(|_| welded));
    let into = if welded { Into::Weld(&mut weld) } else { Into::Kept(&mut kept) };
    let rows = vertices(&mut lines, &head, &mut |i, k| reservoir.slot(i, k), into)?;
    if !mesh {
        let sampled_from = reservoir.of(rows);
        return Ok(Cloud {
            points: kept.points,
            colors: kept.colors,
            faces: None,
            index: None,
            sampled_from,
        });
    }
    faces(&mut lines, &head, &mut weld)?;
    let m = weld.finish();
    if welded {
        kept.points = m.positions;
        kept.colors = kept.colors.map(|_| m.attrs);
    }
    Ok(Cloud {
        points: kept.points,
        colors: kept.colors,
        faces: Some(m.faces.into_flattened()),
        index: None,
        // a cloud's count is of points: the file's vertices
        sampled_from: m.sampled_from.map(|_| head.n),
    })
}

// }}}

// ========================================== Helpers ========================================== {{{

/// What the lines before the vertices say: `n` vertices, `m` faces, and
/// whether each vertex has a color (COFF).
struct Header {
    n: usize,
    m: usize,
    colored: bool,
}

/// Where the vertex lines go: kept (a cloud, or its sample, or a whole
/// mesh), or welded.
enum Into<'a> {
    Kept(&'a mut Kept),
    Weld(&'a mut Weld<[u8; 3]>),
}

/// The vertices kept, and their colors (COFF).
struct Kept {
    points: Vec<[f32; 3]>,
    colors: Option<Vec<[u8; 3]>>,
}

/// The keyword line and the counts, which may be on it.
fn header(lines: &mut Lines) -> Result<Header, ReadError> {
    let first = next(lines)?.ok_or("empty OFF")?;
    let kw = first.split_whitespace().next().unwrap_or("").to_owned();
    if !kw.ends_with("OFF") {
        return Err("not an OFF file".into());
    }
    // the counts can be on the OFF line itself
    let rest = first.strip_prefix(kw.as_str()).unwrap_or_default().trim().to_owned();
    let counts = if rest.is_empty() {
        next(lines)?.ok_or("OFF without counts")?
    } else {
        rest
    };
    let nums: Vec<usize> = counts
        .split_whitespace()
        .map(|s| s.parse().map_err(|_err| "bad OFF counts"))
        .collect::<Result<_, _>>()?;
    let [n, m, ..] = *nums.as_slice() else {
        return Err("bad OFF counts".into());
    };
    Ok(Header {
        n,
        m,
        colored: kw.starts_with('C'),
    })
}

/// The `n` vertex lines into `into`: kept, those `keep` keeps (asked before
/// the line is parsed), or all welded; how many there were. A mesh's are all there, or
/// the file is truncated; a cloud may end early.
#[expect(clippy::many_single_char_names, reason = "x y z and r g b, as the format names them")]
fn vertices(
    lines: &mut Lines,
    head: &Header,
    keep: &mut dyn FnMut(usize, usize) -> Option<Slot>,
    mut into: Into,
) -> Result<usize, ReadError> {
    for i in 0..head.n {
        let Some(line) = next(lines)? else {
            if head.m > 0 {
                return Err("truncated OFF".into());
            }
            return Ok(i);
        };
        let slot = match &into {
            Into::Kept(kept) => keep(i, kept.points.len()),
            Into::Weld(_) => Some(Slot::Push),
        };
        let Some(slot) = slot else {
            continue;
        };
        let t: Vec<f32> = line.split_whitespace().map(|s| s.parse().unwrap_or(f32::NAN)).collect();
        let [x, y, z, ref rgb @ ..] = *t.as_slice() else {
            return Err("OFF vertex line too short".into());
        };
        let color = if head.colored {
            let [r, g, b, ..] = *rgb else {
                return Err("COFF vertex without color".into());
            };
            let k = if [r, g, b].iter().any(|&v| v > 1.0) { 255.0 } else { 1.0 };
            [r, g, b].map(|v| color_byte(v / k))
        } else {
            [0; 3]
        };
        match &mut into {
            Into::Kept(kept) => {
                slot.put(&mut kept.points, [x, y, z]);
                if let Some(cols) = &mut kept.colors {
                    slot.put(cols, color);
                }
            }
            Into::Weld(weld) => weld.vertex([x, y, z], color),
        }
    }
    Ok(head.n)
}

/// The `m` face lines (fewer if the file ends), each offered to `weld`.
fn faces(lines: &mut Lines, head: &Header, weld: &mut Weld<[u8; 3]>) -> Result<(), ReadError> {
    for _ in 0..head.m {
        let Some(line) = next(lines)? else {
            break;
        };
        let t: Vec<u32> = line.split_whitespace().map_while(|s| s.parse().ok()).collect();
        let (&k, rest) = t.split_first().ok_or("bad OFF face line")?;
        let k = usize::try_from(k).map_err(|_err| "bad OFF face line")?;
        let idx = rest.get(..k).ok_or("OFF face line too short")?;
        if idx.iter().any(|&i| usize::try_from(i).map_or(true, |i| i >= head.n)) {
            return Err("OFF face index out of range".into());
        }
        weld.polygon(idx, ())?;
    }
    Ok(())
}

/// The next line with something before its comment, the comment cut.
fn next(lines: &mut Lines) -> Result<Option<String>, ReadError> {
    while let Some(line) = lines.next_line()? {
        let body = line.split('#').next().unwrap_or("").trim();
        if !body.is_empty() {
            return Ok(Some(body.to_owned()));
        }
    }
    Ok(None)
}

// }}}
