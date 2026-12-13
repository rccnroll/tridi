//! The coloring rules of 1.0, now picked per layer and computed by the
//! point shader: the file's own colors, else one tint per file when several
//! are open, else the theme's height ramp. And what the shader needs for
//! them: a field's range, the normals out of the fields.

// ========================================== Imports ========================================== {{{

use std::mem;
use tridi_formats::{Cloud, ScalarField};

use crate::{
    Shade,
    display::{ColorMode, shade},
};

// }}}

// ========================================= Coloring ========================================== {{{

/// The file's colors, if it has them and they're kept: with several files
/// open (`tint` given) one color for every point (our scans' grey rgb) says
/// nothing, and two of them overlapping would look like one cloud.
#[must_use]
pub fn own_colors(c: &Cloud, tint: Option<[f32; 3]>) -> Option<&[[f32; 3]]> {
    c.colors
        .as_deref()
        .filter(|v| tint.is_none() || !(v.len() > 1 && v.windows(2).all(|w| w.first() == w.last())))
}

/// Today's rule, what a file's `Auto` means: its own colors if kept
/// (`own`, see `own_colors`), else its tint among `several` files, else the
/// height ramp.
#[must_use]
pub(crate) fn auto_mode(own: bool, several: bool) -> ColorMode {
    match (own, several) {
        (true, _) => ColorMode::Rgb,
        (false, true) => ColorMode::Tint,
        (false, false) => ColorMode::Height,
    }
}

/// `auto_mode` as the shader's shade, for a thumbnail.
#[must_use]
#[cfg_attr(not(any(test, feature = "thumbnail")), expect(dead_code, reason = "the thumbnailer's"))]
pub(crate) fn auto_shade(own: bool, several: bool) -> Shade {
    shade(&auto_mode(own, several), &[])
}

/// Where a ramp starts and how far it goes: `(lo, span)` over the finite
/// values, span 1.0 when they're all one value or there are none, so the
/// shader never divides by zero.
#[must_use]
pub(crate) fn field_range(v: &[f32]) -> (f32, f32) {
    range(v.iter().copied())
}

/// `field_range` over any values: a cloud's coordinates along one axis too.
pub(crate) fn range(v: impl Iterator<Item = f32>) -> (f32, f32) {
    let (lo, hi) = v
        .filter(|x| x.is_finite())
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), x| (lo.min(x), hi.max(x)));
    match (lo.is_finite(), hi > lo) {
        (false, _) => (0.0, 1.0),
        (true, true) => (lo, hi - lo),
        (true, false) => (lo, 1.0),
    }
}

