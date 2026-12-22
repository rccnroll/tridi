//! The coloring rules of 1.0, now picked per layer and computed by the
//! point shader: the file's own colors, else one tint per file when several
//! are open, else the theme's height ramp.

// ========================================== Imports ========================================== {{{

use tridi_formats::Cloud;
use tridi_render::Shade;

use crate::display::{ColorMode, shade};

// }}}

// ========================================= Coloring ========================================== {{{

/// The file's colors, if it has them and they're kept: with several files
/// open (`tint` given) one color for every point (our scans' grey rgb) says
/// nothing, and two of them overlapping would look like one cloud.
#[must_use]
pub fn own_colors(c: &Cloud, tint: Option<[f32; 3]>) -> Option<&[[u8; 3]]> {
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
    use tridi_formats::load_cloud;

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
            // 0.2 of 255 is 51
            assert_eq!((col[0], col[39]), ([0, 255, 51], [255, 0, 51]), "{f}");
        }
    }

    // 4b. one color for every point (the scan pipeline's grey rgb): kept
    //     with one file, a tint with several
    #[test]
    fn single_color_tinted_only_with_several_files() {
        let grey = load_cloud(&tmp("grey.xyzrgb", b"0 0 0 0.5 0.5 0.5\n0 0 1 0.5 0.5 0.5\n")).unwrap();
        assert!(own_colors(&grey, None).unwrap().iter().all(|&v| v == [128; 3]));
        assert!(own_colors(&grey, Some(LIGHT.palette[2])).is_none());
        let two = load_cloud(&tmp("two.xyzrgb", b"0 0 0 0.5 0.5 0.5\n0 0 1 0.1 0.5 0.5\n")).unwrap();
        assert_eq!(own_colors(&two, Some(LIGHT.palette[2])).unwrap()[1], [26, 128, 128]);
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
