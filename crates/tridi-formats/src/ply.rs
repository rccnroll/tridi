//! PLY: ascii and binary, vertices with optional colors, and an optional
//! face element (polygons fan-triangulated). The elements may come in any
//! order: faces before their vertices are read on a second pass over the
//! file, once the vertices are known; any other element is skipped.

// ========================================== Imports ========================================== {{{

use std::{
    cell::RefCell,
    io::{self, Read, SeekFrom},
};

use crate::{
    Cloud, Field, Lines, ReadError, ReadOptions, Scalar, ScalarField, Source, Weld, color_byte, key, named_fields, narrow, read_header,
    sample::{Reservoir, Sample, Slot},
};

// }}}

// ============================================ PLY ============================================ {{{

/// The cloud in `r`, `len` bytes at most, read a vertex and a face at a
/// time, in one pass. A mesh past [`ReadOptions::triangles`] is welded
/// (`weld.rs`), without its scalar fields.
#[expect(
    clippy::too_many_lines,
    reason = "one reader, top to bottom: header, layout, then the passes, which share the closures over the kept columns"
)]
pub(crate) fn read(r: &mut dyn Source, len: usize, opts: ReadOptions) -> Result<(Cloud, Vec<ScalarField>), ReadError> {
    if !r.fill_buf()?.starts_with(b"ply") {
        return Err("not a PLY file".into());
    }
    let (head, header_lines) = read_header(r, "end_header")?;
    let format = head.iter().find(|l| key(l) == "format").ok_or("PLY without format")?;
    let (ascii, big) = match word(format, 1) {
        "ascii" => (true, false),
        "binary_little_endian" => (false, false),
        "binary_big_endian" => (false, true),
        f => return Err(format!("unsupported PLY format {f}").into()),
    };
    let elements = elements(&head);
    let vertex = elements.iter().find(|e| e.name == "vertex").ok_or("PLY without a vertex element")?;
    let n: usize = vertex.count.parse().map_err(|_err| "bad vertex count")?;
    let (fields, stride, col) = vertex_fields(&vertex.props)?;
    let field = |names: &[&str]| fields.iter().find(|f| names.contains(&f.name.as_str()));
    let (Some(fx), Some(fy), Some(fz)) = (field(&["x"]), field(&["y"]), field(&["z"])) else {
        return Err("PLY without x y z".into());
    };
    let rgb = match (
        field(&["red", "r", "diffuse_red"]),
        field(&["green", "g", "diffuse_green"]),
        field(&["blue", "b", "diffuse_blue"]),
    ) {
        (Some(r), Some(g), Some(b)) => Some([r, g, b]),
        _ => None,
    };
    // faces: an optional `element face M`, with an index list among its
    // properties
    let list = match elements.iter().find(|e| e.name == "face") {
        Some(e) => face_list(&e.props, e.count.parse().map_err(|_err| "bad face count")?)?,
        None => None,
    };
    let parts = parts(&elements, list.is_some())?;
    let sampled_mesh = list.is_some() && opts.triangles.is_some();
    let scalar_fields = if opts.fields && !sampled_mesh {
        scalar_columns(&fields)
    } else {
        vec![]
    };
    // a cloud's budget is of points, a mesh's of triangles
    let budget = opts.most_points(rgb.is_some(), scalar_fields.len()).filter(|_| list.is_none());
    let sample = Sample::new(n, budget);
    let reservoir = Reservoir::new(budget);
    // uchar colors are 0..255, float ones 0..1
    let unit = |f: &Field, v: f64| color_byte(if f.kind.is_float() { narrow(v) } else { narrow(v) / 255.0 });

    // capped by the file's size, as in pcd.rs, and a sampled mesh's by its
    // triangles: three vertices each at most
    let triangles = opts.triangles.filter(|_| sampled_mesh);
    let cap = sample.most(n.min(len)).min(triangles.map_or(usize::MAX, |t| t.saturating_mul(3)));
    let mut points = Vec::with_capacity(cap);
    let mut colors = rgb.map(|_| Vec::with_capacity(cap));
    // no capacity reserved: n comes from the header and a field costs a
    // float per row actually read. A row needs every property (ascii line or
    // binary bytes), so the fields grow with the file, not with the header
    let mut scalars: Vec<Vec<f32>> = scalar_fields.iter().map(|_| Vec::new()).collect();
    let weld = RefCell::new(Weld::new(triangles));
    let mut push = |slot: Slot, v: &dyn Fn(&Field) -> f64| {
        let p = [narrow(v(fx)), narrow(v(fy)), narrow(v(fz))];
        let color = rgb.map(|[r, g, b]| [unit(r, v(r)), unit(g, v(g)), unit(b, v(b))]);
        if sampled_mesh {
            weld.borrow_mut().vertex(p, color.unwrap_or_default());
            return;
        }
        slot.put(&mut points, p);
        if let (Some(color), Some(cols)) = (color, &mut colors) {
            slot.put(cols, color);
        }
        for (f, vals) in scalar_fields.iter().zip(&mut scalars) {
            slot.put(vals, narrow(v(f)));
        }
    };
    let mut add_face = |idx: &[u32]| -> Result<(), ReadError> {
        if idx.iter().any(|&i| usize::try_from(i).map_or(true, |i| i >= n)) {
            return Err("PLY face index out of range".into());
        }
        Ok(weld.borrow_mut().polygon(idx, ())?)
    };
    let body = Body {
        ascii,
        big,
        n,
        col,
        stride,
        header_lines,
        parts,
    };
    // a cloud's points (or its sample), a whole mesh's vertices, or every
    // vertex welded; then the faces
    let mut keep = |i: usize, kept: usize| {
        if sampled_mesh {
            Some(Slot::Push)
        } else if ascii {
            reservoir.slot(i, kept)
        } else {
            sample.keeps(i).then_some(Slot::Push)
        }
    };
    let add: &mut AddFace = &mut add_face;
    let faces = list.as_ref().map(|list| (list, add));
    let rows = body.read(r, &mut keep, &mut push, faces)?;
    let mut sampled_from = if ascii { reservoir.of(rows) } else { sample.of() };
    let mesh = weld.into_inner().finish();
    let faces = list.map(|_| mesh.faces.into_flattened());
    if sampled_mesh {
        points = mesh.positions;
        colors = colors.map(|_| mesh.attrs);
        // a cloud's count is of points: the file's vertices
        sampled_from = mesh.sampled_from.map(|_| n);
    }
    let cloud = Cloud {
        points,
        colors,
        faces,
        index: None,
        sampled_from,
    };
    Ok((cloud, named_fields(&scalar_fields, scalars)))
}

