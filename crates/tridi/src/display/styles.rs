//! How each file is drawn: the style of its layer, whether N draws its
//! normals, and what its legend row says of it.

// ========================================== Imports ========================================== {{{

use tridi_render::{LayerId, Style};

use crate::{
    Theme,
    color::ColorMode,
    display::{Display, Settings, Switch, point_size, settings, shade},
    document::{Document, Entry, Overrides},
    file_id::FileId,
};

// }}}

// =========================================== Styles ========================================== {{{

/// A file's tint, its own or its base one in `theme`, once it's shown.
pub(crate) fn file_tint(f: &Entry, theme: &Theme) -> Option<[f32; 3]> {
    f.caps()?;
    Some(f.overrides.tint.unwrap_or_else(|| f.base_tint(theme)))
}

/// The style of each layer drawn this frame, by its id, sizes in
/// physical pixels at `dpr`.
pub(crate) fn styles(all: &Display, doc: &Document, theme: &Theme, dpr: f32) -> Vec<(LayerId, Style)> {
    let per_file = file_styles(all, doc, theme, dpr);
    let files = doc.entries().iter().zip(per_file);
    let styles = layer_styles(base_style(all, dpr), files);
    styles.into_iter().map(|(id, style)| (id.layer(), style)).collect()
}

/// Each file's style, in legend order (None while it isn't shown): its
/// settings over `all`, its base tint `theme`'s, sizes times `dpr`.
pub(crate) fn file_styles(all: &Display, doc: &Document, theme: &Theme, dpr: f32) -> Vec<Option<Style>> {
    (doc.entries().iter())
        .map(|f| {
            let c = f.caps()?;
            let s = settings(all, &f.overrides, c, f.base_tint(theme), doc.several());
            Some(Style {
                size: s.size * dpr,
                shade: shade(&s.color, &c.fields),
                tint: s.tint,
                wire: s.wire,
                other_shading: s.other_shading,
                cull: s.cull,
                ..Style::default()
            })
        })
        .collect()
}

/// The style of a layer no shown file owns (a STEP file that failed after
/// some solids were in): the all-files settings, its own colors.
fn base_style(all: &Display, dpr: f32) -> Style {
    Style {
        size: point_size(all.size_step) * dpr,
        wire: all.wire,
        other_shading: all.other_shading,
        cull: all.cull,
        ..Style::default()
    }
}

/// The style of each layer drawn, by its file's id: a visible file's own
/// once shown, `base` while it isn't (a STEP file that failed after some
/// solids were in); a hidden file, or one with no layer, isn't listed.
/// `files` is each file and its style if shown.
fn layer_styles<'a>(base: Style, files: impl Iterator<Item = (&'a Entry, Option<Style>)>) -> Vec<(FileId, Style)> {
    files
        .filter(|(f, _)| f.in_scene && f.visible)
        .map(|(f, own)| (f.id, own.unwrap_or(base)))
        .collect()
}

/// The files N draws the normals of, by their place in the legend:
/// shown, with normals on and some to draw.
pub(crate) fn normals_on(all: &Display, doc: &Document) -> Vec<usize> {
    (doc.entries().iter().enumerate())
        .filter(|(_, f)| {
            let wanted = f
                .caps()
                .is_some_and(|c| settings(all, &f.overrides, c, [0.0; 3], doc.several()).normals);
            f.is_on() && wanted && has_normals(f)
        })
        .map(|(i, _)| i)
        .collect()
}

/// Whether it has normals to draw: a cloud's, or a mesh's vertices'.
fn has_normals(f: &Entry) -> bool {
    f.geometry.as_ref().is_some_and(|g| !g.normals().is_empty())
}

// }}}

// =========================================== Looks =========================================== {{{

/// What a file's legend row says of how it's drawn, beyond its name.
pub(crate) struct Look {
    /// the swatch: the tint while the points (or the mesh) show it
    pub(crate) swatch: Option<[f32; 3]>,
    /// its point size as drawn, logical px, when it isn't all files'
    pub(crate) size: Option<f32>,
    /// its color mode, when it isn't auto; auto, when it keeps that against all files' mode
    pub(crate) mode: Option<ColorMode>,
    /// W S B N: its own values that aren't all files'
    pub(crate) switches: Vec<(Switch, bool)>,
}

