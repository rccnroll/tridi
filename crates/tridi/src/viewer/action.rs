//! What a user can do in the window, one `Action` each, whether it came
//! from a key, the mouse or the frame; the panels it opens and closes, and
//! the rules for how each file is drawn.

// ========================================== Imports ========================================== {{{

use three_d::{Modifiers, MouseButton, PhysicalPoint, Vec3};

use super::{
    camera::{View, ViewSpec},
    document::{Document, Entry},
    load::State,
};
use crate::{
    FileId, Style, Theme,
    display::{Caps, ColorMode, Display, Overrides, STEP_MAX, STEP_MIN, Settings, modes, next, point_size, settings, shade, union_modes},
};

// }}}

// ========================================== Actions ========================================== {{{

/// A mesh setting W, S, B and N flip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Switch {
    Wire,
    Flat,
    Cull,
    Normals,
}

/// One thing a user can do. A file's action names it by id; None is all files.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Action {
    /// 1 3 7 9: frame the scene from this view
    SetView(View),
    /// R: the start's view and field of view
    Reset,
    /// O: orthographic or perspective
    Ortho,
    /// H J K L: an orbit step
    Orbit { dx: f32, dy: f32 },
    /// Shift + H J K L: a pan step
    Pan { dx: f32, dy: f32 },
    /// [ ], Shift + wheel: the field of view this many steps wider
    Fov(i32),
    /// a drag with `button` down, `delta` logical pixels, the cursor at `at`
    Drag {
        button: MouseButton,
        delta: (f32, f32),
        at: PhysicalPoint,
        mods: Modifiers,
    },
    /// the wheel on the view, `y` wheel units
    Zoom { y: f32, mods: Modifiers },
    /// a double click at this physical pixel, from the top left: the next
    /// frame reads the depth there
    OrbitAt((f32, f32)),
    /// what the frame found under a double click: orbit around it, or on
    /// the background (None) reset
    OrbitAround(Option<Vec3>),
    /// Ctrl+C off the picks panel
    CopyView,
    /// Ctrl+V
    Paste,
    /// a view pasted
    SetCamera(ViewSpec),
    /// X: the axis triad
    Axes,
    /// G: the ground grid
    Grid,
    /// + -, Alt + wheel, the wheel on a legend row: the point size `by` steps bigger
    Resize { target: Option<FileId>, by: i32 },
    /// C: the next color mode
    Cycle(Option<FileId>),
    /// W S B N
    Flip { switch: Switch, target: Option<FileId> },
    /// a click on a legend row: that file off or on
    Toggle(FileId),
    /// A: every file off, or all back on
    ToggleAll,
    /// a right click on a legend row: that file back to the all-files settings
    ResetFile(FileId),
    /// a click on a legend swatch: its color picker
    OpenPicker(FileId),
    /// a press outside the color picker
    ClosePicker,
    /// a color the picker gave the file
    PickColor(FileId, [f32; 3]),
    /// I: the legend
    Legend,
    /// ? or F1: the keys
    Help,
    /// Shift + click at this logical pixel
    Pick((f32, f32)),
    /// the mesh surface the frame found under a Shift click
    PickSurface(Vec3),
    /// pick `n` (0-based) taken off, or the last one
    Unpick(Option<usize>),
    /// Delete: every pick off
    ClearPicks,
    /// a click on pick row `n`, or Ctrl+C on the panel (None: all)
    CopyPicks(Option<usize>),
    /// the wheel on the picks panel
    ScrollPicks { up: bool },
    /// P: the picks panel
    PicksPanel,
    /// the desktop switched theme
    SetTheme(&'static Theme),
    /// F12
    Screenshot,
    /// F11, Alt+Enter
    Fullscreen,
    /// Esc: closes the color picker if it's open, else quits
    Escape,
    /// Q
    Quit,
}

// }}}

// ========================================== Panels =========================================== {{{

