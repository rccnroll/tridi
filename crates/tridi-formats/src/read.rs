//! Reading a file or its bytes: what is kept, the reader its extension picks.

// ========================================== Imports ========================================== {{{

use std::{
    fs::{File, OpenOptions},
    io::{self, BufRead, BufReader, Cursor, ErrorKind, Seek},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

use crate::{Cloud, Field, FormatError, FormatResult, ScalarField, off, pcd, ply, text};

// }}}

// =========================================== Read ============================================ {{{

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

// }}}

// ========================================== Helpers ========================================== {{{

/// Keeps the items whose flag in `keep` is set.
fn retain_kept<T>(v: &mut Vec<T>, keep: &[bool]) {
    let mut k = keep.iter();
    v.retain(|_| k.next().is_some_and(|&kept| kept));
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
