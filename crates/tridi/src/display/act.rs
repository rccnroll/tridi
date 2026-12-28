//! What a user can do to how the files are drawn, all of them or one alone.

// ========================================== Imports ========================================== {{{

use crate::{
    color::{ColorMode, next},
    display::{Display, STEP_MAX, STEP_MIN, modes, settings, union_modes},
    document::{Caps, Document, Entry, Overrides},
    file_id::FileId,
};

// }}}

// ========================================== Actions ========================================== {{{

/// A mesh setting W, S, B and N flip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Switch {
    Wire,
    /// S: each mesh in the other of its two shadings, flat or smooth
    Shading,
    Cull,
    Normals,
}

impl Switch {
    /// In the order the window names them, their keys'.
    pub(crate) const ALL: [Self; 4] = [Self::Wire, Self::Shading, Self::Cull, Self::Normals];

    /// Whether it changes how a file with these caps is drawn.
    fn applies(self, c: &Caps) -> bool {
        match self {
            Self::Wire | Self::Shading | Self::Cull => c.mesh,
            Self::Normals => c.mesh || c.normals,
        }
    }

    /// All files' value, and the one file's if it has its own.
    fn values(self, all: &Display, own: &Overrides) -> (bool, Option<bool>) {
        match self {
            Self::Wire => (all.wire, own.wire),
            Self::Shading => (all.other_shading, own.other_shading),
            Self::Cull => (all.cull, own.cull),
            Self::Normals => (all.normals, own.normals),
        }
    }

    /// Whether it's on for all files and changes at least one of them.
    pub(crate) fn is_on(self, all: &Display, doc: &Document) -> bool {
        self.values(all, &Overrides::default()).0 && doc.entries().iter().filter_map(Entry::caps).any(|c| self.applies(c))
    }

    /// A file's own value, when it isn't all files' and it changes the file.
    pub(crate) fn differs(self, all: &Display, own: &Overrides, c: &Caps) -> Option<bool> {
        let (all, own) = self.values(all, own);
        own.filter(|&v| v != all && self.applies(c))
    }
}

/// One thing a user can do to how the files are drawn. A file's action
/// names it by id; None is all files.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum DisplayAction {
    /// + -, Alt + wheel, the wheel on a legend row: the point size `by` steps bigger
    Resize { target: Option<FileId>, by: i32 },
    /// C: the next color mode
    Cycle(Option<FileId>),
    /// W S B N
    Flip { switch: Switch, target: Option<FileId> },
    /// a right click on a legend row: that file back to the all-files settings
    Reset(FileId),
}

// }}}

// ============================================ Act ============================================ {{{

/// Does what `a` says on `all`, how every file is drawn, or on a file's own settings.
pub(crate) fn act(all: &mut Display, doc: &mut Document, a: DisplayAction) {
    match a {
        DisplayAction::Resize { target, by } => resize(all, doc, target, by),
        DisplayAction::Cycle(target) => cycle(all, doc, target),
        DisplayAction::Flip { switch, target } => flip_switch(all, doc, switch, target),
        DisplayAction::Reset(id) => reset(doc, id),
    }
}

/// A color picked for the file `id`: its tint, and its points (or mesh) in tint mode.
pub(crate) fn pick_tint(doc: &mut Document, id: FileId, tint: [f32; 3]) {
    if let Some(f) = doc.get_mut(id) {
        f.overrides.tint = Some(tint);
        f.overrides.color = Some(ColorMode::Tint);
    }
}

