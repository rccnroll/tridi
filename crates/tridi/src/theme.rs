//! Themes, Nord light and Nord dark: the colors the viewer and the
//! thumbnails draw with.

// ========================================= Constants ========================================= {{{

/// The color of meshes without a material, a mid-tone that reads on both the
/// light and the dark background, so it never depends on the theme.
pub const MESH: [f32; 3] = [0.55, 0.585, 0.645];

/// The thumbnails' height ramp, low to high: mid-tones that read on both the
/// light and the dark background, since a thumbnail is transparent.
#[cfg_attr(
    not(any(test, feature = "thumbnail")),
    expect(dead_code, reason = "only the thumbnails draw with it")
)]
pub(crate) const THUMB_RAMP: [[f32; 3]; 2] = [[0.255, 0.335, 0.44], [0.45, 0.63, 0.745]];

/// The default: Nord snow storm background, everything else dark.
pub const LIGHT: Theme = Theme {
    name: "light",
    bg: [0.925, 0.937, 0.957],                      // nord6
    ramp: [[0.14, 0.16, 0.21], [0.37, 0.51, 0.67]], // nord0 -> nord9
    // Nord aurora, darkened just enough to read on a light background
    palette: [
        [0.63, 0.25, 0.28], // red
        [0.25, 0.40, 0.58], // blue
        [0.35, 0.52, 0.31], // green
        [0.55, 0.36, 0.52], // purple
        [0.72, 0.42, 0.26], // orange
        [0.20, 0.51, 0.55], // teal
    ],
    mesh: MESH,
};

/// Nord polar night background (1.0's thumbnails), everything else light.
pub const DARK: Theme = Theme {
    name: "dark",
    bg: [0.18, 0.20, 0.25],                         // nord0
    ramp: [[0.37, 0.51, 0.67], [0.53, 0.75, 0.82]], // nord10 -> nord8
    palette: [
        [0.75, 0.38, 0.42], // nord11 red
        [0.51, 0.63, 0.76], // nord9 blue
        [0.64, 0.75, 0.55], // nord14 green
        [0.71, 0.56, 0.68], // nord15 purple
        [0.82, 0.53, 0.44], // nord12 orange
        [0.56, 0.74, 0.73], // nord7 teal
    ],
    mesh: MESH,
};

/// The scale of the X, Y and Z modes and of the fields, low to high, for a
/// light background: Nord's hues, saturated and mid-tone, from blue through
/// teal and green to amber, each lighter than the one before, all dark
/// enough to read and none so dark that small points read black.
const LIGHT_SCALE: [[f32; 3]; 5] = [
    [0.22, 0.45, 0.80], // nord10, saturated
    [0.08, 0.58, 0.66], // nord8 toward nord7, deeper
    [0.28, 0.64, 0.34], // nord14, deeper
    [0.62, 0.66, 0.18], // nord14 toward nord13
    [0.95, 0.64, 0.15], // nord13 toward nord12
];

/// The same for a dark background: from nord10 blue up to nord13 yellow,
/// all light enough to read.
const DARK_SCALE: [[f32; 3]; 5] = [
    [0.37, 0.51, 0.67], // nord10
    [0.40, 0.62, 0.73], // nord10 toward nord8
    [0.47, 0.73, 0.70], // nord7 toward nord14
    [0.70, 0.80, 0.50], // nord14 toward nord13
    [0.94, 0.82, 0.55], // nord13
];

/// How far the hue turns from one tint to the next, in degrees.
const GOLDEN_ANGLE: f32 = 137.508;
/// Where the sequence starts, in degrees past the first palette hue: chosen
/// so the first two dozen tints keep apart from the palette in both themes.
const HUE_OFFSET: f32 = 190.0;
/// The palette is muted; generated tints are a bit more saturated so that
/// neighbors are told apart.
const SATURATION_BOOST: f32 = 1.4;
/// Lightness offsets cycled through by the generated tints.
const LIGHTNESS_STEPS: [f32; 3] = [0.08, 0.0, -0.08];
/// A tint's mean brightness must differ from the background's by more than this.
const READABLE_GAP: f32 = 0.2;
/// How much lightness a too-close tint moves per try, and how many tries.
const READABLE_STEP: f32 = 0.03;
const READABLE_TRIES: usize = 30;
/// The palette's size as a float, for averaging.
const PALETTE_LEN: f32 = 6.0;

pub const THEMES: [&Theme; 2] = [&LIGHT, &DARK];

// }}}

// =========================================== Theme =========================================== {{{

