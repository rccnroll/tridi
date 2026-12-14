//! PCD: ascii, binary and `binary_compressed` (LZF), as PCL and `Open3D` write it.
//!
//! Read as a stream: ascii a line at a time, binary a point at a time.
//! `binary_compressed` holds one field after the other (all x, then all y,
//! ...), compressed with LZF: it's unpacked through a window of the last
//! 8 KiB (as far back as LZF copies from), each value going straight to
//! the point it belongs to, and the fields not kept skipped. The unpacked
//! block, which a lying header can make 88 times the file, never exists.

// ========================================== Imports ========================================== {{{

use std::{
    io::{BufRead, Read},
    mem, ptr,
};

use crate::{
    Cloud, Field, Lines, ReadError, ReadOptions, Scalar, ScalarField, key, named_fields, narrow, read_header,
    sample::{Reservoir, Sample, Slot},
    unpack_rgb,
};

// }}}

// ========================================= Constants ========================================= {{{

/// Most scalar fields read from one file. A short ascii row gives a NaN to
/// every field, so without a cap a header could multiply the file's size by
/// its number of fields.
const MAX_SCALARS: usize = 64;

/// How far back an LZF back reference reaches: 13 bits of offset.
const LZF_REACH: usize = 1 << 13;

/// The LZF window, past which its oldest bytes (but `LZF_REACH`) are dropped.
const LZF_WINDOW: usize = 1 << 16;

// }}}

// ============================================ PCD ============================================ {{{

/// The cloud in `r`, `len` bytes at most.
pub(crate) fn read(r: &mut dyn BufRead, len: usize, opts: ReadOptions) -> Result<(Cloud, Vec<ScalarField>), ReadError> {
    let (head, header_lines) = read_header(r, "DATA")?;
    let get = |k: &str| head.iter().find(|l| key(l) == k).and_then(|l| l.get(1..));
    let names = get("FIELDS").ok_or("PCD without FIELDS")?;
    let sizes = get("SIZE").ok_or("PCD without SIZE")?;
    let types = get("TYPE").ok_or("PCD without TYPE")?;
    let ones = vec!["1".to_owned(); names.len()];
    let counts = get("COUNT").unwrap_or(&ones);
    if sizes.len() != names.len() || types.len() != names.len() || counts.len() != names.len() {
        return Err("FIELDS, SIZE, TYPE and COUNT have different lengths".into());
    }
    let (fields, stride, columns) = header_fields(names, sizes, types, counts)?;
    let n: usize = if let Some(v) = get("POINTS") {
        v.first().and_then(|s| s.parse().ok()).ok_or("bad POINTS")?
    } else {
        let dim = |k| get(k).and_then(|v| v.first()?.parse::<usize>().ok()).unwrap_or(1);
        dim("WIDTH").checked_mul(dim("HEIGHT")).ok_or("bad WIDTH or HEIGHT")?
    };
    let field = |name: &str| fields.iter().find(|f| f.name == name);
    let (Some(fx), Some(fy), Some(fz)) = (field("x"), field("y"), field("z")) else {
        return Err("PCD without x y z fields".into());
    };
    let rgb = field("rgb").or_else(|| field("rgba"));
    let scalars = if opts.fields { scalar_columns(&fields) } else { vec![] };
    let budget = opts.most_points(rgb.is_some(), scalars.len());
    let sample = Sample::new(n, budget);
    // every point takes at least a byte: a header can't make us reserve
    // more than the file could hold
    let mut kept = Kept::new([fx, fy, fz], rgb, sample.most(n.min(len)));
    kept.scalars = scalars.into_iter().map(|f| (f, vec![])).collect();
    let sampled_from = match get("DATA").and_then(|v| v.first()).map_or("", String::as_str) {
        "ascii" => {
            // a body that ends early is read, so POINTS may lie: no `sample`
            let reservoir = Reservoir::new(budget);
            let mut lines = Lines::new(r, header_lines);
            let mut rows = 0;
            while rows < n {
                let Some(line) = lines.next_line()? else {
                    break;
                };
                if let Some(slot) = reservoir.slot(rows, kept.points.len()) {
                    kept.ascii_row(&line, columns, slot);
                }
                rows += 1;
            }
            reservoir.of(rows)
        }
        "binary" => {
            n.checked_mul(stride).ok_or("POINTS too large")?;
            // a row the file can't hold isn't given a buffer: COUNT can make
            // it any size
            if stride > len {
                return Err("PCD row longer than its file".into());
            }
            let mut row = vec![0; stride];
            for i in 0..n {
                r.read_exact(&mut row)?;
                if sample.keeps(i) {
                    kept.binary_row(&row);
                }
            }
            sample.of()
        }
        "binary_compressed" => {
            let total = n.checked_mul(stride).ok_or("POINTS too large")?;
            let mut word = [0; 4];
            r.read_exact(&mut word)?;
            let packed = u64::from(u32::from_le_bytes(word));
            r.read_exact(&mut word)?;
            if usize::try_from(u32::from_le_bytes(word)).ok() != Some(total) {
                return Err("binary_compressed size doesn't match POINTS".into());
            }
            let mut columns = FieldMajor::new(&fields, n, total, sample, &mut kept);
            lzf(&mut r.take(packed), &mut |b| columns.feed(b))?;
            if columns.left > 0 {
                return Err(corrupt());
            }
            sample.of()
        }
        mode => return Err(format!("unsupported DATA {mode}").into()),
    };
    let scalar_fields: Vec<&Field> = kept.scalars.iter().map(|(f, _)| *f).collect();
    let values = kept.scalars.iter_mut().map(|(_, v)| mem::take(v)).collect();
    let cloud = Cloud {
        points: kept.points,
        colors: kept.colors,
        faces: None,
        index: None,
        sampled_from,
    };
    Ok((cloud, named_fields(&scalar_fields, values)))
}