// }}}

// ========================================== Helpers ========================================== {{{

/// An element of the header: its name, its count as written, and its
/// property lines.
struct Element<'h> {
    name: &'h str,
    count: &'h str,
    props: Vec<&'h Vec<String>>,
}

/// The header's elements, in order.
fn elements(head: &[Vec<String>]) -> Vec<Element<'_>> {
    head.iter()
        .enumerate()
        .filter(|(_, l)| key(l) == "element")
        .map(|(i, l)| Element {
            name: word(l, 1),
            count: word(l, 2),
            props: head
                .get(i + 1..)
                .unwrap_or_default()
                .iter()
                .take_while(|l| key(l) == "property")
                .collect(),
        })
        .collect()
}

/// What the body holds, in the header's order, up to what is read: the
/// vertices, the faces (`faces`: the file has some to read), or rows to
/// skip. The elements after those read aren't looked at.
fn parts(elements: &[Element], faces: bool) -> Result<Vec<Part>, String> {
    let mut parts = Vec::with_capacity(elements.len());
    for e in elements {
        if parts.contains(&Part::Vertices) && (!faces || parts.contains(&Part::Faces)) {
            break;
        }
        parts.push(match e.name {
            "vertex" if !parts.contains(&Part::Vertices) => Part::Vertices,
            "face" if faces && !parts.contains(&Part::Faces) => Part::Faces,
            _ => Part::Skip {
                rows: e.count.parse().map_err(|_err| format!("bad {} count", e.name))?,
                props: e.props.iter().map(|l| prop(l)).collect::<Result<_, _>>()?,
            },
        });
    }
    Ok(parts)
}

/// A part of the body.
#[derive(PartialEq)]
enum Part {
    Vertices,
    Faces,
    /// an element tridi doesn't read: `rows` of `props`
    Skip {
        rows: usize,
        props: Vec<Prop>,
    },
}