/// What shows over the scene.
#[derive(Debug, Default)]
pub(crate) struct Panels {
    /// I: the legend, on from the start with several files
    pub(crate) legend: bool,
    /// ? or F1: the keys
    pub(crate) help: bool,
    /// P: the picks panel, opened by the first pick
    pub(crate) picks: bool,
    /// the first pick the panel shows, scrolled with the wheel; None follows the newest
    pub(crate) top: Option<usize>,
    /// the file whose color picker is open: the mouse goes to egui, not to the view
    pub(crate) picker: Option<FileId>,
}

/// Esc: closes the color picker if it's open (true); else it quits.
pub(crate) fn close_picker(picker: &mut Option<FileId>) -> bool {
    picker.take().is_some()
}

// }}}

// ========================================== Display ========================================== {{{

/// Each shown file's base tint from `theme`; a color picked is an override,
/// left alone.
pub(crate) fn retint(files: &mut [Entry], theme: &Theme) {
    for f in files {
        if let State::Shown { tint, .. } = &mut f.state {
            *tint = theme.tint(f.slot);
        }
    }
}

/// A file's tint, its own or its base one, once it's shown.
pub(crate) fn file_tint(f: &Entry) -> Option<[f32; 3]> {
    let State::Shown { tint, .. } = &f.state else {
        return None;
    };
    Some(f.overrides.tint.unwrap_or(*tint))
}

/// What a file can show, None while it isn't (loading, failed).
pub(crate) fn caps(f: &Entry) -> Option<&Caps> {
    match &f.state {
        State::Shown { caps, .. } => Some(caps),
        State::Loading | State::Failed => None,
    }
}

/// Each file's style, in legend order (None while it isn't shown): its
/// settings over `all`, its tint `theme.tint(slot)`, sizes times `dpr`.
pub(crate) fn file_styles(all: &Display, files: &[Entry], theme: &Theme, dpr: f32) -> Vec<Option<Style>> {
    (files.iter())
        .map(|f| {
            let c = caps(f)?;
            let s = settings(all, &f.overrides, c, theme.tint(f.slot));
            Some(Style {
                size: s.size * dpr,
                shade: shade(&s.color, &c.fields),
                tint: s.tint,
                wire: s.wire,
                flat: s.flat,
                cull: s.cull,
                ..Style::default()
            })
        })
        .collect()
}

/// The style of a layer no shown file owns (a STEP file that failed after
/// some solids were in): the all-files settings, its own colors.
pub(crate) fn base_style(all: &Display, dpr: f32) -> Style {
    Style {
        size: point_size(all.size_step) * dpr,
        wire: all.wire,
        flat: all.flat,
        cull: all.cull,
        ..Style::default()
    }
}

/// Each of the scene's layers' style, None for one not drawn: a visible
/// file's own once shown, `base` while it isn't (a STEP file that failed
/// after some solids were in); a hidden file's None. `files` is each
/// file's layer, whether it's visible, and its style if shown.
pub(crate) fn layer_styles(base: Style, files: impl Iterator<Item = (Option<usize>, bool, Option<Style>)>) -> Vec<Option<Style>> {
    let mut styles = vec![];
    for (layer, visible, own) in files {
        let Some(layer) = layer else { continue };
        if styles.len() <= layer {
            styles.resize(layer + 1, None);
        }
        if let Some(slot) = styles.get_mut(layer) {
            *slot = visible.then(|| own.unwrap_or(base));
        }
    }
    styles
}

/// A: the shown files to turn off or on, in legend order: all off while
/// any file drawn is on, else all on. A file is drawn once it has a layer,
/// so one that failed after some solids counts, and one loading or failed
/// with nothing in doesn't.
pub(crate) fn flip_all(files: &[Entry]) -> Vec<FileId> {
    let on = !files.iter().any(|f| f.layer.is_some() && f.visible);
    (files.iter())
        .filter(|f| matches!(f.state, State::Shown { .. }) && f.visible != on)
        .map(|f| f.id)
        .collect()
}

