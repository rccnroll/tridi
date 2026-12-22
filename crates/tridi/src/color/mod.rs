//! The colors a layer can be drawn in, one mode per layer, computed by the
//! point shader. Which one a file gets on its own is its `Caps::auto`; the
//! ones it offers, in the order C steps through them, are `display::modes`.

// ======================================== Sub-modules ======================================== {{{

pub(crate) mod scheme;
pub(crate) mod theme;

// }}}

// ========================================== Imports ========================================== {{{

use tridi_formats::Cloud;

// }}}

// =========================================== Types =========================================== {{{

/// How a layer's points are colored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ColorMode {
    /// Today's rule for the file, see `Caps::auto`.
    Auto,
    /// The file's own colors (a mesh's material).
    Rgb,
    /// One flat color per file.
    Tint,
    /// The normal's direction.
    Normals,
    /// The theme's scale along an axis: 0 x, 1 y, 2 z.
    Axis(usize),
    /// The theme's scale over a scalar field, by name.
    Field(String),
    /// The theme's two-color height ramp along Z: what `Auto` is for one
    /// file without colors. Never a step of C: Z is the scale.
    Height,
}

// }}}

// ========================================= Coloring ========================================== {{{

/// Whether its own colors are one color for every point, and there's more
/// than one.
pub(crate) fn one_color(c: &Cloud) -> bool {
    (c.colors.as_deref()).is_some_and(|v| v.len() > 1 && v.windows(2).all(|w| w.first() == w.last()))
}

// }}}

// =========================================== Modes =========================================== {{{

/// The mode after `m` among `among`, wrapping; the first when `m` isn't there.
pub(crate) fn next(m: &ColorMode, among: &[ColorMode]) -> ColorMode {
    let i = among.iter().position(|x| x == m).map_or(0, |i| i + 1);
    among.get(i).or_else(|| among.first()).cloned().unwrap_or(ColorMode::Auto)
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::ColorMode::{Auto, Field, Tint};
    use super::*;

    #[test]
    fn next_from_a_mode_not_there_starts_over() {
        assert_eq!(next(&Field("x".into()), &[Auto, Tint]), Auto);
    }
}

// }}}