/// What each file's legend row says of how it's drawn.
pub(crate) fn looks(all: &Display, doc: &Document, theme: &Theme) -> Vec<Option<Look>> {
    (doc.entries().iter())
        .map(|f| {
            let c = f.caps()?;
            let s = settings(all, &f.overrides, c, f.base_tint(theme), doc.several());
            Some(Look {
                swatch: (s.color == ColorMode::Tint).then_some(s.tint),
                size: legend_size(all, &s),
                mode: legend_mode(all, &f.overrides, &s.color),
                switches: (Switch::ALL.into_iter())
                    .filter_map(|w| Some((w, w.differs(all, &f.overrides, c)?)))
                    .collect(),
            })
        })
        .collect()
}

/// The point size a file's legend row says, logical px: the file's as
/// drawn, when it isn't all files' drawn size.
pub(super) fn legend_size(all: &Display, s: &Settings) -> Option<f32> {
    // the same step is the very same size, bit for bit
    (s.size.to_bits() != point_size(all.size_step).to_bits()).then_some(s.size)
}

/// The mode a file's legend row names, `shown` the one it's drawn in: the
/// one it wants when that isn't auto and it has it; auto when C left the
/// file there while all files are on another mode, which it then won't follow.
fn legend_mode(all: &Display, o: &Overrides, shown: &ColorMode) -> Option<ColorMode> {
    if o.color == Some(ColorMode::Auto) && all.color != ColorMode::Auto {
        return Some(ColorMode::Auto);
    }
    let wanted = o.color.as_ref().unwrap_or(&all.color);
    (*wanted != ColorMode::Auto && shown == wanted).then(|| shown.clone())
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        DARK, LIGHT,
        document::{Caps, State, flip_all},
        math::{AxisAlignedBoundingBox, vec3},
        test_support::{shown, tinted},
    };
    use tridi_render::Shade;

    // a switch while a file has a picked color: it keeps it, the rest follow
    #[test]
    fn switch_keeps_picked_colors() {
        let (mut doc, ids) = shown(vec![tinted(&[]), tinted(&[])]);
        let picked = [0.1, 0.2, 0.3];
        let o = &mut doc.get_mut(ids[0]).unwrap().overrides;
        o.tint = Some(picked);
        o.color = Some(ColorMode::Tint);
        assert_eq!(file_tint(&doc.entries()[0], &DARK), Some(picked));
        assert_eq!(file_tint(&doc.entries()[1], &DARK), Some(DARK.tint(1)));
        assert_ne!(DARK.tint(1), LIGHT.tint(1), "the themes' tints differ");
        let styles = file_styles(&Display::default(), &doc, &DARK, 1.0);
        let drawn: Vec<[f32; 3]> = styles.iter().map(|s| s.unwrap().tint).collect();
        assert_eq!(drawn, [picked, DARK.tint(1)]);
    }

    // a file C left on auto, while all files are on another mode: its row
    // says auto, why C on all files passes it by
    #[test]
    fn legend_names_a_files_own_auto() {
        let all = Display {
            color: ColorMode::Axis(2),
            ..Display::default()
        };
        let own = Overrides {
            color: Some(ColorMode::Auto),
            ..Overrides::default()
        };
        assert_eq!(legend_mode(&all, &own, &ColorMode::Tint), Some(ColorMode::Auto));
        // without its own, on the all-files mode it lacks: nothing
        assert_eq!(legend_mode(&all, &Overrides::default(), &ColorMode::Tint), None);
        // all files on auto too: the file's auto is no news
        assert_eq!(legend_mode(&Display::default(), &own, &ColorMode::Tint), None);
    }

    // W S B N on one row: it says what the file does unlike the others, on
    // or off, and nothing of a switch that changes nothing on it
    #[test]
    fn a_row_says_its_own_switches() {
        let mesh = Caps { mesh: true, ..tinted(&[]) };
        let (mut doc, ids) = shown(vec![mesh, tinted(&[])]);
        let all = Display {
            cull: true,
            ..Display::default()
        };
        for &id in &ids {
            let o = &mut doc.get_mut(id).unwrap().overrides;
            (o.wire, o.cull, o.other_shading) = (Some(true), Some(false), Some(false));
        }
        let looks = looks(&all, &doc, &DARK);
        let own: Vec<_> = looks.iter().map(|l| l.as_ref().unwrap().switches.clone()).collect();
        assert_eq!(own, [vec![(Switch::Wire, true), (Switch::Cull, false)], vec![]]);
    }

    // on for all files: said only while some file shows it
    #[test]
    fn a_switch_is_on_if_a_file_shows_it() {
        let all = Display {
            wire: true,
            normals: true,
            ..Display::default()
        };
        let on = |caps| {
            let (doc, _) = shown(caps);
            Switch::ALL.into_iter().filter(|w| w.is_on(&all, &doc)).collect::<Vec<_>>()
        };
        let (cloud, mut mesh, mut normals) = (tinted(&[]), tinted(&[]), tinted(&[]));
        (mesh.mesh, normals.normals) = (true, true);
        assert_eq!(on(vec![cloud]), []);
        assert_eq!(on(vec![normals]), [Switch::Normals]);
        assert_eq!(on(vec![mesh]), [Switch::Wire, Switch::Normals]);
    }

    // a layer whose file failed after some solids: still a style, the all-files one
    #[test]
    fn every_layer_has_a_style() {
        let all = Display {
            wire: true,
            size_step: 1,
            ..Display::default()
        };
        let own = Style {
            shade: Shade::Tint,
            ..Style::default()
        };
        // one loading with nothing in, one shown, one failed after some solids
        let (mut doc, ids) = shown(vec![tinted(&[]), tinted(&[]), tinted(&[])]);
        let loading = doc.get_mut(ids[0]).unwrap();
        (loading.in_scene, loading.state) = (false, State::Loading);
        doc.get_mut(ids[2]).unwrap().state = State::Failed;
        let styles = layer_styles(base_style(&all, 2.0), doc.entries().iter().zip([None, Some(own), None]));
        assert_eq!(styles.len(), 2);
        assert_eq!(styles[0], (ids[1], own));
        let (failed, base) = styles[1];
        assert_eq!(failed, ids[2]);
        assert_eq!((base.wire, base.size, base.shade), (true, 2.0 * point_size(1), Shade::Rgb));
    }

    // a hidden file's layer: no style, not drawn
    #[test]
    fn a_hidden_file_is_not_drawn() {
        let (mut doc, ids) = shown(vec![tinted(&[]), tinted(&[])]);
        doc.get_mut(ids[1]).unwrap().visible = false;
        let all = Display::default();
        let per_file = file_styles(&all, &doc, &LIGHT, 1.0);
        let files = doc.entries().iter().zip(per_file);
        let styles = layer_styles(base_style(&all, 1.0), files);
        assert_eq!(styles.len(), 1);
        assert_eq!(styles[0].0, ids[0], "the visible one is drawn, the hidden one not listed");
    }

    // a STEP file that failed after some solids: in the bounds, drawn in
    // the all-files style, and on for A
    #[test]
    fn failed_files_solids_stay() {
        let (mut doc, ids) = shown(vec![tinted(&[]), tinted(&[])]);
        let unit = |at: f32| AxisAlignedBoundingBox::new_with_positions(&[vec3(at, at, at), vec3(at + 1.0, at + 1.0, at + 1.0)]);
        doc.get_mut(ids[0]).unwrap().placed = unit(0.0);
        let failed = doc.get_mut(ids[1]).unwrap();
        (failed.placed, failed.state) = (unit(2.0), State::Failed);
        let bb = doc.bounds();
        assert_eq!((bb.min(), bb.max()), (vec3(0.0, 0.0, 0.0), vec3(3.0, 3.0, 3.0)));
        let all = Display::default();
        let per_file = file_styles(&all, &doc, &LIGHT, 1.0);
        let files = doc.entries().iter().zip(per_file);
        assert_eq!(layer_styles(base_style(&all, 1.0), files)[1], (ids[1], base_style(&all, 1.0)));
        // the shown file off, the failed one's solids still on: A turns
        // the rest off, which they are, so nothing flips
        doc.get_mut(ids[0]).unwrap().visible = false;
        assert_eq!(flip_all(doc.entries()), []);
    }

    #[test]
    fn field_shade_is_the_index_in_the_file() {
        let (doc, _) = shown(vec![tinted(&["z_score", "intensity"])]);
        let all = Display {
            color: ColorMode::Field("intensity".into()),
            size_step: 1,
            ..Display::default()
        };
        let s = file_styles(&all, &doc, &LIGHT, 2.0)[0].unwrap();
        assert_eq!((s.shade, s.size), (Shade::Field(1), 2.0 * point_size(1)));
    }
}

// }}}