/// W, S, B, N: the `switch` flipped on the `target` file, else on all files.
fn flip_switch(all: &mut Display, doc: &mut Document, switch: Switch, target: Option<FileId>) {
    let own = target.and_then(|id| doc.get_mut(id)).map(|e| &mut e.overrides);
    let (all, own) = match switch {
        Switch::Wire => (&mut all.wire, own.map(|o| &mut o.wire)),
        Switch::Shading => (&mut all.other_shading, own.map(|o| &mut o.other_shading)),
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
fn cycle(all: &mut Display, doc: &mut Document, target: Option<FileId>) {
    // the colors every shown file gets: what a step must change
    let colors = |all: &Display, doc: &Document| -> Vec<ColorMode> {
        (doc.entries().iter())
            .filter_map(|f| Some(settings(all, &f.overrides, f.caps()?, [0.0; 3], doc.several()).color))
            .collect()
    };
    let before = colors(all, doc);
    let Some(id) = target else {
        let among = union_modes(doc.entries().iter().filter_map(Entry::caps));
        for _ in 0..among.len() {
            all.color = next(&all.color, &among);
            if all.color == ColorMode::Auto || colors(all, doc) != before {
                break;
            }
        }
        return;
    };
    let Some(f) = doc.get(id) else { return };
    let Some(c) = f.caps() else { return };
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

/// The point size `by` steps bigger (+ and -, Alt + wheel, the wheel on a
/// legend row), within `STEP_MIN..=STEP_MAX`: the `target` file's, from the
/// size it's drawn at, kept as steps from all files'; or all files', each
/// file's steps from theirs kept.
fn resize(all: &mut Display, doc: &mut Document, target: Option<FileId>, by: i32) {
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
fn reset(doc: &mut Document, id: FileId) {
    if let Some(f) = doc.get_mut(id) {
        f.overrides = Overrides::default();
    }
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        LIGHT,
        display::{
            POINT_STEP, point_size,
            styles::{file_styles, legend_size},
        },
        document::State,
        test_support::{own, shown, tinted},
    };
    use std::iter;
    use tridi_render::Shade;

    #[test]
    fn display_for_many_files() {
        let (mut doc, ids) = shown(iter::repeat_with(|| tinted(&[])).take(12).collect());
        let mut all = Display::default();
        let before = file_styles(&all, &doc, &LIGHT, 1.0);
        let tints: Vec<[f32; 3]> = before.iter().map(|s| s.unwrap().tint).collect();
        assert!(tints.iter().enumerate().all(|(i, t)| !tints[..i].contains(t)), "{tints:?}");
        assert!(before.iter().all(|s| s.unwrap().shade == Shade::Tint));
        cycle(&mut all, &mut doc, Some(ids[10]));
        let after = file_styles(&all, &doc, &LIGHT, 1.0);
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
        let clean = file_styles(&all, &doc, &LIGHT, 1.0);
        doc.get_mut(ids[0]).unwrap().overrides = Overrides {
            size_offset: Some(7),
            color: Some(ColorMode::Field("intensity".into())),
            tint: Some([0.1, 0.2, 0.3]),
            ..Overrides::default()
        };
        assert_ne!(file_styles(&all, &doc, &LIGHT, 1.0), clean);
        reset(&mut doc, ids[0]);
        assert_eq!(file_styles(&all, &doc, &LIGHT, 1.0), clean);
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
        let size = |all: &Display, doc: &Document| file_styles(all, doc, &LIGHT, 1.0)[0].unwrap().size;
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
        let said = |all: &Display, doc: &Document| legend_size(all, &settings(all, own(doc, 0), &caps, [0.0; 3], false));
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
        let ratio = |all: &Display, doc: &Document| file_styles(all, doc, &LIGHT, 1.0)[0].unwrap().size / point_size(all.size_step);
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
        let (mut doc, ids) = shown(vec![tinted(&[]), tinted(&[])]);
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
        doc.get_mut(ids[0]).unwrap().state = State::Loading;
        cycle(&mut all, &mut doc, Some(ids[0]));
        assert_eq!(own(&doc, 0).color, Some(ColorMode::Auto));
    }

    // a file whose auto is the height ramp: C stops on auto, and on Z,
    // whose scale is another look
    #[test]
    fn c_always_comes_back_to_auto() {
        let z = tinted(&[]);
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
        let start = (all.wire, all.other_shading, all.cull, all.normals);
        flip_switch(&mut all, &mut doc, Switch::Wire, None);
        flip_switch(&mut all, &mut doc, Switch::Shading, None);
        flip_switch(&mut all, &mut doc, Switch::Cull, None);
        flip_switch(&mut all, &mut doc, Switch::Normals, None);
        assert_eq!(
            (all.wire, all.other_shading, all.cull, all.normals),
            (!start.0, !start.1, !start.2, !start.3)
        );
        flip_switch(&mut all, &mut doc, Switch::Cull, Some(ids[0]));
        let o = own(&doc, 0);
        assert_eq!((o.wire, o.other_shading, o.cull, o.normals), (None, None, Some(start.2), None));
    }
}

// }}}
