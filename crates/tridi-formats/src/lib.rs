//! Point cloud readers: PCD (ascii, binary, `binary_compressed`), PLY with or
//! without faces, OFF/COFF, and the text formats xyz, xyzrgb, pts. Every byte
//! is untrusted: the readers are fuzzed (`fuzz/` in the repository) and never
//! panic.
//!
//! A file is read as a stream, a record at a time (OFF, small, whole): what
//! stays in memory is the cloud kept, not the file. That cloud is bounded by
//! the file's size, a byte per point at least, with one exception: LZF
//! (`binary_compressed` PCD) unpacks up to 88 bytes per byte. A budgeted
//! read ([`ReadOptions::points`], [`ReadOptions::bytes`]) bounds it in
//! every case.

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

mod mesh;
mod off;
mod pcd;
mod ply;
mod sample;
#[cfg(test)]
mod test_support;
mod text;
mod weld;

// for tridi's own mesh readers; not part of the semver promise
#[doc(hidden)]
pub use mesh::{Obj, Stl, load_obj, load_stl, parse_obj, parse_stl};
#[doc(hidden)]
pub use weld::{Weld, Welded};

// }}}

// ========================================== Imports ========================================== {{{

use std::{
    borrow::Cow,
    fs::{File, OpenOptions},
    io::{self, BufRead, BufReader, Cursor, ErrorKind, Read, Seek},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

// }}}

// ========================================= Constants ========================================= {{{

/// The longest line a text reader takes, its newline aside. The longest
/// real ones are ascii records: a PCD of PCL's largest descriptor (shape
/// context, 1980 floats, about 24 KB) or a PLY face of a thousand-sided
/// polygon (about 8 KB); a header line is shorter still. 1 MiB is forty
/// times the longest, and what a reader holds at most for a line.
const MAX_LINE: usize = 1 << 20;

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

/// Why a reader stopped: the stream failed, or the file is invalid (the
/// reason). A file that ends too soon is invalid: "truncated file".
#[derive(Debug)]
pub(crate) enum ReadError {
    Io(io::Error),
    Invalid(String),
}

impl ReadError {
    /// The error of a reader of `format`.
    pub(crate) fn of(self, format: &'static str) -> FormatError {
        match self {
            Self::Io(e) => FormatError::Io(e),
            Self::Invalid(reason) => FormatError::Invalid { format, reason },
        }
    }
}

impl From<io::Error> for ReadError {
    fn from(e: io::Error) -> Self {
        if e.kind() == ErrorKind::UnexpectedEof {
            Self::Invalid("truncated file".into())
        } else {
            Self::Io(e)
        }
    }
}

impl From<String> for ReadError {
    fn from(reason: String) -> Self {
        Self::Invalid(reason)
    }
}

impl From<&str> for ReadError {
    fn from(reason: &str) -> Self {
        Self::Invalid(reason.to_owned())
    }
}

// }}}

// =========================================== Cloud =========================================== {{{

/// A cloud read from a file, before any coloring. Fields may be added in a
/// minor release: outside this crate, start from [`Cloud::default`] (no
/// points) and set the fields.
#[non_exhaustive]
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Cloud {
    pub points: Vec<[f32; 3]>,
    /// sRGB red, green and blue bytes, one per point, only if the file
    /// has them
    pub colors: Option<Vec<[u8; 3]>>,
    /// triangles as index triples, for ply/off files that have faces
    pub faces: Option<Vec<u32>>,
    /// each point's record in the file, 0-based, when some were dropped
    /// (NaN points); None when `points` is the file's records in order, or
    /// a sample of them
    pub index: Option<Vec<usize>>,
    /// how many records the file holds when `points` is a sample of them
    /// ([`ReadOptions::points`]); None when every record was read
    pub sampled_from: Option<usize>,
}

impl Cloud {
    /// The record in the file of the i-th point: what a reader of the file
    /// finds at that position. None in a sample, which doesn't keep it.
    #[must_use]
    pub fn file_index(&self, i: usize) -> Option<usize> {
        if self.sampled_from.is_some() {
            return None;
        }
        Some(self.index.as_ref().and_then(|ix| ix.get(i).copied()).unwrap_or(i))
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

/// What a read keeps of a file. Start from [`ReadOptions::ALL`] and set
/// the fields wanted: it is `#[non_exhaustive]`, so a field added later
/// breaks no caller.
///
/// ```
/// let mut thumbnail = tridi_formats::ReadOptions::ALL;
/// thumbnail.points = Some(1_000_000);
/// thumbnail.fields = false;
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReadOptions {
    /// At most about this many points, spread over the whole cloud; None
    /// for all. Enough to draw it small (a thumbnail), or to keep a huge
    /// scan in memory (the window). A file with fewer is read whole, as
    /// without a budget; a sample says so ([`Cloud::sampled_from`]), has no
    /// [`Cloud::index`], and its order may not be the file's. Not for a
    /// mesh (PLY or OFF with faces): its faces need their vertices.
    pub points: Option<usize>,
    /// At most about this many bytes of points, by what the cloud holds of
    /// each: 12 for its position, 3 for its color, 4 for each scalar field
    /// read (normals are three). A cloud whose points carry more keeps
    /// fewer of them, sampled as with `points`; with both, the fewer.
    /// None for no such bound. Not for a mesh, as `points`.
    pub bytes: Option<usize>,
    /// Whether to read the scalar fields ([`ScalarField`]).
    pub fields: bool,
    /// Of a mesh (PLY or OFF with faces), past this many triangles the mesh
    /// is welded onto a grid as it is read, to a quarter to all of this
    /// many: every vertex moved to the first of its cell, the triangles left
    /// with three corners kept, once. What it covers stays covered, in
    /// memory set by the budget (and 4 bytes per vertex), not by the file.
    /// None reads every triangle.
    /// A welded mesh says so ([`Cloud::sampled_from`]: the file's vertices),
    /// and has no scalar fields.
    pub triangles: Option<usize>,
}

impl ReadOptions {
    /// Every point, every field.
    pub const ALL: Self = Self {
        points: None,
        bytes: None,
        fields: true,
        triangles: None,
    };

    /// The most points to keep of a cloud whose points have a color or
    /// not, and `fields` scalar fields read: `points`, or fewer if they'd
    /// hold more than `bytes`. None for every point.
    pub(crate) fn most_points(self, colors: bool, fields: usize) -> Option<usize> {
        let color = if colors { size_of::<[u8; 3]>() } else { 0 };
        let point = size_of::<[f32; 3]>() + color + fields.saturating_mul(size_of::<f32>());
        let by_bytes = self.bytes.map(|b| b.div_euclid(point).max(1));
        match (self.points, by_bytes) {
            (Some(p), Some(b)) => Some(p.min(b)),
            (p, b) => p.or(b),
        }
    }
}

/// Reads `path`, picking the reader from its extension (any case).
pub fn load_cloud(path: &Path) -> FormatResult<Cloud> {
    load_cloud_with_fields(path, ReadOptions::ALL).map(|(c, _)| c)
}

/// Like [`load_cloud`], with the scalar fields of the file, and what
/// `opts` keeps. The file is read as a stream, never whole; it must be a
/// regular file ([`open_file`]).
pub fn load_cloud_with_fields(path: &Path, opts: ReadOptions) -> FormatResult<(Cloud, Vec<ScalarField>)> {
    const BUFFER: usize = 1 << 16;
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let f = open_file(path).map_err(FormatError::Io)?;
    let len = f.metadata().map_err(FormatError::Io)?.len();
    read_cloud(&mut BufReader::with_capacity(BUFFER, f), len, &ext, opts)
}

/// The regular file at `path`, opened for reading; an error, at once, for
/// anything else. Opened without blocking, then asked what it is: a pipe
/// or a device named like a cloud would otherwise wait for a writer, or
/// never end.
pub fn open_file(path: &Path) -> io::Result<File> {
    let f = OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path)?;
    if !f.metadata()?.is_file() {
        return Err(io::Error::new(ErrorKind::InvalidInput, "not a regular file"));
    }
    Ok(f)
}

/// A cloud from a file's bytes, `ext` lowercase.
pub fn parse_cloud(raw: &[u8], ext: &str) -> FormatResult<Cloud> {
    parse_cloud_with_fields(raw, ext, ReadOptions::ALL).map(|(c, _)| c)
}

/// Like [`parse_cloud`], with the scalar fields of the file (PCD and PLY
/// only: the other formats have none), and what `opts` keeps. Each field
/// has one value per point kept, in the same order. What the fuzz targets
/// call.
pub fn parse_cloud_with_fields(raw: &[u8], ext: &str, opts: ReadOptions) -> FormatResult<(Cloud, Vec<ScalarField>)> {
    let len = u64::try_from(raw.len()).unwrap_or(u64::MAX);
    read_cloud(&mut Cursor::new(raw), len, ext, opts)
}

/// A stream a reader may go back in: an STL's head is read twice.
pub(crate) trait Source: BufRead + Seek {}

impl<T: BufRead + Seek> Source for T {}

/// The cloud in the stream `r`, `len` bytes at most (the file's size, which
/// bounds what a header may make us reserve).
fn read_cloud(r: &mut dyn Source, len: u64, ext: &str, opts: ReadOptions) -> FormatResult<(Cloud, Vec<ScalarField>)> {
    let len = usize::try_from(len).unwrap_or(usize::MAX);
    let (mut c, mut fields) = match ext {
        "pcd" => pcd::read(r, len, opts).map_err(|e| e.of("PCD"))?,
        "ply" => ply::read(r, len, opts).map_err(|e| e.of("PLY"))?,
        "off" => (off::read(r, len, opts).map_err(|e| e.of("OFF"))?, vec![]),
        "xyz" | "xyzrgb" | "pts" => (
            text::read(r, ext, opts.most_points(ext != "xyz", 0)).map_err(|e| e.of("text"))?,
            vec![],
        ),
        _ => return Err(FormatError::Unsupported { ext: ext.to_owned() }),
    };
    // NaNs: PCL organized clouds mark missing points that way (a mesh keeps
    // them, or its indices would shift); the mask only if there are some
    let finite = |p: &[f32; 3]| p.iter().all(|v| v.is_finite());
    if c.faces.is_none() && !c.points.iter().all(finite) {
        let keep: Vec<bool> = c.points.iter().map(finite).collect();
        // a sample's positions aren't the file's records: no index for it
        if c.sampled_from.is_none() {
            c.index = Some(keep.iter().enumerate().filter(|(_, kept)| **kept).map(|(i, _)| i).collect());
        }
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

/// The header lines of `r` up to the one that starts with `last`, comments
/// dropped, and how many lines that took; `r` is left at the body.
pub(crate) fn read_header(r: &mut dyn BufRead, last: &str) -> Result<(Vec<Vec<String>>, usize), ReadError> {
    const MAX_HEADER: u64 = 64 * 1024;
    let mut lines = vec![];
    let mut line = vec![];
    let (mut off, mut read) = (0, 0);
    while off <= MAX_HEADER {
        line.clear();
        let got = (&mut *r).take(MAX_HEADER + 1 - off).read_until(b'\n', &mut line)?;
        if got == 0 {
            break;
        }
        off += u64::try_from(got).unwrap_or(u64::MAX);
        read += 1;
        // cut by the cap, not ended by the file: the rest of the line, a
        // keyword's tail, would be lost
        if off > MAX_HEADER && !line.ends_with(b"\n") {
            return Err(format!("header longer than {MAX_HEADER} bytes").into());
        }
        let words: Vec<String> = String::from_utf8_lossy(&line).split_whitespace().map(str::to_owned).collect();
        let k = key(&words);
        if k.is_empty() || k.starts_with('#') || k == "comment" || k == "obj_info" {
            continue;
        }
        let done = k == last;
        lines.push(words);
        if done {
            return Ok((lines, read));
        }
    }
    Err(format!("no {last} line: not a valid header").into())
}

/// The non-blank lines of a stream, one at a time in a buffer of its own.
pub(crate) struct Lines<'a> {
    r: &'a mut dyn BufRead,
    buf: Vec<u8>,
    /// lines read so far, the header's included: the last one's number
    line: usize,
}

impl<'a> Lines<'a> {
    /// The lines of `r`, `header` lines into the file.
    pub(crate) fn new(r: &'a mut dyn BufRead, header: usize) -> Self {
        Self {
            r,
            buf: vec![],
            line: header,
        }
    }

    /// The number of the last line read, the header's included.
    pub(crate) fn line(&self) -> usize {
        self.line
    }

    /// The next line that isn't blank (as text: invalid UTF-8 replaced, as
    /// `String::from_utf8_lossy` does), None at the end. A line longer than
    /// `MAX_LINE` is an error: a file without newlines would otherwise be
    /// held whole as one line.
    pub(crate) fn next_line(&mut self) -> Result<Option<Cow<'_, str>>, ReadError> {
        let max = u64::try_from(MAX_LINE).unwrap_or(u64::MAX);
        loop {
            self.buf.clear();
            if (&mut *self.r).take(max + 1).read_until(b'\n', &mut self.buf)? == 0 {
                return Ok(None);
            }
            self.line += 1;
            if self.buf.len() > MAX_LINE && !self.buf.ends_with(b"\n") {
                return Err(format!("line {} is longer than {} bytes", self.line, MAX_LINE).into());
            }
            if !String::from_utf8_lossy(&self.buf).trim().is_empty() {
                break;
            }
        }
        Ok(Some(String::from_utf8_lossy(&self.buf)))
    }
}

// }}}

// ========================================== Helpers ========================================== {{{

/// f64 to f32, rounding: what the GPU gets.
pub(crate) fn narrow(v: f64) -> f32 {
    #[expect(clippy::as_conversions, clippy::cast_possible_truncation, reason = "rounding to f32 is the point")]
    let v = v as f32;
    v
}

/// rgb packed in 32 bits (PCL writes it as a float, `Open3D` as U4) -> its
/// red, green and blue bytes
pub(crate) fn unpack_rgb(bits: u32) -> [u8; 3] {
    let [_, r, g, b] = bits.to_be_bytes();
    [r, g, b]
}

/// A color channel 0..1 as a byte, to the nearest: what the GPU makes of it
/// when it writes the pixel. Out of range is clamped, NaN is 0.
// for tridi's colors given as f32; not part of the semver promise
#[doc(hidden)]
#[must_use]
pub fn color_byte(unit: f32) -> u8 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to 0..255 first; a NaN casts to 0"
    )]
    let b = (unit.clamp(0.0, 1.0) * 255.0).round() as u8;
    b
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
        let (c, f) = parse_cloud_with_fields(s.as_bytes(), "pcd", ReadOptions::ALL).unwrap();
        assert_eq!(c.points.len(), 2);
        assert_eq!(f.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["intensity", "curvature"]);
        assert_eq!(f[0].values, [7.0, 9.0]);
    }

    #[test]
    fn pcd_multi_count_field_skipped() {
        // FPFH-style histograms (COUNT > 1) are not a per-point scalar
        let s = "FIELDS x y z h\nSIZE 4 4 4 4\nTYPE F F F F\nCOUNT 1 1 1 3\nPOINTS 1\nDATA ascii\n0 0 0 1 2 3\n";
        assert_eq!(parse_cloud_with_fields(s.as_bytes(), "pcd", ReadOptions::ALL).unwrap().1, vec![]);
    }

    #[test]
    fn ply_fields_and_normals_as_fields() {
        let s = "ply\nformat ascii 1.0\nelement vertex 1\nproperty float x\nproperty float y\nproperty float z\nproperty float nx\nproperty float ny\nproperty float nz\nproperty uchar red\nproperty uchar green\nproperty uchar blue\nproperty float quality\nend_header\n0 0 0 0 0 1 255 0 0 0.5\n";
        let (_, f) = parse_cloud_with_fields(s.as_bytes(), "ply", ReadOptions::ALL).unwrap();
        assert_eq!(f.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["nx", "ny", "nz", "quality"]);
        assert_eq!(f[2].values, [1.0]);
    }

    #[test]
    fn field_nan_rows_dropped_with_points() {
        let s = "FIELDS x y z intensity\nSIZE 4 4 4 4\nTYPE F F F F\nPOINTS 3\nDATA ascii\n0 0 0 1\nnan 0 0 2\n1 1 1 3\n";
        let (c, f) = parse_cloud_with_fields(s.as_bytes(), "pcd", ReadOptions::ALL).unwrap();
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
        let (c, f) = parse_cloud_with_fields(&b, "pcd", ReadOptions::ALL).unwrap();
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
        let (c, f) = parse_cloud_with_fields(&b, "ply", ReadOptions::ALL).unwrap();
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
        parse_cloud_with_fields(&b, "ply", ReadOptions::ALL).unwrap_err();
        let pcd = format!(
            "FIELDS x y z {}\nSIZE 4 4 4 {}\nTYPE F F F {}\nPOINTS 500000\nDATA binary\n",
            "q ".repeat(k),
            "4 ".repeat(k),
            "F ".repeat(k)
        );
        let mut b = pcd.into_bytes();
        b.extend([0_u8; 100]);
        parse_cloud_with_fields(&b, "pcd", ReadOptions::ALL).unwrap_err();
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
        let (_, f) = parse_cloud_with_fields(s.as_bytes(), "pcd", ReadOptions::ALL).unwrap();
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
        // a COUNT that makes a binary row petabytes long: an error, not a
        // buffer the size of the row (found by the fuzzer)
        let pcd = b"FIELDS x y z rgb\nSIZE 4 4 4 4\nTYPE F F F U\nCOUNT 1 1 1 1999999999999999\nPOINTS 1\nDATA binary\n0000";
        parse_cloud(pcd, "pcd").unwrap_err();
    }

    // a header line cut by the header's cap is not a shorter line: `DATA
    // binary_compressed` cut to `DATA binary` would pick the wrong decoder
    #[test]
    fn a_header_line_cut_at_the_cap_is_an_error() {
        let mut head = "FIELDS x y z\nSIZE 4 4 4\nTYPE F F F\nPOINTS 1\n".to_owned();
        let cut_at = 64 * 1024 + 1 - "DATA binary".len();
        while head.len() < cut_at {
            let pad = (cut_at - head.len()).clamp(3, 1000);
            head += &["#", &"a".repeat(pad - 2), "\n"].concat();
        }
        assert_eq!(head.len(), cut_at);
        let mut b = (head + "DATA binary_compressed\n").into_bytes();
        b.extend([0_u8; 12]);
        let e = parse_cloud(&b, "pcd").unwrap_err();
        assert!(e.to_string().contains("header"), "{e}");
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

    /// `n` points whose x is their record number, with an intensity and a
    /// color of their own (`color_of`), in each format and encoding a
    /// budget applies to. PCD's color comes first: in a field-major file
    /// the colors are read before the points.
    fn numbered(n: usize) -> Vec<(&'static str, Vec<u8>)> {
        let pcd =
            |data: &str| format!("FIELDS rgb x y z intensity\nSIZE 4 4 4 4 4\nTYPE U F F F F\nPOINTS {n}\nDATA {data}\n").into_bytes();
        let ply = |format: &str| {
            format!("ply\nformat {format} 1.0\nelement vertex {n}\nproperty float x\nproperty float y\nproperty float z\nproperty float intensity\nproperty uchar red\nproperty uchar green\nproperty uchar blue\nend_header\n")
                .into_bytes()
        };
        let x = |i: usize| f32::from(u16::try_from(i).unwrap());
        let packed = |i: usize| rgb(i).iter().fold(0_u32, |bits, &c| bits << 8 | u32::from(c));
        let mut ascii = pcd("ascii");
        let mut binary = pcd("binary");
        let mut ply_ascii = ply("ascii");
        let mut ply_binary = ply("binary_little_endian");
        let (mut xyz, mut xyzrgb, mut pts) = (vec![], vec![], vec![]);
        let mut columns = vec![vec![]; 5];
        for i in 0..n {
            let [red, green, blue] = rgb(i);
            let [u0, u1, u2] = rgb(i).map(|c| f32::from(c) / 255.0);
            ascii.extend(format!("{} {} 0 1 7\n", packed(i), x(i)).as_bytes());
            ply_ascii.extend(format!("{} 0 1 7 {red} {green} {blue}\n", x(i)).as_bytes());
            xyz.extend(format!("{} 0 1\n", x(i)).as_bytes());
            xyzrgb.extend(format!("{} 0 1 {u0} {u1} {u2}\n", x(i)).as_bytes());
            pts.extend(format!("{} 0 1 {red} {green} {blue}\n", x(i)).as_bytes());
            let pcd_row = [
                packed(i).to_le_bytes(),
                x(i).to_le_bytes(),
                0.0_f32.to_le_bytes(),
                1.0_f32.to_le_bytes(),
                7.0_f32.to_le_bytes(),
            ];
            for (c, v) in columns.iter_mut().zip(pcd_row) {
                binary.extend(v);
                c.extend(v);
            }
            for v in [x(i), 0.0, 1.0, 7.0] {
                ply_binary.extend(v.to_le_bytes());
            }
            ply_binary.extend([red, green, blue]);
        }
        // field-major, as LZF literal runs of 32 bytes
        let unpacked = columns.concat();
        let packed: Vec<u8> = unpacked
            .chunks(32)
            .flat_map(|c| [vec![u8::try_from(c.len() - 1).unwrap()], c.to_vec()].concat())
            .collect();
        let mut compressed = pcd("binary_compressed");
        compressed.extend(u32::try_from(packed.len()).unwrap().to_le_bytes());
        compressed.extend(u32::try_from(unpacked.len()).unwrap().to_le_bytes());
        compressed.extend(packed);
        vec![
            ("pcd", ascii),
            ("pcd", binary),
            ("pcd", compressed),
            ("ply", ply_ascii),
            ("ply", ply_binary),
            ("xyz", xyz),
            ("xyzrgb", xyzrgb),
            ("pts", pts),
        ]
    }

    /// The color of `numbered`'s record `i`, 8 bits a channel.
    fn rgb(i: usize) -> [u8; 3] {
        [i & 255, i >> 8, 77].map(|c| u8::try_from(c).unwrap())
    }

    /// The color of `numbered`'s point whose x is `x`.
    fn color_of(x: f32) -> [u8; 3] {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "x is a small whole number"
        )]
        let i = x as usize;
        rgb(i)
    }

    // a thumbnail's read: about the budget, from the whole cloud (each
    // tenth of the file gives about a tenth), each point with its own
    // color, and no fields
    #[test]
    fn a_budget_keeps_about_that_many_points_from_the_whole_cloud() {
        let (n, budget) = (50_000, 5_000);
        let opts = ReadOptions {
            points: Some(budget),
            bytes: None,
            fields: false,
            triangles: None,
        };
        for (i, (ext, file)) in numbered(n).into_iter().enumerate() {
            let (c, fields) = parse_cloud_with_fields(&file, ext, opts).unwrap();
            let kept = c.points.len();
            assert!(kept.abs_diff(budget) < 250, "file {i} ({ext}): {kept} points kept");
            let mut tenths = [0_usize; 10];
            for p in &c.points {
                let tenth = (1..=10_u16).position(|k| p[0] < 5000.0 * f32::from(k)).unwrap();
                tenths[tenth] += 1;
            }
            assert!(tenths.iter().all(|t| t.abs_diff(500) < 100), "file {i} ({ext}): {tenths:?}");
            assert!(fields.is_empty(), "file {i} ({ext}): fields read");
            // a sample says so, and keeps no record numbers
            assert_eq!(c.sampled_from, Some(n), "file {i} ({ext})");
            assert_eq!(c.file_index(0), None, "file {i} ({ext})");
            if ext != "xyz" {
                assert!(c.colors.is_some(), "file {i} ({ext}): no colors");
                let colors = c.colors.unwrap();
                assert_eq!(colors.len(), kept, "file {i} ({ext})");
                let wrong = c.points.iter().zip(&colors).filter(|(p, c)| color_of(p[0]) != **c).count();
                assert_eq!(wrong, 0, "file {i} ({ext}): points with another's color");
            }
        }
    }

    // an ascii header can claim far more points than its file holds (a
    // stale POINTS after an edit): the sample is still about the budget,
    // or every point when the file has fewer
    #[test]
    fn an_overstated_ascii_count_still_fills_the_budget() {
        let budget = 5_000;
        let opts = ReadOptions {
            points: Some(budget),
            bytes: None,
            fields: false,
            triangles: None,
        };
        for rows in [20_000, 3_000] {
            let body = (0..rows).map(|i| [i.to_string(), " 0 1\n".to_owned()].concat()).collect::<String>();
            let pcd = format!("FIELDS x y z\nSIZE 4 4 4\nTYPE F F F\nPOINTS 100000000\nDATA ascii\n{body}");
            let ply = format!(
                "ply\nformat ascii 1.0\nelement vertex 100000000\nproperty float x\nproperty float y\nproperty float z\nend_header\n{body}"
            );
            for (ext, file) in [("pcd", pcd), ("ply", ply)] {
                let c = parse_cloud_with_fields(file.as_bytes(), ext, opts).unwrap().0;
                let kept = c.points.len();
                assert!(kept.abs_diff(rows.min(budget)) < 250, "{ext}, {rows} rows: {kept} points kept");
                // the rows there were, not the header's claim
                assert_eq!(c.sampled_from, (rows > budget).then_some(rows), "{ext}, {rows} rows");
            }
        }
    }

    // under the budget, the read is the full one: thumbnails of small
    // clouds stay what they were
    #[test]
    fn under_the_budget_every_point_is_read() {
        let opts = ReadOptions {
            points: Some(1000),
            bytes: None,
            fields: true,
            triangles: None,
        };
        for (i, (ext, file)) in numbered(1000).into_iter().enumerate() {
            let budgeted = parse_cloud_with_fields(&file, ext, opts).unwrap();
            assert_eq!(
                budgeted,
                parse_cloud_with_fields(&file, ext, ReadOptions::ALL).unwrap(),
                "file {i} ({ext})"
            );
        }
    }

    // the window's read: a budget of bytes, so each file keeps as many
    // points as fit at what one costs it (12 bytes of position, 3 of
    // color, 4 for the intensity field when fields are read)
    #[test]
    fn a_byte_budget_keeps_fewer_points_the_more_each_holds() {
        let n = 10_000;
        for fields in [true, false] {
            let whole = ReadOptions {
                points: None,
                bytes: Some(n * 19),
                fields,
                triangles: None,
            };
            let quarter = ReadOptions {
                bytes: Some((n * 19).div_euclid(4)),
                ..whole
            };
            for (ext, file) in numbered(n) {
                let c = parse_cloud_with_fields(&file, ext, whole).unwrap().0;
                assert_eq!(c.sampled_from, None, "{ext}: 19 bytes a point at most, every one fits");
                let cost = match ext {
                    "pcd" | "ply" if fields => 19,
                    "xyz" => 12,
                    _ => 15,
                };
                let kept = parse_cloud_with_fields(&file, ext, quarter).unwrap().0.points.len();
                let expected = (n * 19).div_euclid(4).div_euclid(cost);
                assert!(
                    kept.abs_diff(expected) < expected.div_euclid(20),
                    "{ext}, fields {fields}: {kept} kept, {expected} fit"
                );
            }
        }
    }

    const HEAD: &str = "VERSION .7\nFIELDS x y z\nSIZE 4 4 4\nTYPE F F F\nCOUNT 1 1 1\n";

    #[test]
    fn nan_rows_keep_their_file_index() {
        let pcd = format!("{HEAD}WIDTH 4\nHEIGHT 1\nPOINTS 4\nDATA ascii\n0 0 0\nnan nan nan\n1 1 1\n2 2 2\n");
        let c = parse_cloud(pcd.as_bytes(), "pcd").unwrap();
        assert_eq!(c.points.len(), 3);
        assert_eq!([c.file_index(0), c.file_index(1), c.file_index(2)], [Some(0), Some(2), Some(3)]);
    }

    #[test]
    fn short_ascii_pcd_row_still_counts() {
        let pcd = format!("{HEAD}WIDTH 3\nHEIGHT 1\nPOINTS 3\nDATA ascii\n0 0 0\n5\n2 2 2\n");
        let c = parse_cloud(pcd.as_bytes(), "pcd").unwrap();
        assert_eq!(c.points.len(), 2);
        assert_eq!(c.file_index(1), Some(2));
    }

    #[test]
    fn no_drops_no_index() {
        let c = parse_cloud(b"0 0 0\n1 1 1\n", "xyz").unwrap();
        assert!(c.index.is_none());
        assert_eq!(c.file_index(1), Some(1));
    }

    #[test]
    fn short_row_without_its_color_is_counted_not_drawn() {
        let pcd = "VERSION .7\nFIELDS x y z rgb\nSIZE 4 4 4 4\nTYPE F F F U\nCOUNT 1 1 1 1\nWIDTH 3\nHEIGHT 1\nPOINTS 3\nDATA ascii\n0 0 0 255\n1 2 3\n2 2 2 255\n";
        let c = parse_cloud(pcd.as_bytes(), "pcd").unwrap();
        assert_eq!(c.points.len(), 2);
        assert_eq!(c.file_index(1), Some(2));
    }

    // a budget over the cloud reads it whole: its NaN points dropped, the
    // others keep their records, as without one
    #[test]
    fn under_the_budget_nan_rows_keep_their_file_index() {
        let pcd = format!("{HEAD}WIDTH 4\nHEIGHT 1\nPOINTS 4\nDATA ascii\n0 0 0\nnan nan nan\n1 1 1\n2 2 2\n");
        let opts = ReadOptions {
            points: Some(10),
            bytes: None,
            fields: true,
            triangles: None,
        };
        let (c, _) = parse_cloud_with_fields(pcd.as_bytes(), "pcd", opts).unwrap();
        assert_eq!(c.sampled_from, None);
        assert_eq!([c.file_index(0), c.file_index(1), c.file_index(2)], [Some(0), Some(2), Some(3)]);
    }

    use std::fmt::Write as _;

    /// Files of a mesh: extension and bytes.
    type Files = Vec<(&'static str, Vec<u8>)>;

    /// A `k` x `k` grid mesh, two triangles a cell, as ascii PLY, binary PLY
    /// and OFF; and its triangles, as vertex numbers (vertex `i` is at
    /// `i % k, i / k`).
    #[expect(clippy::integer_division, reason = "a vertex's row in the grid")]
    fn grid_mesh(k: u16) -> (Files, Vec<[u16; 3]>) {
        let tris: Vec<[u16; 3]> = (0..k - 1)
            .flat_map(|y| (0..k - 1).map(move |x| y * k + x))
            .flat_map(|i| [[i, i + 1, i + k + 1], [i, i + k + 1, i + k]])
            .collect();
        let n = usize::from(k) * usize::from(k);
        let head = |f: &str| {
            format!(
                "ply\nformat {f} 1.0\nelement vertex {n}\nproperty float x\nproperty float y\nproperty float z\nelement face {}\nproperty list uchar ushort vertex_indices\nend_header\n",
                tris.len()
            )
        };
        let (mut ascii, mut bin, mut off) = (
            head("ascii"),
            head("binary_little_endian").into_bytes(),
            format!("OFF {n} {} 0\n", tris.len()),
        );
        for i in 0..k * k {
            let v = [i % k, i / k, 0].map(f32::from);
            writeln!(ascii, "{} {} 0", v[0], v[1]).unwrap();
            writeln!(off, "{} {} 0 # vertex {i}", v[0], v[1]).unwrap();
            bin.extend(v.iter().flat_map(|c| c.to_le_bytes()));
        }
        for t in &tris {
            writeln!(ascii, "3 {} {} {}", t[0], t[1], t[2]).unwrap();
            writeln!(off, "3 {} {} {}", t[0], t[1], t[2]).unwrap();
            bin.push(3);
            bin.extend(t.iter().flat_map(|i| i.to_le_bytes()));
        }
        (vec![("ply", ascii.into_bytes()), ("ply", bin), ("off", off.into_bytes())], tris)
    }

    // a thumbnail's read of a mesh past its budget: welded, what it covers
    // still covered, each triangle facing as it did; under the budget, whole
    #[test]
    fn a_mesh_over_its_budget_is_welded() {
        let side = 40;
        let (files, tris) = grid_mesh(side);
        let budget = |t| ReadOptions {
            points: Some(1),
            bytes: None,
            fields: false,
            triangles: Some(t),
        };
        for (i, (ext, file)) in files.iter().enumerate() {
            let (cloud, _) = parse_cloud_with_fields(file, ext, budget(300)).unwrap();
            let faces = cloud.faces.as_ref().unwrap();
            let kept = cloud.points.len();
            assert!(faces.len() <= 300 * 3 && kept <= 300, "file {i}: {kept} points");
            assert_eq!(cloud.sampled_from, Some(1600), "file {i}");
            let p = |v: u32| cloud.points[usize::try_from(v).unwrap()];
            let area: f32 = faces
                .as_chunks::<3>()
                .0
                .iter()
                .map(|&[a, b, c]| {
                    let (a, b, c) = (p(a), p(b), p(c));
                    ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])) / 2.0
                })
                .sum();
            assert!(area > 39.0 * 39.0 * 0.85 && area <= 39.0 * 39.0, "file {i}: covers {area}");
            // under the budget: what a whole read gives
            let whole = parse_cloud_with_fields(file, ext, ReadOptions::ALL).unwrap().0;
            assert_eq!(parse_cloud_with_fields(file, ext, budget(tris.len())).unwrap().0, whole, "file {i}");
        }
    }
}

// }}}