/// W, S, B, N: the `switch` flipped on the `target` file, else on all files.
pub(crate) fn flip_switch(all: &mut Display, doc: &mut Document, switch: Switch, target: Option<FileId>) {
    let own = target.and_then(|id| doc.get_mut(id)).map(|e| &mut e.overrides);
    let (all, own) = match switch {
        Switch::Wire => (&mut all.wire, own.map(|o| &mut o.wire)),
        Switch::Flat => (&mut all.flat, own.map(|o| &mut o.flat)),
        Switch::Normals => (&mut all.normals, own.map(|o| &mut o.normals)),
        Switch::Cull => (&mut all.cull, own.map(|o| &mut o.cull)),
    };
    flip(all, own);
}

/// W, S, B: a switch flipped, the `own` file's from what it shows (its
/// value or `all`'s), else `all`, its overrides kept.
fn flip(all: &mut bool, own: Option<&mut Option<bool>>) {
    match own {
        Some(o) => *o = Some(!o.unwrap_or(*all)),
        None => *all = !*all,
    }
}

/// C: the `target` file's next color mode among its own, from the one it
/// shows (auto when the mode it's given is one it lacks); without a target,
/// all files' next mode among any file's, overrides kept. A step that
/// changes no file's colors (RGB right after auto, when auto is RGB) is
/// skipped, so every press shows; auto never is, so C always comes back to
/// the startup look. A file not shown yet has no modes:
/// nothing changes.
pub(crate) fn cycle(all: &mut Display, doc: &mut Document, target: Option<FileId>) {
    // the colors every shown file gets: what a step must change
    let colors = |all: &Display, doc: &Document| -> Vec<ColorMode> {
        (doc.entries().iter())
            .filter_map(|f| Some(settings(all, &f.overrides, caps(f)?, [0.0; 3]).color))
            .collect()
    };
    let before = colors(all, doc);
    let Some(id) = target else {
        let among = union_modes(doc.entries().iter().filter_map(caps));
        for _ in 0..among.len() {
            all.color = next(&all.color, &among);
            if all.color == ColorMode::Auto || colors(all, doc) != before {
                break;
            }
        }
        return;
    };
    let Some(f) = doc.get(id) else { return };
    let Some(c) = caps(f) else { return };
    let among = modes(c);
    let wanted = f.overrides.color.as_ref().unwrap_or(&all.color);
    let mut m = if among.contains(wanted) { wanted.clone() } else { ColorMode::Auto };
    for _ in 0..among.len() {
        m = next(&m, &among);
        if let Some(f) = doc.get_mut(id) {
            f.overrides.color = Some(m.clone());
        }
        if m == ColorMode::Auto || colors(all, doc) != before {
            break;
        }
    }
}

/// The point size a file's legend row says, logical px: the file's as
/// drawn, when it isn't all files' drawn size.
pub(crate) fn legend_size(all: &Display, s: &Settings) -> Option<f32> {
    // the same step is the very same size, bit for bit
    (s.size.to_bits() != point_size(all.size_step).to_bits()).then_some(s.size)
}

/// The mode a file's legend row names, `shown` the one it's drawn in: the
/// one it wants when that isn't auto and it has it; auto when C left the
/// file there while all files are on another mode, which it then won't follow.
pub(crate) fn legend_mode(all: &Display, o: &Overrides, shown: &ColorMode) -> Option<ColorMode> {
    if o.color == Some(ColorMode::Auto) && all.color != ColorMode::Auto {
        return Some(ColorMode::Auto);
    }
    let wanted = o.color.as_ref().unwrap_or(&all.color);
    (*wanted != ColorMode::Auto && shown == wanted).then(|| shown.clone())
}

/// The point size `by` steps bigger (+ and -, Alt + wheel, the wheel on a
/// legend row), within `STEP_MIN..=STEP_MAX`: the `target` file's, from the
/// size it's drawn at, kept as steps from all files'; or all files', each
/// file's steps from theirs kept.
pub(crate) fn resize(all: &mut Display, doc: &mut Document, target: Option<FileId>, by: i32) {
    let within = |k: i32| k.clamp(STEP_MIN, STEP_MAX);
    match target.and_then(|id| doc.get_mut(id)).map(|f| &mut f.overrides) {
        Some(o) => {
            let drawn = within(all.size_step.saturating_add(o.size_offset.unwrap_or(0)));
            o.size_offset = Some(within(drawn.saturating_add(by)) - all.size_step);
        }
        None => all.size_step = within(all.size_step.saturating_add(by)),
    }
}