// }}}

// =========================================== Kept ============================================ {{{

/// The points kept and what they carry, filled a point at a time (ascii,
/// binary) or a field at a time (`binary_compressed`).
struct Kept<'f> {
    xyz: [&'f Field; 3],
    rgb: Option<&'f Field>,
    points: Vec<[f32; 3]>,
    colors: Option<Vec<[u8; 3]>>,
    /// each scalar field read, with its values
    scalars: Vec<(&'f Field, Vec<f32>)>,
}

impl<'f> Kept<'f> {
    fn new(xyz: [&'f Field; 3], rgb: Option<&'f Field>, cap: usize) -> Self {
        Self {
            xyz,
            rgb,
            points: Vec::with_capacity(cap),
            colors: rgb.map(|_| Vec::with_capacity(cap)),
            // no capacity reserved: a field's values exist only for rows
            // actually read (a short ascii row gives NaNs, hence the cap on
            // their number)
            scalars: vec![],
        }
    }

    /// An ascii row of `columns` words, put where `slot` says. A short row
    /// is still a point, NaN: dropped later, but counted, so the points
    /// after it keep their index in the file.
    fn ascii_row(&mut self, line: &str, columns: usize, slot: Slot) {
        let t: Vec<&str> = line.split_whitespace().collect();
        let t = if t.len() < columns { vec![] } else { t };
        let v = |f: &Field| t.get(f.col).and_then(|s| s.parse::<f32>().ok()).unwrap_or(f32::NAN);
        slot.put(&mut self.points, self.xyz.map(v));
        for (f, vals) in &mut self.scalars {
            slot.put(vals, v(f));
        }
        if let (Some(f), Some(cols)) = (self.rgb, &mut self.colors) {
            let word = t.get(f.col).copied().unwrap_or("");
            let bits = if f.kind.is_float() {
                word.parse::<f32>().map_or(0, f32::to_bits)
            } else {
                word.parse::<u32>().unwrap_or(0)
            };
            slot.put(cols, unpack_rgb(bits));
        }
    }

    /// A binary row: each field at its offset.
    fn binary_row(&mut self, row: &[u8]) {
        let at = |f: &Field| row.get(f.off..).unwrap_or_default();
        self.points.push(self.xyz.map(|f| value(f, at(f))));
        for (f, vals) in &mut self.scalars {
            vals.push(value(f, at(f)));
        }
        if let (Some(f), Some(cols)) = (self.rgb, &mut self.colors) {
            cols.push(unpack_rgb(rgb_bits(f, at(f))));
        }
    }

    /// What field `f` is to the points: looked up once per field, not per
    /// value.
    fn role(&self, f: &Field) -> Role {
        if let Some(axis) = self.xyz.iter().position(|x| ptr::eq(*x, f)) {
            Role::Axis(axis)
        } else if self.rgb.is_some_and(|c| ptr::eq(c, f)) {
            Role::Rgb
        } else if let Some(s) = self.scalars.iter().position(|(s, _)| ptr::eq(*s, f)) {
            Role::Scalar(s)
        } else {
            Role::Skip
        }
    }

    /// The value `b` of field `f`, whose role is `role`, for the `k`-th
    /// point kept, in a file read a field at a time: the first field read
    /// makes the point, the others fill it in.
    fn set(&mut self, f: &Field, role: Role, k: usize, b: &[u8]) {
        match role {
            Role::Axis(axis) => {
                if let Some(c) = slot(&mut self.points, k, [f32::NAN; 3]).and_then(|p| p.get_mut(axis)) {
                    *c = value(f, b);
                }
            }
            Role::Rgb => {
                if let Some(c) = self.colors.as_mut().and_then(|cols| slot(cols, k, unpack_rgb(0))) {
                    *c = unpack_rgb(rgb_bits(f, b));
                }
            }
            Role::Scalar(s) => {
                if let Some(v) = self.scalars.get_mut(s).and_then(|(_, vals)| slot(vals, k, f32::NAN)) {
                    *v = value(f, b);
                }
            }
            Role::Skip => {}
        }
    }
}

/// What a field is to the points kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    /// x, y or z: the coordinate it is
    Axis(usize),
    Rgb,
    /// the scalar field kept at that position
    Scalar(usize),
    /// not read
    Skip,
}

// }}}

// ======================================== Field-major ======================================== {{{

/// The unpacked bytes of a `binary_compressed` body, as they come: each
/// field's `n` values one after the other, then the next field's. Keeps
/// the values of the points `sample` keeps, of the fields `kept` reads.
struct FieldMajor<'a, 'f> {
    /// each field with its role, in the file's order
    fields: Vec<(&'f Field, Role)>,
    n: usize,
    sample: Sample,
    kept: &'a mut Kept<'f>,
    /// bytes still to come
    left: usize,
    /// where the next byte goes: field `f`, point `i`, byte `at` of its
    /// value; `k` points kept so far in this field
    f: usize,
    i: usize,
    at: usize,
    k: usize,
    /// the bytes of a value split between two feeds (a field's first
    /// value, if its COUNT is more)
    value: [u8; 8],
}

impl<'a, 'f> FieldMajor<'a, 'f> {
    fn new(fields: &'f [Field], n: usize, total: usize, sample: Sample, kept: &'a mut Kept<'f>) -> Self {
        Self {
            fields: fields.iter().map(|f| (f, kept.role(f))).collect(),
            n,
            sample,
            kept,
            left: total,
            f: 0,
            i: 0,
            at: 0,
            k: 0,
            value: [0; 8],
        }
    }

    /// Takes the next unpacked bytes; an error past the size the header
    /// gave. Whole values are read where they lie, a field not read is
    /// stepped over a run at a time; only a value split between two feeds
    /// is gathered first.
    fn feed(&mut self, mut b: &[u8]) -> Result<(), ReadError> {
        self.left = self.left.checked_sub(b.len()).ok_or_else(corrupt)?;
        while !b.is_empty() {
            let &(field, role) = self.fields.get(self.f).ok_or_else(corrupt)?;
            let (size, elem) = (field.kind.size(), field.kind.size() * field.count);
            if self.at == 0 && b.len() >= elem {
                // `i` is under `n`: the next field starts as soon as it reaches it
                let whole = b.len().div_euclid(elem).min(self.n - self.i);
                let (values, rest) = b.split_at(whole * elem);
                if role == Role::Skip {
                    self.i += whole;
                } else {
                    for v in values.chunks_exact(elem) {
                        self.put(field, role, v);
                    }
                }
                b = rest;
            } else {
                let (chunk, rest) = b.split_at(b.len().min(elem - self.at));
                if let (Some(dst), Some(src)) = (
                    self.value.get_mut(self.at..size.max(self.at).min(self.at + chunk.len())),
                    chunk.get(..size.saturating_sub(self.at).min(chunk.len())),
                ) {
                    dst.copy_from_slice(src);
                }
                self.at += chunk.len();
                b = rest;
                if self.at < elem {
                    continue;
                }
                self.at = 0;
                let value = self.value;
                self.put(field, role, &value);
            }
            if self.i == self.n {
                (self.f, self.i, self.k) = (self.f + 1, 0, 0);
            }
        }
        Ok(())
    }

    /// The value at the start of `b`, of point `i` of `field`.
    fn put(&mut self, field: &Field, role: Role, b: &[u8]) {
        if role != Role::Skip && self.sample.keeps(self.i) {
            self.kept.set(field, role, self.k, b);
            self.k += 1;
        }
        self.i += 1;
    }
}

// }}}

// ========================================== Helpers ========================================== {{{

/// LZF, as PCL uses it for `binary_compressed`: `inp` unpacked into `out`
/// about `LZF_WINDOW` bytes at a time. Only the last `LZF_REACH` bytes are
/// kept past that, all a back reference can copy from.
///
/// An instruction is a control byte and what it says follows:
/// - `000LLLLL` then L + 1 literal bytes;
/// - `LLLOOOOO` (L of 1..6) then the low byte of the offset: copy L + 2
///   bytes from `(OOOOO << 8) + low + 1` back;
/// - `111OOOOO`, then the length's rest (L = 7 + that byte), then the low
///   byte of the offset.
fn lzf(inp: &mut dyn BufRead, out: &mut dyn FnMut(&[u8]) -> Result<(), ReadError>) -> Result<(), ReadError> {
    let mut win: Vec<u8> = Vec::with_capacity(LZF_WINDOW + LZF_REACH + 264);
    // the bytes of `win` before this one are given already
    let mut given = 0;
    let mut flush = |win: &mut Vec<u8>, given: &mut usize| -> Result<(), ReadError> {
        if win.len() > LZF_WINDOW + LZF_REACH {
            out(win.get(*given..).unwrap_or_default())?;
            win.drain(..win.len() - LZF_REACH);
            *given = win.len();
        }
        Ok(())
    };
    let mut cut = [0; 33];
    loop {
        let buf = inp.fill_buf()?;
        let Some(&first) = buf.first() else {
            break;
        };
        // the whole instructions in the buffer, where they lie
        let mut used = 0;
        while let Some(&ctrl) = buf.get(used)
            && let Some(ins) = buf.get(used..used + lzf_len(ctrl))
        {
            unpack(ins, &mut win)?;
            used += ins.len();
            flush(&mut win, &mut given)?;
        }
        if used > 0 {
            inp.consume(used);
            continue;
        }
        // one cut by the buffer's end, gathered first
        let ins = cut.get_mut(..lzf_len(first)).unwrap_or_default();
        inp.read_exact(ins)?;
        unpack(ins, &mut win)?;
        flush(&mut win, &mut given)?;
    }
    out(win.get(given..).unwrap_or_default())
}

/// The bytes of the LZF instruction that starts with `ctrl`, `ctrl` too.
fn lzf_len(ctrl: u8) -> usize {
    match ctrl >> 5 {
        0 => usize::from(ctrl) + 2,
        7 => 3,
        _ => 2,
    }
}

/// Unpacks the whole LZF instruction `ins` at the end of `win`.
fn unpack(ins: &[u8], win: &mut Vec<u8>) -> Result<(), ReadError> {
    let (&ctrl, rest) = ins.split_first().ok_or_else(corrupt)?;
    let ctrl = usize::from(ctrl);
    if ctrl < 32 {
        win.extend_from_slice(rest);
        return Ok(());
    }
    let (len, low) = match *rest {
        [more, low] => ((ctrl >> 5) + usize::from(more), low),
        [low] => (ctrl >> 5, low),
        _ => return Err(corrupt()),
    };
    let len = len + 2;
    let back = ((ctrl & 0x1f) << 8) + usize::from(low) + 1;
    let from = win.len().checked_sub(back).ok_or_else(corrupt)?;
    if back >= len {
        win.extend_from_within(from..from + len);
    } else {
        for k in from..from + len {
            // byte by byte: the copy overlaps itself
            let b = *win.get(k).ok_or_else(corrupt)?;
            win.push(b);
        }
    }
    Ok(())
}

fn corrupt() -> ReadError {
    ReadError::from("corrupt binary_compressed data")
}

/// The value of field `f` at the start of `b`, NaN if `b` is short.
fn value(f: &Field, b: &[u8]) -> f32 {
    f.kind.read(b, false).map_or(f32::NAN, narrow)
}

/// The packed color of field `f` at the start of `b`: a 4-byte rgb is the
/// packed bits, whatever its TYPE says.
fn rgb_bits(f: &Field, b: &[u8]) -> u32 {
    if f.kind.size() == 4 {
        b.get(..4).and_then(|w| w.try_into().ok()).map_or(0, u32::from_le_bytes)
    } else {
        f.kind.read_int(b, false).and_then(|v| u32::try_from(v).ok()).unwrap_or(0)
    }
}

/// The `k`-th item of `v`, pushed as `empty` if `v` has `k` items: the
/// items come in order.
fn slot<T>(v: &mut Vec<T>, k: usize, empty: T) -> Option<&mut T> {
    if v.len() == k {
        v.push(empty);
    }
    v.get_mut(k)
}

/// The fields read as scalars: every one of a single value that isn't a
/// coordinate, the color or padding (a histogram has several values).
fn scalar_columns(fields: &[Field]) -> Vec<&Field> {
    fields
        .iter()
        .filter(|f| f.count == 1 && !matches!(f.name.as_str(), "x" | "y" | "z" | "rgb" | "rgba" | "_"))
        .take(MAX_SCALARS)
        .collect()
}

/// The FIELDS, SIZE, TYPE and COUNT lines as fields, with the bytes per
/// point (binary) and the columns per line (ascii).
fn header_fields(names: &[String], sizes: &[String], types: &[String], counts: &[String]) -> Result<(Vec<Field>, usize, usize), String> {
    let mut fields = vec![];
    let (mut off, mut col) = (0_usize, 0_usize);
    for (((name, size), ty), count) in names.iter().zip(sizes).zip(types).zip(counts) {
        let size: usize = size.parse().map_err(|_err| "bad SIZE")?;
        let count: usize = count.parse().ok().filter(|&c| c > 0).ok_or("bad COUNT")?;
        let kind = ty
            .chars()
            .next()
            .and_then(|t| Scalar::from_pcd(t, size))
            .ok_or_else(|| format!("unsupported TYPE {ty} SIZE {size}"))?;
        fields.push(Field {
            name: name.clone(),
            kind,
            count,
            off,
            col,
        });
        off = size.checked_mul(count).and_then(|b| off.checked_add(b)).ok_or("bad COUNT")?;
        col = col.checked_add(count).ok_or("bad COUNT")?;
    }
    Ok((fields, off, col))
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        load_cloud,
        test_support::{close, tmp},
    };
    use std::iter;

    #[test]
    fn pcd_binary_mixed_fields_and_nan() {
        // the motherboard scans: FIELDS Coord._Z x y z _ with a padding field of COUNT 4
        let mut b = b"FIELDS Coord._Z x y z _\nSIZE 4 4 4 4 1\nTYPE F F F F U\nCOUNT 1 1 1 1 4\nWIDTH 2\nHEIGHT 1\nPOINTS 2\nDATA binary\n"
            .to_vec();
        for p in [[9.0_f32, 1.0, 2.0, 3.0], [9.0, f32::NAN, 0.0, 0.0]] {
            for v in p {
                b.extend(v.to_le_bytes());
            }
            b.extend([0_u8; 4]);
        }
        let c = load_cloud(&tmp("mb.pcd", &b)).unwrap();
        assert_eq!(c.points.len(), 1, "the NaN point is dropped");
        assert!(close(c.points[0], [1.0, 2.0, 3.0]));
    }

    #[test]
    fn pcd_pcl_float_rgb() {
        let packed = f32::from_bits(0x00ff_8000);
        let s = format!("FIELDS x y z rgb\nSIZE 4 4 4 4\nTYPE F F F F\nPOINTS 1\nDATA ascii\n1 2 3 {packed:e}\n");
        let c = load_cloud(&tmp("pcl.pcd", s.as_bytes())).unwrap();
        assert_eq!(c.colors.unwrap()[0], [255, 128, 0]);
    }

    // a field-major body handed over in pieces of any size, values cut
    // between them: the same points, colors and fields as in one piece
    #[test]
    fn a_field_major_body_in_any_pieces() {
        let words = |s: &str| s.split(' ').map(str::to_owned).collect::<Vec<_>>();
        let (fields, _, _) = header_fields(
            &words("x h y d z l rgb"),
            &words("4 4 4 8 4 1 4"),
            &words("F F F F F U U"),
            &words("1 3 1 1 1 1 1"),
        )
        .unwrap();
        let n = 5_u8;
        let mut body = vec![];
        for f in &fields {
            for i in 0..n {
                let v = f64::from(i);
                match f.name.as_str() {
                    "x" => body.extend(narrow(v).to_le_bytes()),
                    "y" => body.extend(narrow(2.0 * v).to_le_bytes()),
                    "z" => body.extend(narrow(3.0 * v).to_le_bytes()),
                    "h" => body.extend([9_u8; 12]),
                    "d" => body.extend((v / 2.0).to_le_bytes()),
                    "l" => body.push(i),
                    _ => body.extend(u32::from(i).to_le_bytes()),
                }
            }
        }
        let read = |piece: usize| {
            let field = |name: &str| fields.iter().find(|f| f.name == name).unwrap();
            let mut kept = Kept::new([field("x"), field("y"), field("z")], Some(field("rgb")), 0);
            kept.scalars = scalar_columns(&fields).into_iter().map(|f| (f, vec![])).collect();
            let mut columns = FieldMajor::new(&fields, usize::from(n), body.len(), Sample::new(usize::from(n), None), &mut kept);
            for b in body.chunks(piece) {
                columns.feed(b).unwrap();
            }
            assert_eq!(columns.left, 0);
            let scalars: Vec<Vec<f32>> = kept.scalars.iter().map(|(_, v)| v.clone()).collect();
            (kept.points, kept.colors, scalars)
        };
        let whole = read(body.len());
        let i = |i: u8| f32::from(i);
        assert_eq!(whole.0, (0..n).map(|k| [i(k), 2.0 * i(k), 3.0 * i(k)]).collect::<Vec<_>>());
        assert_eq!(whole.1.as_ref().unwrap()[3], unpack_rgb(3));
        assert_eq!(whole.2, [(0..n).map(|k| i(k) / 2.0).collect::<Vec<_>>(), (0..n).map(i).collect()]);
        for piece in 1..body.len() {
            assert_eq!(read(piece), whole, "pieces of {piece} bytes");
        }
    }

    // the window keeps all a back reference reaches: 8192 bytes back, just
    // after the window dropped its old bytes
    #[test]
    fn lzf_reaches_8192_bytes_back_across_the_window() {
        let mut x = 1_u32;
        let mut noise = || {
            // a 32-bit LCG (Numerical Recipes): bytes LZF wouldn't repeat
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            x.to_le_bytes()[3]
        };
        // the first drop comes once more than LZF_WINDOW + LZF_REACH bytes are out
        let at = (LZF_WINDOW + LZF_REACH).next_multiple_of(32) + 32;
        let mut want: Vec<u8> = iter::repeat_with(&mut noise).take(at).collect();
        let copied = want[at - LZF_REACH..at - LZF_REACH + 264].to_vec();
        want.extend(copied);
        want.extend(iter::repeat_with(&mut noise).take(32 * 200));
        let mut packed = vec![];
        for run in want[..at].chunks(32) {
            packed.push(31);
            packed.extend(run);
        }
        // length 7 + 255 (+2), offset 8191 (+1)
        packed.extend([7 << 5 | 31, 255, 255]);
        for run in want[at + 264..].chunks(32) {
            packed.push(31);
            packed.extend(run);
        }
        let mut out = vec![];
        lzf(&mut packed.as_slice(), &mut |b| {
            out.extend_from_slice(b);
            Ok(())
        })
        .unwrap();
        assert!(out == want, "{} bytes out of {}", out.len(), want.len());
    }

    #[test]
    fn lzf_back_reference() {
        // "abcabcabc": literal "abc", then copy 6 bytes from 3 back (overlapping)
        let packed = [2, b'a', b'b', b'c', 4 << 5, 2]; // ctrl: length 4 (+2), offset high bits 0
        let mut out = vec![];
        lzf(&mut packed.as_slice(), &mut |b| {
            out.extend_from_slice(b);
            Ok(())
        })
        .unwrap();
        assert_eq!(out, b"abcabcabc");
    }
}

// }}}
