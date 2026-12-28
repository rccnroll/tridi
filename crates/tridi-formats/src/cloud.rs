//! What a read gives: the cloud and its scalar fields.

// ========================================== Imports ========================================== {{{

// the docs link to it
#[cfg(doc)]
use crate::ReadOptions;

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

// }}}

// ========================================== Helpers ========================================== {{{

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
    use crate::{ReadOptions, parse_cloud, parse_cloud_with_fields};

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
}

// }}}
