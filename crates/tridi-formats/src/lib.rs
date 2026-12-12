//! Point cloud readers: PCD (ascii, binary, `binary_compressed`), PLY with or
//! without faces, OFF/COFF, and the text formats xyz, xyzrgb, pts. Every byte
//! is untrusted: the readers are fuzzed (`fuzz/` in the repository), never
//! panic, and never allocate past what the file's size allows.

// ======================================= Lint Settings ======================================= {{{

#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        reason = "a test may panic: that is its failure"
    )
)]

// }}}

// ======================================== Sub-modules ======================================== {{{

mod off;
mod pcd;
mod ply;
#[cfg(test)]
mod test_support;
mod text;

// }}}

// ========================================== Imports ========================================== {{{

use std::{fs, io, path::Path};

// }}}

// ========================================== Errors =========================================== {{{

/// Why a file isn't a cloud we can read.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum FormatError {
    #[error("cannot read the file")]
    Io(#[source] io::Error),
    #[error("unsupported format: .{ext}")]
    Unsupported { ext: String },
    /// The file is the format its extension says, but broken or using a
    /// part of the format we don't read.
    #[error("not a valid {format} file: {reason}")]
    Invalid { format: &'static str, reason: String },
    #[error("no points read")]
    Empty,
}

pub type FormatResult<T> = Result<T, FormatError>;

// }}}

// =========================================== Cloud =========================================== {{{

/// A cloud read from a file, before any coloring.
#[derive(Debug, Clone, PartialEq)]
pub struct Cloud {
    pub points: Vec<[f32; 3]>,
    /// 0..1, one per point, only if the file has them
    pub colors: Option<Vec<[f32; 3]>>,
    /// triangles as index triples, for ply/off files that have faces
    pub faces: Option<Vec<u32>>,
    /// each point's record in the file, 0-based, when some were dropped
    /// (NaN points); None when `points` is the file's records in order
    pub index: Option<Vec<usize>>,
}

impl Cloud {
    /// The record in the file of the i-th point: what a reader of the file
    /// finds at that position.
    #[must_use]
    pub fn file_index(&self, i: usize) -> usize {
        self.index.as_ref().and_then(|ix| ix.get(i).copied()).unwrap_or(i)
    }
}

/// A numeric per-point column of a PCD or PLY file besides the coordinates
/// and the color (intensity, curvature, normals, ...), one value per point.
/// A value the file can't give (a bad word, a short row) is NaN.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub struct ScalarField {
    pub name: String,
    pub values: Vec<f32>,
}

/// Reads `path`, picking the reader from its extension (any case).
pub fn load_cloud(path: &Path) -> FormatResult<Cloud> {
    load_cloud_with_fields(path).map(|(c, _)| c)
}

/// Like [`load_cloud`], with the scalar fields of the file.
pub fn load_cloud_with_fields(path: &Path) -> FormatResult<(Cloud, Vec<ScalarField>)> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    parse_cloud_with_fields(&fs::read(path).map_err(FormatError::Io)?, &ext)
}

/// A cloud from a file's bytes, `ext` lowercase. What the fuzz targets call.
pub fn parse_cloud(raw: &[u8], ext: &str) -> FormatResult<Cloud> {
    parse_cloud_with_fields(raw, ext).map(|(c, _)| c)
}

/// Like [`parse_cloud`], with the scalar fields of the file (PCD and PLY
/// only: the other formats have none). Each field has one value per point
/// kept, in the same order.
pub fn parse_cloud_with_fields(raw: &[u8], ext: &str) -> FormatResult<(Cloud, Vec<ScalarField>)> {
    let (mut c, mut fields) = match ext {
        "pcd" => pcd::read(raw)?,
        "ply" => ply::read(raw)?,
        "off" => (off::read(raw)?, vec![]),
        "xyz" | "xyzrgb" | "pts" => (text::read(raw, ext), vec![]),
        _ => return Err(FormatError::Unsupported { ext: ext.to_owned() }),
    };
    // NaNs: PCL organized clouds mark missing points that way (a mesh keeps
    // them, or its indices would shift)
    let keep: Vec<bool> = c.points.iter().map(|p| p.iter().all(|v| v.is_finite())).collect();
    if c.faces.is_none() && keep.contains(&false) {
        c.index = Some(keep.iter().enumerate().filter(|(_, kept)| **kept).map(|(i, _)| i).collect());
        retain_kept(&mut c.points, &keep);
        if let Some(cols) = &mut c.colors {
            retain_kept(cols, &keep);
        }
        for f in &mut fields {
            retain_kept(&mut f.values, &keep);
        }
    }
    if c.points.is_empty() {
        return Err(FormatError::Empty);
    }
    Ok((c, fields))
}