/// The file's normals, taken out of its fields: `normal_x/y/z` (PCL) or
/// `nx/ny/nz` (`Open3D`), all three or none. They color the normals mode and
/// aren't a ramp on their own.
#[must_use]
pub(crate) fn split_normals(fields: Vec<ScalarField>) -> (Option<Vec<[f32; 3]>>, Vec<ScalarField>) {
    for names in [["normal_x", "normal_y", "normal_z"], ["nx", "ny", "nz"]] {
        if !names.iter().all(|n| fields.iter().any(|f| f.name == *n)) {
            continue;
        }
        let (mut normal, rest): (Vec<_>, Vec<_>) = fields.into_iter().partition(|f| names.contains(&f.name.as_str()));
        let [x, y, z] = names.map(|n| {
            let f = normal.iter_mut().find(|f| f.name == n);
            f.map(|f| mem::take(&mut f.values)).unwrap_or_default()
        });
        return (Some(x.into_iter().zip(y).zip(z).map(|((x, y), z)| [x, y, z]).collect()), rest);
    }
    (None, fields)
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        test_support::{close, tmp},
        theme::LIGHT,
    };
    use std::path::Path;
    use tridi_formats::{ReadOptions, load_cloud, parse_cloud_with_fields};

    // 4. colors already present -> untouched, even when a tint is requested
    //    (fixtures written by Open3D: rgb as U4, one ascii and one binary_compressed)
    #[test]
    fn own_colors_untouched() {
        for f in ["rgb_ascii.pcd", "rgb_compressed.pcd"] {
            let c = load_cloud(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/data").join(f)).unwrap();
            assert_eq!(c.points.len(), 40, "{f}");
            assert!(
                close(c.points[1], [0.5, -1.0, 0.1]) && close(c.points[39], [19.5, -39.0, 152.1]),
                "{f}"
            );
            let col = own_colors(&c, Some(LIGHT.palette[0])).unwrap();
            assert!(
                close(col[0], [0.0, 1.0, 0.2]) && close(col[39], [1.0, 0.0, 0.2]),
                "{f}: {:?}",
                col[0]
            );
        }
    }

    // 4b. one color for every point (the scan pipeline's grey rgb): kept
    //     with one file, a tint with several
    #[test]
    fn single_color_tinted_only_with_several_files() {
        let grey = load_cloud(&tmp("grey.xyzrgb", b"0 0 0 0.5 0.5 0.5\n0 0 1 0.5 0.5 0.5\n")).unwrap();
        assert!(own_colors(&grey, None).unwrap().iter().all(|&v| close(v, [0.5; 3])));
        assert!(own_colors(&grey, Some(LIGHT.palette[2])).is_none());
        let two = load_cloud(&tmp("two.xyzrgb", b"0 0 0 0.5 0.5 0.5\n0 0 1 0.1 0.5 0.5\n")).unwrap();
        assert!(close(own_colors(&two, Some(LIGHT.palette[2])).unwrap()[1], [0.1, 0.5, 0.5]));
    }

    #[test]
    fn range_of_constant_and_nan_field() {
        assert_eq!(field_range(&[2.0, 2.0, f32::NAN]), (2.0, 1.0));
        assert_eq!(field_range(&[]), (0.0, 1.0));
        assert_eq!(field_range(&[1.0, 3.0]), (1.0, 2.0));
    }

    /// The scalar fields of an ascii PCD with one point and these columns.
    fn fields(names: &[&str]) -> Vec<ScalarField> {
        let cols = names.join(" ");
        let ones = vec!["4"; names.len()].join(" ");
        let types = vec!["F"; names.len()].join(" ");
        let counts = vec!["1"; names.len()].join(" ");
        let vals: Vec<String> = (0..names.len()).map(|i| i.to_string()).collect();
        let pcd = format!(
            "VERSION 0.7\nFIELDS x y z {cols}\nSIZE 4 4 4 {ones}\nTYPE F F F {types}\nCOUNT 1 1 1 {counts}\nWIDTH 1\nHEIGHT 1\nPOINTS 1\nDATA ascii\n0 0 0 {}\n",
            vals.join(" ")
        );
        parse_cloud_with_fields(pcd.as_bytes(), "pcd", ReadOptions::ALL).unwrap().1
    }

    #[test]
    fn normals_taken_out_of_fields() {
        let (n, rest) = split_normals(fields(&["nx", "ny", "nz", "intensity"]));
        assert_eq!(n, Some(vec![[0.0, 1.0, 2.0]]));
        assert_eq!(rest.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["intensity"]);
        let (n, rest) = split_normals(fields(&["curvature", "normal_x", "normal_y", "normal_z"]));
        assert_eq!(n, Some(vec![[1.0, 2.0, 3.0]]));
        assert_eq!(rest.len(), 1);
        // a normal missing a coordinate isn't one: the fields stay as they are
        let some = fields(&["nx", "ny", "intensity"]);
        let (n, rest) = split_normals(some.clone());
        assert_eq!((n, rest), (None, some));
    }

    // today's rule: own colors, else a tint among several files, else the height ramp
    #[test]
    fn auto_is_todays_rule() {
        assert_eq!(auto_shade(true, true), Shade::Rgb);
        assert_eq!(auto_shade(true, false), Shade::Rgb);
        assert_eq!(auto_shade(false, true), Shade::Tint);
        assert_eq!(auto_shade(false, false), Shade::Height);
    }
}

// }}}