/// The vertex element's properties as fields, with the bytes per vertex
/// (binary) and the columns per line (ascii).
fn vertex_fields(props: &[&Vec<String>]) -> Result<(Vec<Field>, usize, usize), String> {
    let mut fields = vec![];
    let (mut off, mut col) = (0, 0);
    for l in props {
        if word(l, 1) == "list" {
            return Err("PLY with a list property in vertex".into());
        }
        let kind = ply_type(word(l, 1))?;
        fields.push(Field {
            name: word(l, 2).to_owned(),
            kind,
            count: 1,
            off,
            col,
        });
        off += kind.size();
        col += 1;
    }
    Ok((fields, off, col))
}

/// The vertex properties read as scalars: every one that isn't a
/// coordinate or a color channel (normals, quality, ...).
fn scalar_columns(fields: &[Field]) -> Vec<&Field> {
    const NOT_SCALAR: [&str; 14] = [
        "x",
        "y",
        "z",
        "red",
        "green",
        "blue",
        "r",
        "g",
        "b",
        "diffuse_red",
        "diffuse_green",
        "diffuse_blue",
        "alpha",
        "a",
    ];
    fields.iter().filter(|f| !NOT_SCALAR.contains(&f.name.as_str())).collect()
}

/// How a face is laid out: its properties in order, and which one is the
/// index list. The others (per-face colors, flags, `MeshLab`'s per-wedge
/// texcoord list) are skipped.
struct FaceList {
    /// how many faces
    m: usize,
    props: Vec<Prop>,
    index: usize,
}

/// A property of an element.
#[derive(PartialEq)]
enum Prop {
    Value(Scalar),
    /// a list: the type of its count, the type of its items
    List(Scalar, Scalar),
}

/// The property a header line declares.
fn prop(l: &[String]) -> Result<Prop, String> {
    Ok(if word(l, 1) == "list" {
        Prop::List(ply_type(word(l, 2))?, ply_type(word(l, 3))?)
    } else {
        Prop::Value(ply_type(word(l, 1))?)
    })
}

/// The face element's layout, from its property lines: None without
/// faces. The index list is the one named `vertex_indices` (or
/// `vertex_index`), else the first list.
fn face_list(lines: &[&Vec<String>], m: usize) -> Result<Option<FaceList>, String> {
    if m == 0 {
        return Ok(None);
    }
    let props = lines.iter().map(|l| prop(l)).collect::<Result<_, _>>()?;
    let is_list = |l: &&&Vec<String>| word(l, 1) == "list";
    let named = |l: &&&Vec<String>| is_list(l) && matches!(word(l, 4), "vertex_indices" | "vertex_index");
    let Some(index) = lines
        .iter()
        .position(|l| named(&l))
        .or_else(|| lines.iter().position(|l| is_list(&l)))
    else {
        return Err("PLY face element without an index list".into());
    };
    Ok(Some(FaceList { m, props, index }))
}

/// What a vertex gives: where it goes among those kept, and the value of
/// each of its fields.
type Push<'a> = dyn FnMut(Slot, &dyn Fn(&Field) -> f64) + 'a;

/// Where vertex `i` goes, `kept` being taken; None to skip it. Decided
/// before the vertex is parsed.
type Keep<'a> = dyn FnMut(usize, usize) -> Option<Slot> + 'a;

/// What a face gives: its vertex indices.
type AddFace<'a> = dyn FnMut(&[u32]) -> Result<(), ReadError> + 'a;

/// How the body after the header is laid out: ascii or binary (`big`
/// endian), `n` vertices of `col` words or `stride` bytes, and its `parts`
/// in order.
struct Body {
    ascii: bool,
    big: bool,
    n: usize,
    col: usize,
    stride: usize,
    header_lines: usize,
    parts: Vec<Part>,
}

