//! What the viewer shows and how: one [`Display`] for all files, and
//! the rules that turn it and a file's [`Overrides`] into the [`Settings`] a
//! layer is drawn with. Pure data, no GL. Each file's style and what
//! its legend row says are in `styles`, what a user can do to them in `act`.

// ======================================== Sub-modules ======================================== {{{

mod act;
pub(crate) mod styles;

// }}}

// ======================================== Re-exports ========================================= {{{

pub(crate) use act::{DisplayAction, Switch, act, pick_tint};

// }}}

// ========================================== Imports ========================================== {{{

use tridi_render::Shade;

use crate::{
    color::ColorMode,
    document::{Caps, Overrides},
};

// }}}

// ========================================= Constants ========================================= {{{

/// Point size in logical pixels: the start, and the factor of + and -.
pub(crate) const POINT_SIZE: f32 = 2.0;

pub(crate) const POINT_STEP: f32 = 1.25;

/// The steps of + and - a point size can be from the start, the most that
/// keep it within 1 to 20 px: about 1.0 px to 18.6 px.
pub(crate) const STEP_MIN: i32 = -3;

pub(crate) const STEP_MAX: i32 = 10;

/// The order C steps through the modes, a file's fields after them by name.
/// A mode forgotten in `modes` doesn't compile; one forgotten here is never
/// constructed, which the compiler warns of.
const MODES: [ColorMode; 7] = [
    ColorMode::Auto,
    ColorMode::Rgb,
    ColorMode::Tint,
    ColorMode::Normals,
    ColorMode::Axis(0),
    ColorMode::Axis(1),
    ColorMode::Axis(2),
];

// }}}

// ============================================ Types ========================================== {{{

/// The all-files value of every setting.
#[expect(clippy::struct_excessive_bools, reason = "four independent switches, set by four keys")]
pub(crate) struct Display {
    /// the point size, in steps of + and - from the start: see [`point_size`]
    pub size_step: i32,
    pub color: ColorMode,
    pub wire: bool,
    /// S: meshes in the other of their shadings (`Style::other_shading`)
    pub other_shading: bool,
    pub cull: bool,
    pub normals: bool,
}

impl Default for Display {
    fn default() -> Self {
        Self {
            size_step: 0,
            color: ColorMode::Auto,
            wire: false,
            other_shading: false,
            cull: false,
            normals: false,
        }
    }
}

/// The settings a layer is drawn with: color never `Auto`, never a mode the file lacks.
#[expect(clippy::struct_excessive_bools, reason = "four independent switches, set by four keys")]
pub(crate) struct Settings {
    /// logical pixels
    pub size: f32,
    pub color: ColorMode,
    pub tint: [f32; 3],
    pub wire: bool,
    pub other_shading: bool,
    pub cull: bool,
    pub normals: bool,
}

// }}}

// ========================================== Rules ============================================ {{{

/// The point size `step` steps of + and - from the start, logical pixels:
/// `POINT_SIZE` times `POINT_STEP` to the step, held within
/// `STEP_MIN..=STEP_MAX`. Sizes on one series: two files the same number of
/// steps apart always compare the same, the same step is the very same size.
pub(crate) fn point_size(step: i32) -> f32 {
    POINT_SIZE * POINT_STEP.powi(step.clamp(STEP_MIN, STEP_MAX))
}

/// The modes a file offers, in C's order. A mesh has no ramps and no fields.
fn modes(c: &Caps) -> Vec<ColorMode> {
    use ColorMode::{Auto, Axis, Field, Height, Normals, Rgb, Tint};
    let offers = |m: &ColorMode| match m {
        Auto | Tint => true,
        Rgb => c.mesh || c.rgb,
        Normals => !c.mesh && c.normals,
        Axis(_) => !c.mesh,
        // the fields come after these, by name; the height ramp is no step
        Field(_) | Height => false,
    };
    let mut v: Vec<ColorMode> = MODES.into_iter().filter(offers).collect();
    if !c.mesh {
        let mut names: Vec<&String> = c.fields.iter().collect();
        names.sort();
        v.extend(names.into_iter().map(|n| Field(n.clone())));
    }
    v
}

/// The modes any file offers, in the same order: fields by name, so two
/// files with `curvature` share one step.
fn union_modes<'a>(all: impl IntoIterator<Item = &'a Caps>) -> Vec<ColorMode> {
    use ColorMode::Field;
    let per_file: Vec<Vec<ColorMode>> = all.into_iter().map(modes).collect();
    let any = |m: &ColorMode| per_file.iter().any(|v| v.contains(m));
    let mut names: Vec<&String> = per_file
        .iter()
        .flatten()
        .filter_map(|m| if let Field(n) = m { Some(n) } else { None })
        .collect();
    names.sort();
    names.dedup();
    MODES
        .into_iter()
        .filter(any)
        .chain(names.into_iter().map(|n| Field(n.clone())))
        .collect()
}

/// A layer's effective settings: its overrides, else the all-files value,
/// `tint` its file's base one, `several` whether other files are open. A
/// mode the file lacks shows its auto; normals need normals, which a mesh
/// always has.
pub(crate) fn settings(all: &Display, o: &Overrides, c: &Caps, tint: [f32; 3], several: bool) -> Settings {
    let wanted = o.color.as_ref().unwrap_or(&all.color);
    let color = if *wanted != ColorMode::Auto && modes(c).contains(wanted) {
        wanted.clone()
    } else {
        c.auto(several)
    };
    Settings {
        size: point_size(all.size_step.saturating_add(o.size_offset.unwrap_or(0))),
        color,
        tint: o.tint.unwrap_or(tint),
        wire: o.wire.unwrap_or(all.wire),
        other_shading: o.other_shading.unwrap_or(all.other_shading),
        cull: o.cull.unwrap_or(all.cull),
        normals: o.normals.unwrap_or(all.normals) && (c.normals || c.mesh),
    }
}