/// The columns `fields` as named scalar fields, one per `values`.
pub(crate) fn named_fields(fields: &[&Field], values: Vec<Vec<f32>>) -> Vec<ScalarField> {
    fields
        .iter()
        .zip(values)
        .map(|(f, values)| ScalarField {
            name: f.name.clone(),
            values,
        })
        .collect()
}

/// Keeps the items whose flag in `keep` is set.
fn retain_kept<T>(v: &mut Vec<T>, keep: &[bool]) {
    let mut k = keep.iter();
    v.retain(|_| k.next().is_some_and(|&kept| kept));
}

// }}}

// ========================================== Scalar =========================================== {{{

/// A binary scalar type of PCD and PLY, checked when the header is read: a
/// reader never meets a type or size it doesn't know.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Scalar {
    F32,
    F64,
    U8,
    U16,
    U32,
    U64,
    I8,
    I16,
    I32,
    I64,
}

impl Scalar {
    /// PCD's TYPE letter (F, U, I) and SIZE in bytes.
    pub(crate) fn from_pcd(ty: char, size: usize) -> Option<Self> {
        Some(match (ty, size) {
            ('F', 4) => Self::F32,
            ('F', 8) => Self::F64,
            ('U', 1) => Self::U8,
            ('U', 2) => Self::U16,
            ('U', 4) => Self::U32,
            ('U', 8) => Self::U64,
            ('I', 1) => Self::I8,
            ('I', 2) => Self::I16,
            ('I', 4) => Self::I32,
            ('I', 8) => Self::I64,
            _ => return None,
        })
    }

    /// PLY's type name, either spelling.
    pub(crate) fn from_ply(name: &str) -> Option<Self> {
        Some(match name {
            "char" | "int8" => Self::I8,
            "uchar" | "uint8" => Self::U8,
            "short" | "int16" => Self::I16,
            "ushort" | "uint16" => Self::U16,
            "int" | "int32" => Self::I32,
            "uint" | "uint32" => Self::U32,
            "float" | "float32" => Self::F32,
            "double" | "float64" => Self::F64,
            _ => return None,
        })
    }

    /// Bytes per value.
    pub(crate) fn size(self) -> usize {
        match self {
            Self::U8 | Self::I8 => 1,
            Self::U16 | Self::I16 => 2,
            Self::F32 | Self::U32 | Self::I32 => 4,
            Self::F64 | Self::U64 | Self::I64 => 8,
        }
    }

    pub(crate) fn is_float(self) -> bool {
        matches!(self, Self::F32 | Self::F64)
    }

    /// The value at the start of `b`, little- or big-endian; None if `b` is
    /// shorter than the type.
    pub(crate) fn read(self, b: &[u8], big: bool) -> Option<f64> {
        macro_rules! rd {
            ($t:ty) => {{
                let a = b.get(..size_of::<$t>())?.try_into().ok()?;
                if big { <$t>::from_be_bytes(a) } else { <$t>::from_le_bytes(a) }
            }};
        }
        Some(match self {
            Self::F32 => f64::from(rd!(f32)),
            Self::F64 => rd!(f64),
            Self::U8 => f64::from(rd!(u8)),
            Self::U16 => f64::from(rd!(u16)),
            Self::U32 => f64::from(rd!(u32)),
            Self::I8 => f64::from(rd!(i8)),
            Self::I16 => f64::from(rd!(i16)),
            Self::I32 => f64::from(rd!(i32)),
            #[expect(
                clippy::as_conversions,
                clippy::cast_precision_loss,
                reason = "a coordinate or a color: past 2^53 it was never exact"
            )]
            Self::U64 => rd!(u64) as f64,
            #[expect(
                clippy::as_conversions,
                clippy::cast_precision_loss,
                reason = "a coordinate or a color: past 2^53 it was never exact"
            )]
            Self::I64 => rd!(i64) as f64,
        })
    }

    /// The integer at the start of `b` (a PLY list count or index); None if
    /// `b` is too short, the type is a float, or the value is negative.
    pub(crate) fn read_int(self, b: &[u8], big: bool) -> Option<u64> {
        macro_rules! rd {
            ($t:ty) => {{
                let a = b.get(..size_of::<$t>())?.try_into().ok()?;
                if big { <$t>::from_be_bytes(a) } else { <$t>::from_le_bytes(a) }
            }};
        }
        match self {
            Self::F32 | Self::F64 => None,
            Self::U8 => Some(u64::from(rd!(u8))),
            Self::U16 => Some(u64::from(rd!(u16))),
            Self::U32 => Some(u64::from(rd!(u32))),
            Self::U64 => Some(rd!(u64)),
            Self::I8 => u64::try_from(rd!(i8)).ok(),
            Self::I16 => u64::try_from(rd!(i16)).ok(),
            Self::I32 => u64::try_from(rd!(i32)).ok(),
            Self::I64 => u64::try_from(rd!(i64)).ok(),
        }
    }
}