impl Body {
    /// Reads the vertices of `r`, from the body's start, those `keep` keeps
    /// given to `push`, and the faces if `faces` is given, skipping the
    /// rest; how many vertex rows there were. Faces before the vertices are
    /// skipped, and read again once the vertices are: their place in the
    /// file is all that is kept of them meanwhile.
    fn read(
        &self,
        r: &mut dyn Source,
        keep: &mut Keep,
        push: &mut Push,
        mut faces: Option<(&FaceList, &mut AddFace)>,
    ) -> Result<usize, ReadError> {
        // where the next part starts, as a line number (ascii)
        let mut line = self.header_lines;
        let mut rows = None;
        // the faces' place, byte and line, when they came first
        let mut later = None;
        for part in &self.parts {
            match part {
                Part::Vertices => rows = Some(self.vertices(r, &mut line, keep, push)?),
                Part::Faces => match (&mut faces, rows) {
                    (Some((list, add_face)), Some(_)) => self.faces(r, &mut line, list, *add_face)?,
                    (Some((list, _)), None) => {
                        later = Some((r.stream_position()?, line));
                        self.faces(r, &mut line, list, &mut |_| Ok(()))?;
                    }
                    (None, _) => {}
                },
                Part::Skip { rows: m, props } => self.skip(r, &mut line, *m, props)?,
            }
            // nothing after the vertices and the faces is read
            if rows.is_some() && (faces.is_none() || later.is_some() || matches!(part, Part::Faces)) {
                break;
            }
        }
        if let (Some((at, at_line)), Some((list, add_face))) = (later, faces) {
            r.seek(SeekFrom::Start(at))?;
            line = at_line;
            self.faces(r, &mut line, list, add_face)?;
        }
        rows.ok_or_else(|| "PLY without a vertex element".into())
    }

    /// The vertices, from where `r` is, `line` lines into the file; how
    /// many rows there were.
    fn vertices(&self, r: &mut dyn Source, line: &mut usize, keep: &mut Keep, push: &mut Push) -> Result<usize, ReadError> {
        if self.ascii {
            let mut lines = Lines::new(r, *line);
            let rows = ascii_vertices(&mut lines, self.n, self.col, keep, push)?;
            *line = lines.line();
            Ok(rows)
        } else {
            binary_vertices(r, self.n, self.stride, self.big, keep, push)?;
            Ok(self.n)
        }
    }

    /// The faces of `list`, from where `r` is, each given to `add_face`.
    fn faces(&self, r: &mut dyn Source, line: &mut usize, list: &FaceList, add_face: &mut AddFace) -> Result<(), ReadError> {
        if self.ascii {
            let mut lines = Lines::new(r, *line);
            ascii_faces(&mut lines, list, add_face)?;
            *line = lines.line();
            Ok(())
        } else {
            binary_faces(r, list, self.big, add_face)
        }
    }

    /// Skips `rows` rows of `props`, from where `r` is: a line each (ascii),
    /// or each property's bytes (binary).
    fn skip(&self, r: &mut dyn Source, line: &mut usize, rows: usize, props: &[Prop]) -> Result<(), ReadError> {
        if self.ascii {
            let mut lines = Lines::new(r, *line);
            for _ in 0..rows {
                if lines.next_line()?.is_none() {
                    break;
                }
            }
            *line = lines.line();
            return Ok(());
        }
        // a row of no property is no byte: nothing to read, however many
        if props.is_empty() {
            return Ok(());
        }
        for _ in 0..rows {
            for prop in props {
                skip_prop(r, prop, self.big)?;
            }
        }
        Ok(())
    }
}

/// Up to `n` ascii vertex lines of `col` words from `lines`, those `keep`
/// keeps given to `push`; how many lines there were. The lines may end
/// before `n` does, and the file still be read: a cloud's sample is a
/// reservoir, not a `Sample`.
fn ascii_vertices(lines: &mut Lines, n: usize, col: usize, keep: &mut Keep, push: &mut Push) -> Result<usize, ReadError> {
    let mut kept = 0;
    for i in 0..n {
        let Some(line) = lines.next_line()? else {
            return Ok(i);
        };
        let Some(slot) = keep(i, kept) else {
            continue;
        };
        let t: Vec<f64> = line.split_whitespace().map(|s| s.parse().unwrap_or(f64::NAN)).collect();
        if t.len() < col {
            return Err("PLY vertex line too short".into());
        }
        push(slot, &|f: &Field| t.get(f.col).copied().unwrap_or(f64::NAN));
        if slot == Slot::Push {
            kept += 1;
        }
    }
    Ok(n)
}

