//! PLY: ascii and binary, vertices with optional colors, and an optional
//! face element (polygons fan-triangulated).

// ========================================== Imports ========================================== {{{

use crate::{Cloud, Field, FormatError, FormatResult, Scalar, ScalarField, key, named_fields, narrow, split_header};

// }}}

// ============================================ PLY ============================================ {{{

pub(crate) fn read(raw: &[u8]) -> FormatResult<(Cloud, Vec<ScalarField>)> {
    parse(raw).map_err(|reason| FormatError::Invalid { format: "PLY", reason })
}

/// The reader proper; the error is the reason the file is invalid.
fn parse(raw: &[u8]) -> Result<(Cloud, Vec<ScalarField>), String> {
    if !raw.starts_with(b"ply") {
        return Err("not a PLY file".into());
    }
    let (head, body) = split_header(raw, "end_header")?;
    let format = head.iter().find(|l| key(l) == "format").ok_or("PLY without format")?;
    let (ascii, big) = match word(format, 1) {
        "ascii" => (true, false),
        "binary_little_endian" => (false, false),
        "binary_big_endian" => (false, true),
        f => return Err(format!("unsupported PLY format {f}")),
    };
    // only the vertex element is read, so it has to come first
    let el = head.iter().position(|l| key(l) == "element").ok_or("PLY without elements")?;
    let vertex = head.get(el).map_or(&[][..], Vec::as_slice);
    if word(vertex, 1) != "vertex" {
        return Err("PLY whose first element isn't vertex".into());
    }
    let n: usize = word(vertex, 2).parse().map_err(|_err| "bad vertex count")?;
    let after = head.get(el + 1..).unwrap_or_default();
    let props: Vec<&Vec<String>> = after.iter().take_while(|l| key(l) == "property").collect();
    let (fields, stride, col) = vertex_fields(&props)?;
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
    let scalar_fields = scalar_columns(&fields);
    // uchar colors are 0..255, float ones 0..1
    let unit = |f: &Field, v: f64| if f.kind.is_float() { narrow(v) } else { narrow(v) / 255.0 };

    // capped by the file's size, as in pcd.rs
    let cap = n.min(body.len());
    let mut points = Vec::with_capacity(cap);
    let mut colors = rgb.map(|_| Vec::with_capacity(cap));
    // no capacity reserved: n comes from the header and a field costs a
    // float per row actually read. A row needs every property (ascii line or
    // binary bytes), so the fields grow with the file, not with the header
    let mut scalars: Vec<Vec<f32>> = scalar_fields.iter().map(|_| Vec::new()).collect();
    let mut push = |v: &dyn Fn(&Field) -> f64| {
        points.push([narrow(v(fx)), narrow(v(fy)), narrow(v(fz))]);
        if let (Some([r, g, b]), Some(cols)) = (rgb, &mut colors) {
            cols.push([unit(r, v(r)), unit(g, v(g)), unit(b, v(b))]);
        }
        for (f, vals) in scalar_fields.iter().zip(&mut scalars) {
            vals.push(narrow(v(f)));
        }
    };
    // faces: an optional `element face M` right after vertex, with an index
    // list among its properties
    let fel = el + 1 + props.len();
    let m: usize = match head.get(fel) {
        Some(l) if key(l) == "element" && word(l, 1) == "face" => word(l, 2).parse().map_err(|_err| "bad face count")?,
        _ => 0,
    };
    let list = face_list(&head, fel, m)?;
    let mut faces = list.as_ref().map(|_| Vec::with_capacity(m.min(body.len()) * 3));
    let mut add_face = |idx: &[u32]| -> Result<(), String> {
        if idx.iter().any(|&i| usize::try_from(i).map_or(true, |i| i >= n)) {
            return Err("PLY face index out of range".into());
        }
        if let (Some(f), Some((&first, rest))) = (faces.as_mut(), idx.split_first()) {
            // fan: polygons become triangles
            for w in rest.windows(2) {
                if let [a, b] = *w {
                    f.extend([first, a, b]);
                }
            }
        }
        Ok(())
    };

    if ascii {
        let text = String::from_utf8_lossy(body);
        let mut lines = text.lines().filter(|l| !l.trim().is_empty());
        for line in lines.by_ref().take(n) {
            let t: Vec<f64> = line.split_whitespace().map(|s| s.parse().unwrap_or(f64::NAN)).collect();
            if t.len() < col {
                return Err("PLY vertex line too short".into());
            }
            push(&|f: &Field| t.get(f.col).copied().unwrap_or(f64::NAN));
        }
        if let Some(list) = &list {
            ascii_faces(&mut lines, list, m, &mut add_face)?;
        }
    } else {
        let len = n.checked_mul(stride).ok_or("bad vertex count")?;
        let data = body.get(..len).ok_or("truncated file")?;
        for row in data.chunks_exact(stride) {
            push(&|f: &Field| row.get(f.off..).and_then(|b| f.kind.read(b, big)).unwrap_or(f64::NAN));
        }
        if let Some(list) = &list {
            binary_faces(body.get(len..).unwrap_or_default(), list, m, big, &mut add_face)?;
        }
    }
    let cloud = Cloud {
        points,
        colors,
        faces,
        index: None,
    };
    Ok((cloud, named_fields(&scalar_fields, scalars)))
}