/// A right click on the file `id`'s legend row: back to the all-files settings.
pub(crate) fn reset(doc: &mut Document, id: FileId) {
    if let Some(f) = doc.get_mut(id) {
        f.overrides = Overrides::default();
    }
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DARK, LIGHT, Shade, display::POINT_STEP};
    use std::iter;
    use three_d::{AxisAlignedBoundingBox, vec3};

    #[test]
    fn esc_closes_the_picker_before_it_quits() {
        let mut picker = Some(FileId(1));
        assert!(close_picker(&mut picker), "the first Esc closes the picker");
        assert_eq!(picker, None);
        assert!(!close_picker(&mut picker), "the next one quits");
    }

    fn tinted(fields: &[&str]) -> Caps {
        Caps {
            mesh: false,
            rgb: false,
            normals: false,
            fields: fields.iter().map(|s| (*s).to_owned()).collect(),
            auto: ColorMode::Tint,
        }
    }

    /// A document of files shown with these caps, each on its own layer
    /// and with its slot's tint.
    fn shown(caps: Vec<Caps>) -> (Document, Vec<FileId>) {
        let mut doc = Document::new();
        let ids = (caps.into_iter().enumerate())
            .map(|(i, caps)| {
                let id = doc.add(format!("f{i}"), format!("f{i}"));
                let e = doc.get_mut(id).unwrap();
                e.layer = Some(i);
                e.state = State::Shown {
                    caps,
                    tint: LIGHT.tint(i),
                    count: 1,
                    unit: "points",
                    bb: AxisAlignedBoundingBox::EMPTY,
                    loading: false,
                    skipped: 0,
                };
                id
            })
            .collect();
        (doc, ids)
    }

    /// The i-th file's overrides.
    fn own(doc: &Document, i: usize) -> &Overrides {
        &doc.entries()[i].overrides
    }

    // a switch while a file has a picked color: it keeps it, the rest follow
    #[test]
    fn switch_keeps_picked_colors() {
        let (mut doc, _) = shown(vec![tinted(&[]), tinted(&[])]);
        let picked = [0.1, 0.2, 0.3];
        let o = &mut doc.entries_mut()[0].overrides;
        o.tint = Some(picked);
        o.color = Some(ColorMode::Tint);
        retint(doc.entries_mut(), &DARK);
        assert_eq!(file_tint(&doc.entries()[0]), Some(picked));
        assert_eq!(file_tint(&doc.entries()[1]), Some(DARK.tint(1)));
        assert_ne!(DARK.tint(1), LIGHT.tint(1), "the themes' tints differ");
        let styles = file_styles(&Display::default(), doc.entries(), &DARK, 1.0);
        let drawn: Vec<[f32; 3]> = styles.iter().map(|s| s.unwrap().tint).collect();
        assert_eq!(drawn, [picked, DARK.tint(1)]);
    }

    #[test]
    fn display_for_many_files() {
        let (mut doc, ids) = shown(iter::repeat_with(|| tinted(&[])).take(12).collect());
        let mut all = Display::default();
        let before = file_styles(&all, doc.entries(), &LIGHT, 1.0);
        let tints: Vec<[f32; 3]> = before.iter().map(|s| s.unwrap().tint).collect();
        assert!(tints.iter().enumerate().all(|(i, t)| !tints[..i].contains(t)), "{tints:?}");
        assert!(before.iter().all(|s| s.unwrap().shade == Shade::Tint));
        cycle(&mut all, &mut doc, Some(ids[10]));
        let after = file_styles(&all, doc.entries(), &LIGHT, 1.0);
        for (i, (b, a)) in before.iter().zip(&after).enumerate() {
            assert_eq!(i == 10, b != a, "file {i}");
        }
        // C on all files clears no override: file 10 keeps its own mode
        let ten = own(&doc, 10).color.clone();
        cycle(&mut all, &mut doc, None);
        // and skips tint, which every other file shows already
        assert_eq!((own(&doc, 10).color.clone(), all.color.clone()), (ten, ColorMode::Axis(0)));
    }

    #[test]
    fn right_click_resets_every_override() {
        let (mut doc, ids) = shown(vec![tinted(&["intensity"])]);
        let all = Display::default();
        let clean = file_styles(&all, doc.entries(), &LIGHT, 1.0);
        doc.entries_mut()[0].overrides = Overrides {
            size_offset: Some(7),
            color: Some(ColorMode::Field("intensity".into())),
            tint: Some([0.1, 0.2, 0.3]),
            ..Overrides::default()
        };
        assert_ne!(file_styles(&all, doc.entries(), &LIGHT, 1.0), clean);
        reset(&mut doc, ids[0]);
        assert_eq!(file_styles(&all, doc.entries(), &LIGHT, 1.0), clean);
    }

    #[test]
    fn size_on_the_target_from_the_all_files_value() {
        let ((mut doc, ids), mut all) = (shown(vec![tinted(&[]), tinted(&[])]), Display::default());
        resize(&mut all, &mut doc, Some(ids[1]), 1);
        assert_eq!(
            (all.size_step, own(&doc, 0).size_offset, own(&doc, 1).size_offset),
            (0, None, Some(1))
        );
        for _ in 0..40 {
            resize(&mut all, &mut doc, None, 1);
        }
        assert_eq!((all.size_step, own(&doc, 1).size_offset), (STEP_MAX, Some(1)));
        for _ in 0..40 {
            resize(&mut all, &mut doc, Some(ids[1]), -1);
        }
        assert_eq!(own(&doc, 1).size_offset, Some(STEP_MIN - STEP_MAX));
    }

    // + then - is the very size it started from; a file sized down to the
    // bottom and back up is the others' size again, and its row says no ×
    #[test]
    fn sizes_come_back_exactly() {
        let ((mut doc, ids), mut all) = (shown(vec![tinted(&[])]), Display::default());
        let size = |all: &Display, doc: &Document| file_styles(all, doc.entries(), &LIGHT, 1.0)[0].unwrap().size;
        let start = size(&all, &doc);
        resize(&mut all, &mut doc, None, 1);
        resize(&mut all, &mut doc, None, -1);
        assert_eq!(size(&all, &doc), start);
        for _ in 0..40 {
            resize(&mut all, &mut doc, Some(ids[0]), -1);
        }
        for _ in 0..-STEP_MIN {
            resize(&mut all, &mut doc, Some(ids[0]), 1);
        }
        assert_eq!(size(&all, &doc) / point_size(all.size_step), 1.0);
    }

    // the legend says a file's own size in px, as drawn, and only when it
    // isn't all files' drawn size
    #[test]
    fn legend_says_a_files_own_size_in_px() {
        let caps = tinted(&[]);
        let ((mut doc, ids), mut all) = (
            shown(vec![tinted(&[])]),
            Display {
                size_step: 1,
                ..Display::default()
            },
        );
        let said = |all: &Display, doc: &Document| legend_size(all, &settings(all, own(doc, 0), &caps, [0.0; 3]));
        assert_eq!(said(&all, &doc), None);
        for _ in 0..40 {
            resize(&mut all, &mut doc, Some(ids[0]), -1);
        }
        assert_eq!(said(&all, &doc), Some(point_size(STEP_MIN)));
        // all files down to the bound too: the same size, nothing to say
        for _ in 0..40 {
            resize(&mut all, &mut doc, None, -1);
        }
        assert_eq!(said(&all, &doc), None);
    }

    // a file's own size is steps from all files': it follows them, and at
    // the top, where the bound eats its steps, is drawn at all files' size
    #[test]
    fn a_files_size_follows_all_files() {
        let ((mut doc, ids), mut all) = (shown(vec![tinted(&[])]), Display::default());
        let ratio =
            |all: &Display, doc: &Document| file_styles(all, doc.entries(), &LIGHT, 1.0)[0].unwrap().size / point_size(all.size_step);
        resize(&mut all, &mut doc, Some(ids[0]), 2);
        for _ in 0..3 {
            resize(&mut all, &mut doc, None, 1);
        }
        assert_eq!(ratio(&all, &doc), point_size(5) / point_size(3));
        assert!((ratio(&all, &doc) - POINT_STEP.powi(2)).abs() < 1e-5);
        for _ in 0..40 {
            resize(&mut all, &mut doc, None, 1);
        }
        assert_eq!(ratio(&all, &doc), 1.0, "at the top both are drawn at the bound");
        // - on the row from what it shows, + back: the others' size exactly
        resize(&mut all, &mut doc, Some(ids[0]), -1);
        assert_eq!(ratio(&all, &doc), point_size(STEP_MAX - 1) / point_size(STEP_MAX));
        resize(&mut all, &mut doc, Some(ids[0]), 1);
        assert_eq!(ratio(&all, &doc), 1.0);
    }

    #[test]
    fn c_on_a_file_starts_from_what_it_shows() {
        let (mut doc, ids) = shown(vec![tinted(&[])]);
        // all files on a field this file lacks: it shows auto (its tint), so
        // C goes on from auto, past tint, which looks the same
        let mut all = Display {
            color: ColorMode::Field("intensity".into()),
            ..Display::default()
        };
        cycle(&mut all, &mut doc, Some(ids[0]));
        assert_eq!(own(&doc, 0).color, Some(ColorMode::Axis(0)));
        // around, back to auto
        for _ in 0..3 {
            cycle(&mut all, &mut doc, Some(ids[0]));
        }
        assert_eq!(own(&doc, 0).color, Some(ColorMode::Auto));
        // a file still loading has no modes: C on it does nothing
        doc.entries_mut()[0].state = State::Loading;
        cycle(&mut all, &mut doc, Some(ids[0]));
        assert_eq!(own(&doc, 0).color, Some(ColorMode::Auto));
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

    // a file whose auto is the height ramp: C stops on auto, and on Z,
    // whose scale is another look
    #[test]
    fn c_always_comes_back_to_auto() {
        let z = Caps {
            auto: ColorMode::Height,
            ..tinted(&[])
        };
        let presses = modes(&z).len();
        let ((mut doc, ids), mut all) = (shown(vec![z]), Display::default());
        let seen: Vec<ColorMode> = iter::repeat_with(|| {
            cycle(&mut all, &mut doc, None);
            all.color.clone()
        })
        .take(presses)
        .collect();
        assert!(
            seen.contains(&ColorMode::Auto) && seen.contains(&ColorMode::Axis(2)),
            "all files: {seen:?}"
        );
        let seen: Vec<ColorMode> = iter::repeat_with(|| {
            cycle(&mut all, &mut doc, Some(ids[0]));
            own(&doc, 0).color.clone().unwrap()
        })
        .take(presses)
        .collect();
        assert!(
            seen.contains(&ColorMode::Auto) && seen.contains(&ColorMode::Axis(2)),
            "one file: {seen:?}"
        );
    }

    #[test]
    fn flip_on_the_target_from_what_it_shows() {
        let (mut all, mut own) = (true, None);
        flip(&mut all, Some(&mut own));
        assert_eq!((all, own), (true, Some(false)));
        // all files: the override stays
        flip(&mut all, None);
        flip(&mut all, None);
        flip(&mut all, None);
        assert_eq!((all, own), (false, Some(false)));
        flip(&mut all, Some(&mut own));
        assert_eq!(own, Some(true));
    }

    // each key's switch, on the file under the mouse or on all files
    #[test]
    fn each_switch_flips_its_own_setting() {
        let ((mut doc, ids), mut all) = (shown(vec![tinted(&[])]), Display::default());
        let start = (all.wire, all.flat, all.cull, all.normals);
        flip_switch(&mut all, &mut doc, Switch::Wire, None);
        flip_switch(&mut all, &mut doc, Switch::Flat, None);
        flip_switch(&mut all, &mut doc, Switch::Cull, None);
        flip_switch(&mut all, &mut doc, Switch::Normals, None);
        assert_eq!(
            (all.wire, all.flat, all.cull, all.normals),
            (!start.0, !start.1, !start.2, !start.3)
        );
        flip_switch(&mut all, &mut doc, Switch::Cull, Some(ids[0]));
        let o = own(&doc, 0);
        assert_eq!((o.wire, o.flat, o.cull, o.normals), (None, None, Some(start.2), None));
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
        let styles = layer_styles(
            base_style(&all, 2.0),
            [(None, true, None), (Some(1), true, Some(own)), (Some(0), true, None)].into_iter(),
        );
        assert_eq!(styles.len(), 2);
        let base = styles[0].unwrap();
        assert_eq!((base.wire, base.size, base.shade), (true, 2.0 * point_size(1), Shade::Rgb));
        assert_eq!(styles[1], Some(own));
    }

    // a hidden file's layer: no style, not drawn
    #[test]
    fn a_hidden_file_is_not_drawn() {
        let (mut doc, ids) = shown(vec![tinted(&[]), tinted(&[])]);
        doc.get_mut(ids[1]).unwrap().visible = false;
        let all = Display::default();
        let per_file = file_styles(&all, doc.entries(), &LIGHT, 1.0);
        let files = doc.entries().iter().zip(per_file).map(|(f, s)| (f.layer, f.visible, s));
        let styles = layer_styles(base_style(&all, 1.0), files);
        assert_eq!(styles.len(), 2);
        assert!(styles[0].is_some(), "the visible one is drawn");
        assert_eq!(styles[1], None);
    }

    // a STEP file that failed after some solids: in the bounds, drawn in
    // the all-files style, and on for A
    #[test]
    fn failed_files_solids_stay() {
        let (mut doc, ids) = shown(vec![tinted(&[]), tinted(&[])]);
        let unit = |at: f32| AxisAlignedBoundingBox::new_with_positions(&[vec3(at, at, at), vec3(at + 1.0, at + 1.0, at + 1.0)]);
        doc.get_mut(ids[0]).unwrap().bounds = unit(0.0);
        let failed = doc.get_mut(ids[1]).unwrap();
        (failed.bounds, failed.state) = (unit(2.0), State::Failed);
        let bb = doc.bounds();
        assert_eq!((bb.min(), bb.max()), (vec3(0.0, 0.0, 0.0), vec3(3.0, 3.0, 3.0)));
        let all = Display::default();
        let per_file = file_styles(&all, doc.entries(), &LIGHT, 1.0);
        let files = doc.entries().iter().zip(per_file).map(|(f, s)| (f.layer, f.visible, s));
        assert_eq!(layer_styles(base_style(&all, 1.0), files)[1], Some(base_style(&all, 1.0)));
        // the shown file off, the failed one's solids still on: A turns
        // the rest off, which they are, so nothing flips
        doc.get_mut(ids[0]).unwrap().visible = false;
        assert_eq!(flip_all(doc.entries()), []);
    }

    // a file loading or failed with nothing in has no layer: it isn't on
    // for A, which turns the hidden ones back on
    #[test]
    fn files_without_a_layer_are_not_on() {
        let (mut doc, ids) = shown(vec![tinted(&[])]);
        doc.get_mut(ids[0]).unwrap().visible = false;
        let loading = doc.add("loading".to_owned(), "loading".to_owned());
        let failed = doc.add("failed".to_owned(), "failed".to_owned());
        doc.get_mut(failed).unwrap().state = State::Failed;
        assert!(doc.get(loading).is_some_and(|f| f.visible && f.layer.is_none()));
        assert_eq!(flip_all(doc.entries()), [ids[0]]);
        // all on: A turns the shown one off
        doc.get_mut(ids[0]).unwrap().visible = true;
        assert_eq!(flip_all(doc.entries()), [ids[0]]);
    }

    #[test]
    fn field_shade_is_the_index_in_the_file() {
        let (doc, _) = shown(vec![tinted(&["z_score", "intensity"])]);
        let all = Display {
            color: ColorMode::Field("intensity".into()),
            size_step: 1,
            ..Display::default()
        };
        let s = file_styles(&all, doc.entries(), &LIGHT, 2.0)[0].unwrap();
        assert_eq!((s.shade, s.size), (Shade::Field(1), 2.0 * point_size(1)));
    }
}

// }}}