/// `n` binary vertices of `stride` bytes from `r`, those `keep` keeps
/// given to `push`.
fn binary_vertices(r: &mut dyn Read, n: usize, stride: usize, big: bool, keep: &mut Keep, push: &mut Push) -> Result<(), ReadError> {
    n.checked_mul(stride).ok_or("bad vertex count")?;
    let mut row = vec![0; stride];
    let mut kept = 0;
    for i in 0..n {
        r.read_exact(&mut row)?;
        if let Some(slot) = keep(i, kept) {
            push(slot, &|f: &Field| {
                row.get(f.off..).and_then(|b| f.kind.read(b, big)).unwrap_or(f64::NAN)
            });
            kept += usize::from(slot == Slot::Push);
        }
    }
    Ok(())
}

/// The ascii face lines from `lines`: the words of the properties before
/// the index list skipped, a list's as many as its count says, then the
/// index list read; the words after it are ignored.
fn ascii_faces(lines: &mut Lines, list: &FaceList, add_face: &mut AddFace) -> Result<(), ReadError> {
    let mut idx = vec![];
    for _ in 0..list.m {
        let Some(line) = lines.next_line()? else {
            break;
        };
        let mut words = line.split_whitespace();
        let mut next = || words.next().ok_or("PLY face line too short");
        for prop in list.props.get(..list.index).unwrap_or_default() {
            // a value is one word; a list, its count and as many words
            let words_of = match prop {
                Prop::Value(_) => 1,
                Prop::List(..) => next()?.parse().map_err(|_err| "bad PLY face line")?,
            };
            for _ in 0..words_of {
                next()?;
            }
        }
        let k: usize = next()?.parse().map_err(|_err| "bad PLY face line")?;
        idx.clear();
        for _ in 0..k {
            idx.push(next()?.parse().map_err(|_err| "bad PLY face index")?);
        }
        add_face(&idx)?;
    }
    Ok(())
}

/// The binary faces from `r`: each property in turn, the index list
/// read, the others skipped by their size (a list's from its count).
fn binary_faces(r: &mut dyn Read, list: &FaceList, big: bool, add_face: &mut AddFace) -> Result<(), ReadError> {
    let take = |r: &mut dyn Read, kind: Scalar| -> Result<u64, ReadError> {
        let mut b = [0; 8];
        let b = b.get_mut(..kind.size()).unwrap_or_default();
        r.read_exact(b)?;
        kind.read_int(b, big).ok_or_else(|| "bad PLY face index".into())
    };
    let mut idx = vec![];
    for _ in 0..list.m {
        idx.clear();
        for (i, prop) in list.props.iter().enumerate() {
            match *prop {
                Prop::List(count, item) if i == list.index => {
                    for _ in 0..take(r, count)? {
                        idx.push(u32::try_from(take(r, item)?).map_err(|_err| "PLY face index out of range")?);
                    }
                }
                Prop::Value(_) | Prop::List(..) => skip_prop(r, prop, big)?,
            }
        }
        add_face(&idx)?;
    }
    Ok(())
}

/// Skips one binary property of `r`: a value's bytes, or a list's count
/// and as many items.
fn skip_prop(r: &mut dyn Read, prop: &Prop, big: bool) -> Result<(), ReadError> {
    let bytes = match *prop {
        Prop::Value(kind) => u64::try_from(kind.size()).unwrap_or(u64::MAX),
        Prop::List(count, item) => {
            let mut b = [0; 8];
            let b = b.get_mut(..count.size()).unwrap_or_default();
            r.read_exact(b)?;
            let k = count.read_int(b, big).ok_or("bad PLY list count")?;
            k.checked_mul(u64::try_from(item.size()).unwrap_or(u64::MAX))
                .ok_or("truncated file")?
        }
    };
    skip(r, bytes)
}

/// Skips `n` bytes of `r`; "truncated file" if it has fewer.
fn skip(r: &mut dyn Read, n: u64) -> Result<(), ReadError> {
    if io::copy(&mut r.take(n), &mut io::sink())? < n {
        return Err("truncated file".into());
    }
    Ok(())
}

/// The `i`-th word of a header line, empty if there is none.
fn word(line: &[String], i: usize) -> &str {
    line.get(i).map_or("", String::as_str)
}

