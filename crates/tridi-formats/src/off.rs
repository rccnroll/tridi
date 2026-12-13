//! OFF and COFF: a mesh, or a cloud when it has no faces, read a line at a
//! time.

// ========================================== Imports ========================================== {{{

use crate::{
    Cloud, Lines, ReadError, ReadOptions, Source, Triangles, color_byte,
    sample::{Reservoir, Slot, wanted},
};

// }}}

// ============================================ OFF ============================================ {{{

/// OFF / COFF: counts, then vertices (COFF adds r g b a, 0..255 or 0..1),
/// then faces as `k i0 i1 ...`; `#` starts a comment. `len` bytes at most.
/// Without faces it is a cloud, sampled as `opts.points` says. A mesh
/// sampled for a thumbnail (`opts.triangles`) is read twice: the faces, the
/// vertices skipped, then the vertices the kept faces use.
pub(crate) fn read(r: &mut dyn Source, len: usize, opts: ReadOptions) -> Result<Cloud, ReadError> {
    let mut lines = Lines::new(r, 0);
    let head = header(&mut lines)?;
    let mesh = head.m > 0;
    let triangles = opts.triangles.filter(|_| mesh);
    let reservoir = Reservoir::new(opts.points.filter(|_| !mesh));
    // capped by the file's size, as in pcd.rs, and a sample's by its budget
    let most = |b: Option<usize>, k: usize| b.map_or(usize::MAX, |b| b.saturating_mul(k));
    let cap = head.n.min(len).min(most(triangles, 3)).min(most(opts.points.filter(|_| !mesh), 1));
    let mut kept = Kept {
        points: Vec::with_capacity(cap),
        colors: head.colored.then(|| Vec::with_capacity(cap)),
    };
    // pass 1: a cloud's points (or its sample), a whole mesh's vertices; a
    // sampled mesh's wait until its faces are chosen
    let mut keep = |i: usize, k: usize| if triangles.is_some() { None } else { reservoir.slot(i, k) };
    let rows = vertices(&mut lines, &head, &mut keep, &mut kept)?;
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
    let mut tris = Triangles::new(triangles);
    faces(&mut lines, &head, &mut tris)?;
    // pass 2: the vertices the kept faces use, every one if none was left out
    let needed = tris.needed();
    if triangles.is_some() {
        r.rewind()?;
        let mut lines = Lines::new(r, 0);
        header(&mut lines)?;
        let mut wants = wanted(needed.as_deref());
        vertices(&mut lines, &head, &mut |i, _| wants(i).then_some(Slot::Push), &mut kept)?;
    }
    let sampled_from = needed.as_ref().map(|_| head.n);
    Ok(Cloud {
        points: kept.points,
        colors: kept.colors,
        faces: Some(tris.into_faces(needed.as_deref())),
        index: None,
        sampled_from,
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

/// The `n` vertex lines, those `keep` keeps (asked before the line is
/// parsed) put in `kept`; how many there were. A mesh's are all there, or
/// the file is truncated; a cloud may end early.
#[expect(clippy::many_single_char_names, reason = "x y z and r g b, as the format names them")]
fn vertices(
    lines: &mut Lines,
    head: &Header,
    keep: &mut dyn FnMut(usize, usize) -> Option<Slot>,
    kept: &mut Kept,
) -> Result<usize, ReadError> {
    for i in 0..head.n {
        let Some(line) = next(lines)? else {
            if head.m > 0 {
                return Err("truncated OFF".into());
            }
            return Ok(i);
        };
        let Some(slot) = keep(i, kept.points.len()) else {
            continue;
        };
        let t: Vec<f32> = line.split_whitespace().map(|s| s.parse().unwrap_or(f32::NAN)).collect();
        let [x, y, z, ref rgb @ ..] = *t.as_slice() else {
            return Err("OFF vertex line too short".into());
        };
        slot.put(&mut kept.points, [x, y, z]);
        if let Some(cols) = &mut kept.colors {
            let [r, g, b, ..] = *rgb else {
                return Err("COFF vertex without color".into());
            };
            let k = if [r, g, b].iter().any(|&v| v > 1.0) { 255.0 } else { 1.0 };
            slot.put(cols, [r, g, b].map(|v| color_byte(v / k)));
        }
    }
    Ok(head.n)
}

/// The `m` face lines (fewer if the file ends), each offered to `tris`.
fn faces(lines: &mut Lines, head: &Header, tris: &mut Triangles) -> Result<(), ReadError> {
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
        tris.polygon(idx, ());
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