// }}}

// ========================================== Header =========================================== {{{

/// One field of a point, as the header declares it.
pub(crate) struct Field {
    pub(crate) name: String,
    pub(crate) kind: Scalar,
    pub(crate) count: usize,
    /// byte offset within a point (binary) and first column (ascii)
    pub(crate) off: usize,
    pub(crate) col: usize,
}

/// The first word of a header line.
pub(crate) fn key(line: &[String]) -> &str {
    line.first().map_or("", String::as_str)
}

/// Splits `raw` after the header line that starts with `last`; returns the
/// header lines (comments dropped) and the body. The error is the reason,
/// for the reader's `FormatError::Invalid`.
pub(crate) fn split_header<'a>(raw: &'a [u8], last: &str) -> Result<(Vec<Vec<String>>, &'a [u8]), String> {
    const MAX_HEADER: usize = 64 * 1024;
    let mut lines = vec![];
    let mut off = 0;
    for line in raw.split_inclusive(|&b| b == b'\n') {
        off += line.len();
        let words: Vec<String> = String::from_utf8_lossy(line).split_whitespace().map(str::to_owned).collect();
        let k = key(&words);
        if k.is_empty() || k.starts_with('#') || k == "comment" || k == "obj_info" {
            continue;
        }
        let done = k == last;
        lines.push(words);
        if done {
            return Ok((lines, raw.get(off..).unwrap_or_default()));
        }
        if off > MAX_HEADER {
            break;
        }
    }
    Err(format!("no {last} line: not a valid header"))
}

// }}}

// ========================================== Helpers ========================================== {{{

/// f64 to f32, rounding: what the GPU gets.
pub(crate) fn narrow(v: f64) -> f32 {
    #[expect(clippy::as_conversions, clippy::cast_possible_truncation, reason = "rounding to f32 is the point")]
    let v = v as f32;
    v
}