fn ply_type(t: &str) -> Result<Scalar, String> {
    Scalar::from_ply(t).ok_or_else(|| format!("unsupported PLY type {t}"))
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use crate::{
        ReadOptions, load_cloud, parse_cloud_with_fields,
        test_support::{close, tmp},
    };

    // 9. .ply without faces -> a cloud, with its colors
    #[test]
    fn ply_cloud() {
        let ascii = b"ply\nformat ascii 1.0\ncomment x\nelement vertex 2\nproperty float x\nproperty float y\nproperty float z\nproperty uchar red\nproperty uchar green\nproperty uchar blue\nend_header\n0 0 0 255 0 0\n1 2 3 0 0 255\n";
        let c = load_cloud(&tmp("a.ply", ascii)).unwrap();
        assert_eq!(c.points.len(), 2);
        assert!(close(c.points[1], [1.0, 2.0, 3.0]));
        assert_eq!(c.colors.unwrap()[1], [0, 0, 255]);

        let mut bin = b"ply\nformat binary_little_endian 1.0\nelement vertex 2\nproperty double x\nproperty double y\nproperty double z\nend_header\n".to_vec();
        for v in [0.0_f64, 0.0, 0.0, 4.0, 5.0, 6.0] {
            bin.extend(v.to_le_bytes());
        }
        let c = load_cloud(&tmp("b.ply", &bin)).unwrap();
        assert!(close(c.points[1], [4.0, 5.0, 6.0]) && c.colors.is_none());
    }

    // faces with their own properties around the index list (MeshLab's
    // per-face colors, flags): the list is read, the rest skipped
    #[test]
    fn faces_with_extra_properties() {
        let head = "ply\nformat {f} 1.0\nelement vertex 4\nproperty float x\nproperty float y\nproperty float z\nelement face 2\nproperty ushort flags\nproperty list uchar int vertex_indices\nproperty uchar red\nproperty uchar green\nproperty uchar blue\nend_header\n";
        let mut bin = head.replace("{f}", "binary_little_endian").into_bytes();
        for v in [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 0.0] {
            bin.extend(v.to_le_bytes());
        }
        for face in [[0_i32, 1, 2], [0, 2, 3]] {
            bin.extend(7_u16.to_le_bytes());
            bin.push(3);
            bin.extend(face.iter().flat_map(|i| i.to_le_bytes()));
            bin.extend([255, 0, 0]);
        }
        let c = load_cloud(&tmp("face_rgb.ply", &bin)).unwrap();
        assert_eq!(c.faces, Some(vec![0, 1, 2, 0, 2, 3]), "binary");
        let ascii = head.replace("{f}", "ascii") + "0 0 0\n1 0 0\n1 1 0\n0 1 0\n7 3 0 1 2 255 0 0\n7 3 0 2 3 255 0 0\n";
        let c = load_cloud(&tmp("face_rgb_ascii.ply", ascii.as_bytes())).unwrap();
        assert_eq!(c.faces, Some(vec![0, 1, 2, 0, 2, 3]), "ascii");
    }

    // the faces before the vertices, or another element before either: the
    // same mesh as in the usual order, whole and welded, ascii and binary
    #[test]
    fn elements_in_any_order() {
        let k = 20_u16;
        let vertices: Vec<[f32; 3]> = (0..k * k).map(|i| [f32::from(i % k), f32::from(i.div_euclid(k)), 0.0]).collect();
        let k = u32::from(k);
        let tris: Vec<[u32; 3]> = (0..k - 1)
            .flat_map(|y| (0..k - 1).map(move |x| y * k + x))
            .flat_map(|i| [[i, i + 1, i + k + 1], [i, i + k + 1, i + k]])
            .collect();
        let vertex_head = format!(
            "element vertex {}\nproperty float x\nproperty float y\nproperty float z\n",
            vertices.len()
        );
        let face_head = format!("element face {}\nproperty list uchar int vertex_indices\n", tris.len());
        let other_head = "element material 2\nproperty uchar id\nproperty list uchar float values\n";
        let file = |format: &str, order: &[&str]| {
            let ascii = format == "ascii";
            let mut head = format!("ply\nformat {format} 1.0\n");
            let mut body = vec![];
            for part in order {
                match *part {
                    "vertex" => {
                        head += &vertex_head;
                        for v in &vertices {
                            if ascii {
                                body.extend(format!("{} {} {}\n", v[0], v[1], v[2]).bytes());
                            } else {
                                body.extend(v.iter().flat_map(|c| c.to_le_bytes()));
                            }
                        }
                    }
                    "face" => {
                        head += &face_head;
                        for t in &tris {
                            if ascii {
                                body.extend(format!("3 {} {} {}\n", t[0], t[1], t[2]).bytes());
                            } else {
                                body.push(3);
                                body.extend(t.iter().flat_map(|i| i.to_le_bytes()));
                            }
                        }
                    }
                    _ => {
                        head += other_head;
                        for id in [1_u8, 2] {
                            if ascii {
                                body.extend(format!("{id} 2 0.5 0.25\n").bytes());
                            } else {
                                body.extend([id, 2]);
                                body.extend([0.5_f32, 0.25].iter().flat_map(|v| v.to_le_bytes()));
                            }
                        }
                    }
                }
            }
            [(head + "end_header\n").into_bytes(), body].concat()
        };
        for format in ["ascii", "binary_little_endian"] {
            let usual = file(format, &["vertex", "face"]);
            for order in [
                &["face", "vertex"][..],
                &["other", "face", "vertex"],
                &["vertex", "other", "face"],
                &["face", "other", "vertex", "other"],
            ] {
                let moved = file(format, order);
                for triangles in [None, Some(50)] {
                    let opts = ReadOptions {
                        triangles,
                        ..ReadOptions::ALL
                    };
                    let expected = parse_cloud_with_fields(&usual, "ply", opts).unwrap();
                    let got = parse_cloud_with_fields(&moved, "ply", opts);
                    let same = got.as_ref().is_ok_and(|g| *g == expected);
                    assert!(same, "{format}, {order:?}, {triangles:?} triangles: {:?}", got.err());
                }
            }
        }
    }

    // a second list on the faces (MeshLab's per-wedge texcoord, after the
    // indices; or one before them): skipped, the indices read by their name
    #[test]
    fn faces_with_a_second_list() {
        let head = |f: &str, lists: &str| {
            format!(
                "ply\nformat {f} 1.0\nelement vertex 4\nproperty float x\nproperty float y\nproperty float z\nelement face 2\n{lists}end_header\n"
            )
        };
        let after = "property list uchar int vertex_indices\nproperty list uchar float texcoord\n";
        let before = "property list uchar float texcoord\nproperty list uchar int vertex_indices\n";
        let uv = [0.0_f32, 0.0, 1.0, 0.0, 1.0, 1.0];
        for (lists, uv_first) in [(after, false), (before, true)] {
            let mut bin = head("binary_little_endian", lists).into_bytes();
            for v in [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 0.0] {
                bin.extend(v.to_le_bytes());
            }
            let mut ascii = head("ascii", lists) + "0 0 0\n1 0 0\n1 1 0\n0 1 0\n";
            for face in [[0_i32, 1, 2], [0, 2, 3]] {
                let mut idx = vec![3];
                idx.extend(face.iter().flat_map(|i| i.to_le_bytes()));
                let mut tex = vec![6];
                tex.extend(uv.iter().flat_map(|v| v.to_le_bytes()));
                let (a, b) = if uv_first { (tex, idx) } else { (idx, tex) };
                bin.extend(a.iter().chain(&b));
                let (i, t) = (format!("3 {} {} {}", face[0], face[1], face[2]), "6 0 0 1 0 1 1".to_owned());
                ascii += &if uv_first { [t, i] } else { [i, t] }.join(" ");
                ascii.push('\n');
            }
            let c = load_cloud(&tmp("second_list.ply", &bin)).unwrap();
            assert_eq!(c.faces, Some(vec![0, 1, 2, 0, 2, 3]), "binary, texcoord first: {uv_first}");
            let c = load_cloud(&tmp("second_list_ascii.ply", ascii.as_bytes())).unwrap();
            assert_eq!(c.faces, Some(vec![0, 1, 2, 0, 2, 3]), "ascii, texcoord first: {uv_first}");
        }
    }
}

// }}}