/// The colors of a look: background, height ramp, one tint per file when
/// several are open, and the color of meshes without a material.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    pub name: &'static str,
    pub bg: [f32; 3],
    pub ramp: [[f32; 3]; 2],
    pub palette: [[f32; 3]; 6],
    pub mesh: [f32; 3],
}

impl Theme {
    /// The theme called `name`: `light` or `dark`.
    #[must_use]
    pub fn by_name(name: &str) -> Option<&'static Theme> {
        THEMES.into_iter().find(|t| t.name == name)
    }

    /// The base tint of the `i`-th file: the palette's own colors first, then
    /// generated ones that never repeat. The hue steps by the golden angle
    /// from the first palette color, so any run of neighbors is spread around
    /// the wheel; saturation and lightness follow the palette's mean, with
    /// lightness cycling over three levels so neighbors differ in more than
    /// hue, and the saturation is a little above the palette's. A tint too
    /// close to the background in brightness moves away from it, and so stays
    /// readable.
    #[must_use]
    pub fn tint(&self, i: usize) -> [f32; 3] {
        if let Some(&c) = self.palette.get(i) {
            return c;
        }
        let hsl: Vec<[f32; 3]> = self.palette.iter().map(|&c| to_hsl(c)).collect();
        let mean_of = |k: usize| hsl.iter().filter_map(|c| c.get(k)).sum::<f32>() / PALETTE_LEN;
        let hue0 = hsl.first().and_then(|c| c.first()).copied().unwrap_or(0.0);
        #[expect(clippy::as_conversions, clippy::cast_precision_loss, reason = "a file count far below 2^24")]
        let turns = i as f32;
        let hue = (hue0 + HUE_OFFSET + turns * GOLDEN_ANGLE).rem_euclid(360.0);
        let level = LIGHTNESS_STEPS.get(i % LIGHTNESS_STEPS.len()).copied().unwrap_or(0.0);
        let sat = (mean_of(1) * SATURATION_BOOST).min(1.0);
        let mut l = (mean_of(2) + level).clamp(0.0, 1.0);
        let bg_mean = self.bg.iter().sum::<f32>() / 3.0;
        let away = if bg_mean > 0.5 { -READABLE_STEP } else { READABLE_STEP };
        let mut c = from_hsl(hue, sat, l);
        for _ in 0..READABLE_TRIES {
            if (c.iter().sum::<f32>() / 3.0 - bg_mean).abs() > READABLE_GAP {
                break;
            }
            l = (l + away).clamp(0.0, 1.0);
            c = from_hsl(hue, sat, l);
        }
        c
    }

    /// The scale of the X, Y and Z modes and of the fields, low end first:
    /// five stops the shader runs through, the light or dark background's,
    /// as `is_dark` says. The height ramp a file shows at the start stays
    /// `ramp`.
    #[must_use]
    pub fn scale(&self) -> [[f32; 3]; 5] {
        if self.is_dark() { DARK_SCALE } else { LIGHT_SCALE }
    }

    /// Whether the background is dark, by its luminance (Rec. 709 weights):
    /// it picks the panels' dark or light look, a custom theme's too.
    pub(crate) fn is_dark(&self) -> bool {
        let [r, g, b] = self.bg;
        0.2126 * r + 0.7152 * g + 0.0722 * b < 0.5
    }
}

// }}}

// ======================================== HSL helpers ======================================== {{{

/// `[hue in degrees, saturation, lightness]` of an RGB color.
fn to_hsl([red, green, blue]: [f32; 3]) -> [f32; 3] {
    let max = red.max(green).max(blue);
    let min = red.min(green).min(blue);
    let lightness = f32::midpoint(max, min);
    let delta = max - min;
    if delta <= f32::EPSILON {
        return [0.0, 0.0, lightness];
    }
    let saturation = delta / (1.0 - (2.0 * lightness - 1.0).abs());
    let sector = if max <= red {
        ((green - blue) / delta).rem_euclid(6.0)
    } else if max <= green {
        (blue - red) / delta + 2.0
    } else {
        (red - green) / delta + 4.0
    };
    [sector * 60.0, saturation, lightness]
}