/// rgb packed in 32 bits (PCL writes it as a float, `Open3D` as U4) -> 0..1
pub(crate) fn unpack_rgb(bits: u32) -> [f32; 3] {
    let c = |s: u32| f32::from(u8::try_from((bits >> s) & 255).unwrap_or(0)) / 255.0;
    [c(16), c(8), c(0)]
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::tmp;
    use std::env;

    #[test]
    fn pcd_fields_besides_xyz_and_color() {
        let s = "FIELDS x y z rgb intensity curvature\nSIZE 4 4 4 4 4 4\nTYPE F F F U F F\nCOUNT 1 1 1 1 1 1\nPOINTS 2\nDATA ascii\n0 0 0 0 7 0.5\n1 1 1 0 9 0.25\n";
        let (c, f) = parse_cloud_with_fields(s.as_bytes(), "pcd").unwrap();
        assert_eq!(c.points.len(), 2);
        assert_eq!(f.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["intensity", "curvature"]);
        assert_eq!(f[0].values, [7.0, 9.0]);
    }

    #[test]
    fn pcd_multi_count_field_skipped() {
        // FPFH-style histograms (COUNT > 1) are not a per-point scalar
        let s = "FIELDS x y z h\nSIZE 4 4 4 4\nTYPE F F F F\nCOUNT 1 1 1 3\nPOINTS 1\nDATA ascii\n0 0 0 1 2 3\n";
        assert_eq!(parse_cloud_with_fields(s.as_bytes(), "pcd").unwrap().1, vec![]);
    }

    #[test]
    fn ply_fields_and_normals_as_fields() {
        let s = "ply\nformat ascii 1.0\nelement vertex 1\nproperty float x\nproperty float y\nproperty float z\nproperty float nx\nproperty float ny\nproperty float nz\nproperty uchar red\nproperty uchar green\nproperty uchar blue\nproperty float quality\nend_header\n0 0 0 0 0 1 255 0 0 0.5\n";
        let (_, f) = parse_cloud_with_fields(s.as_bytes(), "ply").unwrap();
        assert_eq!(f.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["nx", "ny", "nz", "quality"]);
        assert_eq!(f[2].values, [1.0]);
    }

    #[test]
    fn field_nan_rows_dropped_with_points() {
        let s = "FIELDS x y z intensity\nSIZE 4 4 4 4\nTYPE F F F F\nPOINTS 3\nDATA ascii\n0 0 0 1\nnan 0 0 2\n1 1 1 3\n";
        let (c, f) = parse_cloud_with_fields(s.as_bytes(), "pcd").unwrap();
        assert_eq!((c.points.len(), f[0].values.clone()), (2, vec![1.0, 3.0]));
    }

    #[test]
    fn pcd_binary_mixed_size_fields() {
        // a U1 and an F4 field after the coordinates, one of the points NaN
        let mut b = b"FIELDS x y z label intensity\nSIZE 4 4 4 1 4\nTYPE F F F U F\nPOINTS 3\nDATA binary\n".to_vec();
        for (p, label, i) in [([0.0_f32; 3], 3_u8, 0.5_f32), ([f32::NAN; 3], 4, 1.5), ([1.0; 3], 200, 2.5)] {
            for v in p {
                b.extend(v.to_le_bytes());
            }
            b.push(label);
            b.extend(i.to_le_bytes());
        }
        let (c, f) = parse_cloud_with_fields(&b, "pcd").unwrap();
        assert_eq!(c.points.len(), 2);
        assert_eq!(f[0].name, "label");
        assert_eq!(f[0].values, [3.0, 200.0]);
        assert_eq!(f[1].values, [0.5, 2.5]);
    }

    #[test]
    fn ply_binary_little_endian_fields() {
        let mut b = b"ply\nformat binary_little_endian 1.0\nelement vertex 2\nproperty float x\nproperty float y\nproperty float z\nproperty uchar red\nproperty uchar green\nproperty uchar blue\nproperty uchar alpha\nproperty int label\nproperty double quality\nend_header\n".to_vec();
        for (label, q) in [(-5_i32, 0.25_f64), (7, 4.0)] {
            for v in [1.0_f32, 2.0, 3.0] {
                b.extend(v.to_le_bytes());
            }
            b.extend([9_u8; 4]);
            b.extend(label.to_le_bytes());
            b.extend(q.to_le_bytes());
        }
        let (c, f) = parse_cloud_with_fields(&b, "ply").unwrap();
        assert!(c.colors.is_some());
        assert_eq!(f.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["label", "quality"]);
        assert_eq!(f[0].values, [-5.0, 7.0]);
        assert_eq!(f[1].values, [0.25, 4.0]);
    }

    #[test]
    fn many_binary_fields_over_a_tiny_body_are_errors() {
        // a header can't make the reader reserve per field and declared point
        let k = 20_000;
        let ply = format!(
            "ply\nformat binary_little_endian 1.0\nelement vertex 500000\nproperty float x\nproperty float y\nproperty float z\n{}end_header\n",
            "property float q\n".repeat(k)
        );
        let mut b = ply.into_bytes();
        b.extend([0_u8; 100]);
        parse_cloud_with_fields(&b, "ply").unwrap_err();
        let pcd = format!(
            "FIELDS x y z {}\nSIZE 4 4 4 {}\nTYPE F F F {}\nPOINTS 500000\nDATA binary\n",
            "q ".repeat(k),
            "4 ".repeat(k),
            "F ".repeat(k)
        );
        let mut b = pcd.into_bytes();
        b.extend([0_u8; 100]);
        parse_cloud_with_fields(&b, "pcd").unwrap_err();
    }

    #[test]
    fn scalar_fields_are_capped() {
        // a short ascii row is a point of all-NaN fields, so a header can
        // multiply the file's size by its field count: the count is capped
        let n = 100;
        let names: Vec<String> = (0..n).map(|i| format!("f{i}")).collect();
        let sizes = vec!["4"; n + 3].join(" ");
        let s = format!(
            "FIELDS x y z {}\nSIZE {sizes}\nTYPE {}\nPOINTS 1\nDATA ascii\n{}\n",
            names.join(" "),
            vec!["F"; n + 3].join(" "),
            vec!["1"; n + 3].join(" ")
        );
        let (_, f) = parse_cloud_with_fields(s.as_bytes(), "pcd").unwrap();
        assert_eq!(f.len(), 64);
    }

    #[test]
    fn errors_say_what_failed() {
        assert!(matches!(parse_cloud(b"1 2 3", "md"), Err(FormatError::Unsupported { ext }) if ext == "md"));
        assert!(matches!(parse_cloud(b"hello\n", "xyz"), Err(FormatError::Empty)));
        assert!(matches!(
            parse_cloud(b"ply\n", "ply"),
            Err(FormatError::Invalid { format: "PLY", .. })
        ));
        let missing = env::temp_dir().join("tridi-no-such-file.pcd");
        assert!(matches!(load_cloud(&missing), Err(FormatError::Io(_))));
    }

    // found by `cargo fuzz` (fuzz/): each panicked or asked for exabytes
    #[test]
    fn lying_headers_are_errors() {
        let pcd = b"FIELDS x y z rgb\nSIZE 4 4 4 4\nTYPE F F F U\nCOUNT 1 1 1 0\nPOINTS 1\nDATA ascii\n0 0 0\n";
        parse_cloud(pcd, "pcd").unwrap_err();
        let pcd = b"FIELDS x y z\nSIZE 4 4 4\nTYPE F F F\nPOINTS 999999999999999999\nDATA ascii\n0 0 0\n";
        assert_eq!(parse_cloud(pcd, "pcd").unwrap().points.len(), 1);
        let ply = b"ply\nformat ascii 1.0\nelement vertex 999999999999999999\nproperty float x\nproperty float y\nproperty float z\n\
                    element face 999999999999999999\nproperty list uchar int vertex_indices\nend_header\n0 0 0\n";
        assert!(parse_cloud(ply, "ply").is_ok_and(|c| c.points.len() == 1));
        parse_cloud(b"OFF\n999999999999999999 999999999999999999 0\n0 0 0\n", "off").unwrap_err();
    }

    // 6. unreadable file -> an error, not an empty window
    #[test]
    fn unreadable_is_error() {
        load_cloud(&tmp("bad.pcd", b"not a point cloud\n")).unwrap_err();
        load_cloud(&tmp("bad.ply", b"not a point cloud\n")).unwrap_err();
        load_cloud(&tmp("empty.xyz", b"hello\n")).unwrap_err();
        load_cloud(&tmp("x.foo", b"1 2 3\n")).unwrap_err();
        // truncated binary and garbage LZF must not panic
        let mut b = b"FIELDS x y z\nSIZE 4 4 4\nTYPE F F F\nPOINTS 10\nDATA binary\n".to_vec();
        b.extend([0_u8; 20]);
        load_cloud(&tmp("short.pcd", &b)).unwrap_err();
        let mut z = b"FIELDS x y z\nSIZE 4 4 4\nTYPE F F F\nPOINTS 2\nDATA binary_compressed\n".to_vec();
        z.extend(8_u32.to_le_bytes());
        z.extend(24_u32.to_le_bytes());
        z.extend([0xff; 8]);
        load_cloud(&tmp("lzf.pcd", &z)).unwrap_err();
    }

    const HEAD: &str = "VERSION .7\nFIELDS x y z\nSIZE 4 4 4\nTYPE F F F\nCOUNT 1 1 1\n";

    #[test]
    fn nan_rows_keep_their_file_index() {
        let pcd = format!("{HEAD}WIDTH 4\nHEIGHT 1\nPOINTS 4\nDATA ascii\n0 0 0\nnan nan nan\n1 1 1\n2 2 2\n");
        let c = parse_cloud(pcd.as_bytes(), "pcd").unwrap();
        assert_eq!(c.points.len(), 3);
        assert_eq!([c.file_index(0), c.file_index(1), c.file_index(2)], [0, 2, 3]);
    }

    #[test]
    fn short_ascii_pcd_row_still_counts() {
        let pcd = format!("{HEAD}WIDTH 3\nHEIGHT 1\nPOINTS 3\nDATA ascii\n0 0 0\n5\n2 2 2\n");
        let c = parse_cloud(pcd.as_bytes(), "pcd").unwrap();
        assert_eq!(c.points.len(), 2);
        assert_eq!(c.file_index(1), 2);
    }

    #[test]
    fn no_drops_no_index() {
        let c = parse_cloud(b"0 0 0\n1 1 1\n", "xyz").unwrap();
        assert!(c.index.is_none());
        assert_eq!(c.file_index(1), 1);
    }

    #[test]
    fn short_row_without_its_color_is_counted_not_drawn() {
        let pcd = "VERSION .7\nFIELDS x y z rgb\nSIZE 4 4 4 4\nTYPE F F F U\nCOUNT 1 1 1 1\nWIDTH 3\nHEIGHT 1\nPOINTS 3\nDATA ascii\n0 0 0 255\n1 2 3\n2 2 2 255\n";
        let c = parse_cloud(pcd.as_bytes(), "pcd").unwrap();
        assert_eq!(c.points.len(), 2);
        assert_eq!(c.file_index(1), 2);
    }
}

// }}}