// }}}

// ========================================== Helpers ========================================== {{{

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

/// How a face is laid out: its index list, and the face's other properties
/// before and after it (per-face colors, flags), which are skipped.
struct FaceList {
    count: Scalar,
    index: Scalar,
    before: Vec<Scalar>,
    after: Vec<Scalar>,
}

/// The face element's layout: None without faces. One of its properties
/// must be the index list; a second list is refused, there's no telling
/// which is the triangles.
fn face_list(head: &[Vec<String>], fel: usize, m: usize) -> Result<Option<FaceList>, String> {
    if m == 0 {
        return Ok(None);
    }
    let props = head.get(fel + 1..).unwrap_or_default().iter().take_while(|l| key(l) == "property");
    let (mut list, mut before, mut after) = (None, vec![], vec![]);
    for l in props {
        if word(l, 1) != "list" {
            let around = if list.is_some() { &mut after } else { &mut before };
            around.push(ply_type(word(l, 1))?);
        } else if list.is_some() {
            return Err("PLY face element with two lists".into());
        } else {
            list = Some((ply_type(word(l, 2))?, ply_type(word(l, 3))?));
        }
    }
    let Some((count, index)) = list else {
        return Err("PLY face element without an index list".into());
    };
    Ok(Some(FaceList {
        count,
        index,
        before,
        after,
    }))
}

/// `m` ascii face lines from `lines`, each a count then that many indices,
/// after the face's other properties before the list.
fn ascii_faces(
    lines: &mut dyn Iterator<Item = &str>,
    list: &FaceList,
    m: usize,
    add_face: &mut dyn FnMut(&[u32]) -> Result<(), String>,
) -> Result<(), String> {
    for line in lines.take(m) {
        let words = line.split_whitespace().skip(list.before.len());
        let t: Vec<u32> = words.map_while(|s| s.parse().ok()).collect();
        let (&k, rest) = t.split_first().ok_or("bad PLY face line")?;
        let k = usize::try_from(k).map_err(|_err| "bad PLY face line")?;
        add_face(rest.get(..k).ok_or("PLY face line too short")?)?;
    }
    Ok(())
}

/// `m` binary faces from `body`, each a count then that many indices, with
/// the bytes of the face's other properties around them.
fn binary_faces(
    mut body: &[u8],
    list: &FaceList,
    m: usize,
    big: bool,
    add_face: &mut dyn FnMut(&[u32]) -> Result<(), String>,
) -> Result<(), String> {
    /// The next `n` bytes of `body`.
    fn next<'a>(body: &mut &'a [u8], n: usize) -> Result<&'a [u8], String> {
        let (a, b) = body.split_at_checked(n).ok_or("truncated file")?;
        *body = b;
        Ok(a)
    }
    let take = |body: &mut &[u8], kind: Scalar| -> Result<u64, String> {
        kind.read_int(next(body, kind.size())?, big)
            .ok_or_else(|| "bad PLY face index".to_owned())
    };
    let bytes = |props: &[Scalar]| props.iter().map(|t| t.size()).sum::<usize>();
    let (before, after) = (bytes(&list.before), bytes(&list.after));
    let mut idx = vec![];
    for _ in 0..m {
        next(&mut body, before)?;
        let k = take(&mut body, list.count)?;
        idx.clear();
        for _ in 0..k {
            idx.push(u32::try_from(take(&mut body, list.index)?).map_err(|_err| "PLY face index out of range")?);
        }
        next(&mut body, after)?;
        add_face(&idx)?;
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
        load_cloud,
        test_support::{close, tmp},
    };

    // 9. .ply without faces -> a cloud, with its colors
    #[test]
    fn ply_cloud() {
        let ascii = b"ply\nformat ascii 1.0\ncomment x\nelement vertex 2\nproperty float x\nproperty float y\nproperty float z\nproperty uchar red\nproperty uchar green\nproperty uchar blue\nend_header\n0 0 0 255 0 0\n1 2 3 0 0 255\n";
        let c = load_cloud(&tmp("a.ply", ascii)).unwrap();
        assert_eq!(c.points.len(), 2);
        assert!(close(c.points[1], [1.0, 2.0, 3.0]));
        assert!(close(c.colors.unwrap()[1], [0.0, 0.0, 1.0]));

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
        // two lists: which one is the triangles isn't known
        let two = head
            .replace("{f}", "binary_little_endian")
            .replace("property uchar red", "property list uchar int texcoord");
        assert!(load_cloud(&tmp("two_lists.ply", two.as_bytes())).is_err(), "two lists");
    }
}

// }}}