/// The RGB color of a hue in degrees, a saturation and a lightness.
fn from_hsl(hue: f32, saturation: f32, lightness: f32) -> [f32; 3] {
    let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let sector = hue / 60.0;
    let second = chroma * (1.0 - (sector.rem_euclid(2.0) - 1.0).abs());
    let (red, green, blue) = match sector.floor().rem_euclid(6.0) {
        v if v < 1.0 => (chroma, second, 0.0),
        v if v < 2.0 => (second, chroma, 0.0),
        v if v < 3.0 => (0.0, chroma, second),
        v if v < 4.0 => (0.0, second, chroma),
        v if v < 5.0 => (second, 0.0, chroma),
        _ => (chroma, 0.0, second),
    };
    let floor = lightness - chroma / 2.0;
    [red + floor, green + floor, blue + floor]
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;

    fn mean(c: [f32; 3]) -> f32 {
        c.iter().sum::<f32>() / 3.0
    }

    // 2. the ramp, the tints and the mesh color must read on the background,
    //    in every theme
    #[test]
    fn readable_on_the_background() {
        assert!(mean(LIGHT.bg) > 0.9, "the default is no longer a light background");
        for t in THEMES {
            let far = |c: [f32; 3]| (mean(c) - mean(t.bg)).abs() > 0.2;
            assert!(t.ramp.iter().all(|&c| far(c)), "{}: ramp too close to the background", t.name);
            assert!(t.palette.iter().all(|&c| far(c)), "{}: tint too close to the background", t.name);
            assert!(far(t.mesh), "{}: mesh color too close to the background", t.name);
        }
    }

    #[test]
    #[expect(clippy::float_cmp_const, reason = "the very same constant, bit for bit")]
    fn mid_tones_read_on_both() {
        let far_from = |c: [f32; 3], bg: [f32; 3]| (mean(c) - mean(bg)).abs() > 0.2;
        for (name, c) in [("MESH", MESH), ("ramp low", THUMB_RAMP[0]), ("ramp high", THUMB_RAMP[1])] {
            for bg in [[250. / 255.; 3], [36. / 255.; 3]] {
                assert!(far_from(c, bg), "{name} too close to a background of {}", bg[0]);
            }
        }
        assert_eq!(LIGHT.mesh, MESH);
        assert_eq!(DARK.mesh, MESH);
    }

    #[test]
    #[expect(clippy::float_cmp, reason = "equal means the very same bits: the palette first, no repeats")]
    fn tints_distinct_and_readable() {
        for t in THEMES {
            assert!((0..6).all(|i| t.tint(i) == t.palette[i]), "{}: the palette comes first", t.name);
            let tints: Vec<[f32; 3]> = (0..256).map(|i| t.tint(i)).collect();
            let far_bg = |c: [f32; 3]| (mean(c) - mean(t.bg)).abs() > 0.2;
            assert!(tints.iter().all(|&c| far_bg(c)), "{}: a tint too close to the background", t.name);
            let d = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).map(|(x, y)| (x - y).powi(2)).sum::<f32>().sqrt();
            for i in 0..24 {
                for j in 0..i {
                    assert!(d(tints[i], tints[j]) > 0.08, "{}: tints {j} and {i} look alike", t.name);
                }
            }
            for i in 0..256 {
                for j in 0..i {
                    assert!(tints[i] != tints[j], "{}: tints {j} and {i} equal", t.name);
                }
            }
        }
    }

    /// Relative luminance (WCAG): sRGB undone, then Rec. 709's weights.
    fn luminance(c: [f32; 3]) -> f32 {
        let [r, g, b] = c.map(|v| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    // the scale reads as low to high: lighter at every stop, each told
    // from the next, none lost on the background, none near black
    #[test]
    fn scale_lighter_at_every_stop_and_readable() {
        for t in THEMES {
            let s = t.scale();
            let far = |c: [f32; 3]| (mean(c) - mean(t.bg)).abs() > 0.2;
            assert!(s.iter().all(|&c| far(c)), "{}: a stop too close to the background", t.name);
            // small points darken at their edges: no stop near black
            assert!(luminance(s[0]) > 0.15, "{}: the low end is near black", t.name);
            let d = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).map(|(x, y)| (x - y).powi(2)).sum::<f32>().sqrt();
            for (i, w) in s.windows(2).enumerate() {
                assert!(luminance(w[1]) > luminance(w[0]), "{}: stop {} no lighter than {i}", t.name, i + 1);
                assert!(d(w[0], w[1]) > 0.1, "{}: stops {i} and {} look alike", t.name, i + 1);
            }
        }
    }

    #[test]
    fn dark_panels_on_a_dark_background() {
        assert!(!LIGHT.is_dark() && DARK.is_dark());
        let black = Theme { bg: [0.0; 3], ..LIGHT };
        assert!(black.is_dark(), "a custom dark theme");
    }
}

// }}}