/// The shader's shade for mode `m` of a file whose fields are `fields` (in
/// file order, as the scene got them): a field by its index. `Auto`, or a
/// field the file lacks, is the height ramp, as the scene draws what it can't.
pub(crate) fn shade(m: &ColorMode, fields: &[String]) -> Shade {
    match m {
        ColorMode::Rgb => Shade::Rgb,
        ColorMode::Tint => Shade::Tint,
        ColorMode::Normals => Shade::Normals,
        ColorMode::Axis(a) => Shade::Axis(*a),
        ColorMode::Field(name) => fields.iter().position(|f| f == name).map_or(Shade::Height, Shade::Field),
        ColorMode::Auto | ColorMode::Height => Shade::Height,
    }
}

// }}}

// ============================================ Tests ========================================== {{{

#[cfg(test)]
mod tests {
    use super::ColorMode::{Auto, Axis, Field, Height, Rgb, Tint};
    use super::*;
    use crate::color::next;

    fn cloud(rgb: bool, normals: bool, fields: &[&str]) -> Caps {
        Caps {
            mesh: false,
            rgb,
            one_color: false,
            normals,
            fields: fields.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    #[test]
    fn display_starts_as_today() {
        let all = Display::default();
        assert_eq!(all.size_step, 0);
        assert_eq!(all.color, Auto);
    }

    #[test]
    fn modes_in_order() {
        let c = cloud(true, true, &["intensity", "curvature"]);
        assert_eq!(
            modes(&c),
            [
                Auto,
                Rgb,
                Tint,
                ColorMode::Normals,
                Axis(0),
                Axis(1),
                Axis(2),
                Field("curvature".into()),
                Field("intensity".into())
            ]
        );
        assert_eq!(
            modes(&Caps {
                mesh: true,
                rgb: true,
                ..cloud(false, false, &[])
            }),
            [Auto, Rgb, Tint]
        );
    }

    #[test]
    fn c_comes_back_to_auto() {
        let among = modes(&cloud(false, false, &[]));
        let mut m = Auto;
        for _ in 0..among.len() {
            m = next(&m, &among);
        }
        assert_eq!(m, Auto);
    }

    #[test]
    fn mode_a_file_lacks_shows_auto() {
        let all = Display {
            color: Field("intensity".into()),
            ..Display::default()
        };
        let s = settings(&all, &Overrides::default(), &cloud(false, false, &[]), [0.1; 3], false);
        assert_eq!(s.color, Height); // its auto
        let mesh = Caps {
            mesh: true,
            rgb: true,
            ..cloud(false, false, &[])
        };
        let all = Display {
            color: Axis(0),
            ..Display::default()
        };
        assert_eq!(settings(&all, &Overrides::default(), &mesh, [0.1; 3], false).color, Rgb);
    }

    #[test]
    fn override_wins_and_survives_all_files_change() {
        let o = Overrides {
            color: Some(Tint),
            size_offset: Some(5),
            ..Overrides::default()
        };
        let mut all = Display::default();
        all.color = next(&all.color, &modes(&cloud(true, false, &[])));
        let s = settings(&all, &o, &cloud(true, false, &[]), [0.3; 3], false);
        assert_eq!((s.color, s.size, s.tint), (Tint, point_size(5), [0.3; 3]));
    }

    #[test]
    fn normals_off_without_normals() {
        let all = Display {
            normals: true,
            ..Display::default()
        };
        assert!(!settings(&all, &Overrides::default(), &cloud(false, false, &[]), [0.0; 3], false).normals);
        let mesh = Caps {
            mesh: true,
            ..cloud(false, false, &[])
        };
        assert!(settings(&all, &Overrides::default(), &mesh, [0.0; 3], false).normals);
    }

    #[test]
    fn field_by_its_index_in_the_file() {
        let fields = ["z_score".to_owned(), "intensity".to_owned()];
        assert_eq!(shade(&Field("intensity".into()), &fields), Shade::Field(1));
        assert_eq!(shade(&Field("label".into()), &fields), Shade::Height);
        assert_eq!(shade(&Axis(0), &fields), Shade::Axis(0));
        // the start's height ramp is not Z's scale
        assert_eq!((shade(&Auto, &fields), shade(&Axis(2), &fields)), (Shade::Height, Shade::Axis(2)));
    }

    // the steps go as far as 1 to 20 px allow, and no farther
    #[test]
    fn point_sizes_within_bounds() {
        const POINT_MIN: f32 = 1.0;
        const POINT_MAX: f32 = 20.0;
        let size = |k: i32| POINT_SIZE * POINT_STEP.powi(k);
        assert!(size(STEP_MIN) >= POINT_MIN && size(STEP_MIN - 1) < POINT_MIN);
        assert!(size(STEP_MAX) <= POINT_MAX && size(STEP_MAX + 1) > POINT_MAX);
        assert_eq!(
            (point_size(0), point_size(-40), point_size(40)),
            (POINT_SIZE, size(STEP_MIN), size(STEP_MAX))
        );
    }

    #[test]
    fn union_by_name() {
        let (a, b) = (cloud(false, false, &["curvature"]), cloud(true, false, &["curvature", "intensity"]));
        let u = union_modes([&a, &b]);
        assert_eq!(u.iter().filter(|m| **m == Field("curvature".into())).count(), 1);
        assert!(u.contains(&Rgb) && u.contains(&Field("intensity".into())));
    }
}

// }}}
