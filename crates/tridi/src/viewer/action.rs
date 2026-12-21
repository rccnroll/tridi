//! What a user can do in the window, one `Action` each, whether it came
//! from a key, the mouse or the frame; the panels it opens and closes, and
//! the rules for how each file is drawn.

// ========================================== Imports ========================================== {{{

use super::{
    document::{Document, Entry},
    load::State,
};
use crate::{
    Theme,
    camera::{self, View, ViewAction, ViewRequest},
    count,
    display::{Caps, ColorMode, Display, Overrides, STEP_MAX, STEP_MIN, Settings, modes, next, point_size, settings, shade, union_modes},
    file_id::FileId,
    math::Vec3,
    pick::{self, Pick},
    render::Style,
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

/// One thing a user can do. A file's action names it by id; None is all files.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Action {
    /// what the keys and the mouse do to the view
    View(ViewAction),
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

// =========================================== Apply =========================================== {{{

/// The picks panel's rows at most: the wheel scrolls the rest.
pub(crate) const PANEL_ROWS: usize = 8;

/// What an action changes: the files, the view, how every file is drawn,
/// the panels, and the theme they're drawn in.
pub(crate) struct Model {
    pub(crate) doc: Document,
    pub(crate) view: View,
    /// how every file is drawn, unless its own overrides say otherwise
    pub(crate) display: Display,
    pub(crate) panels: Panels,
    pub(crate) theme: &'static Theme,
}

/// What an action leaves to the frame and the event loop, which own the
/// GL, the window and the OS.
#[derive(Debug, Default, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent requests to the event loop, any of them at once"
)]
pub(crate) struct Effects {
    /// stdout, in order
    pub(crate) lines: Vec<String>,
    /// read the depth there after the next frame, physical px from the top left
    pub(crate) orbit_at: Option<(f32, f32)>,
    /// a Shift click on no cloud point: the next frame reads the depth
    /// there for a mesh's surface, physical px from the top left
    pub(crate) pick_at: Option<(f32, f32)>,
    /// F12: the next frame saves the scene to a PNG
    pub(crate) screenshot: bool,
    /// the text, the note once it's copied
    pub(crate) clipboard: Option<(String, String)>,
    /// read the clipboard, then `SetCamera` or the note "not a view"
    pub(crate) paste: bool,
    pub(crate) fullscreen: bool,
    pub(crate) quit: bool,
}

/// Does what `a` says on the document, the view and the panels; what's
/// left for the GL, the window and the OS comes back as effects.
pub(crate) fn apply(m: &mut Model, a: Action) -> Effects {
    let mut fx = Effects::default();
    match a {
        Action::View(a) => {
            let scene = in_scene(&m.doc).then(|| m.doc.bounds());
            match camera::act(&mut m.view, scene.as_ref(), a) {
                Some(ViewRequest::ReadDepth(px)) => fx.orbit_at = Some(px),
                Some(ViewRequest::Copy { text, note }) => fx.clipboard = Some((text, note)),
                Some(ViewRequest::Paste) => fx.paste = true,
                None => {}
            }
        }
        Action::Resize { target, by } => resize(&mut m.display, &mut m.doc, target, by),
        Action::Cycle(target) => cycle(&mut m.display, &mut m.doc, target),
        Action::Flip { switch, target } => flip_switch(&mut m.display, &mut m.doc, switch, target),
        Action::Toggle(id) => toggle(&mut m.doc, id, &mut fx.lines),
        Action::ToggleAll => {
            for id in flip_all(m.doc.entries()) {
                toggle(&mut m.doc, id, &mut fx.lines);
            }
        }
        Action::ResetFile(id) => reset(&mut m.doc, id),
        Action::OpenPicker(id) => m.panels.picker = Some(id),
        Action::ClosePicker => m.panels.picker = None,
        Action::PickColor(id, tint) => picked(&mut m.doc, id, tint),
        Action::Legend => m.panels.legend = !m.panels.legend,
        Action::Help => m.panels.help = !m.panels.help,
        Action::Pick(at) => pick_at(m, at, &mut fx),
        Action::PickSurface(at) => pick_surface(m, at, &mut fx.lines),
        Action::Unpick(n) => unpick(&mut m.doc, n, &mut fx.lines),
        Action::ClearPicks => {
            while !m.doc.picks.is_empty() {
                unpick(&mut m.doc, None, &mut fx.lines);
            }
        }
        Action::CopyPicks(n) => fx.clipboard = copy_picks(&m.doc, n),
        Action::ScrollPicks { up } => {
            m.panels.top = pick::scroll(m.doc.picks.len(), m.panels.top, PANEL_ROWS, up);
        }
        Action::PicksPanel => m.panels.picks = !m.panels.picks,
        Action::SetTheme(theme) => set_theme(m, theme),
        Action::Screenshot => fx.screenshot = true,
        Action::Fullscreen => fx.fullscreen = true,
        Action::Escape if close_picker(&mut m.panels.picker) => {}
        Action::Escape | Action::Quit => fx.quit = true,
    }
    fx
}

/// Whether the scene has anything in: the window opens with the first
/// piece, so before it there's nothing to frame, move or pick.
fn in_scene(doc: &Document) -> bool {
    doc.entries().iter().any(|f| f.in_scene)
}

/// Turns the file `id` off or on, if it's shown; `lines` says so.
fn toggle(doc: &mut Document, id: FileId, lines: &mut Vec<String>) {
    if let Some(f) = doc.get_mut(id)
        && matches!(f.state, State::Shown { .. })
    {
        f.visible = !f.visible;
        lines.push(format!("{}: {}", f.name, if f.visible { "on" } else { "off" }));
    }
}

/// Shift + click at `at` (logical pixels): the point of a shown cloud
/// under it, kept and told on stdout; none there, the next frame looks
/// for a shown mesh's surface.
fn pick_at(m: &mut Model, at: (f32, f32), fx: &mut Effects) {
    if !in_scene(&m.doc) {
        return;
    }
    let window = m.view.window();
    // sizes in logical pixels, as the cursor is
    let styles = file_styles(&m.display, m.doc.entries(), m.theme, 1.0);
    let clouds = m.doc.entries().iter().zip(&styles).filter_map(|(f, style)| {
        let c = f.cloud.as_ref().filter(|_| on(f))?;
        // a big point is picked anywhere it's drawn
        let size = style.map_or(0.0, |s| s.size);
        let radius = pick::PICK_RADIUS.max(size / 2.0);
        Some((f.id, c.points.as_slice(), radius))
    });
    let Some((file, i)) = pick::under(clouds, m.view.mvp(), window.logical, at) else {
        fx.pick_at = Some((at.0 * window.dpr, at.1 * window.dpr));
        return;
    };
    let Some(c) = m.doc.get(file).and_then(|f| f.cloud.as_ref()) else {
        return;
    };
    let Some(&at) = c.points.get(i) else { return };
    let p = Pick {
        file: Some(file),
        index: c.file_index(i),
        at: at.into(),
    };
    keep(m, p, &mut fx.lines);
}

/// The surface point a Shift click found at `at`: a pick if it's on a
/// shown mesh, its file the one whose box holds it, if only one does.
fn pick_surface(m: &mut Model, at: Vec3, lines: &mut Vec<String>) {
    if !in_scene(&m.doc) {
        return;
    }
    let meshes = m.doc.entries().iter().filter_map(|f| match &f.state {
        State::Shown { caps, bb, .. } if caps.mesh && f.visible => Some((f.id, bb.min(), bb.max())),
        State::Shown { .. } | State::Loading | State::Failed => None,
    });
    if let Some(p) = pick::surface(at, meshes) {
        keep(m, p, lines);
    }
}

/// A pick kept, told on stdout.
fn keep(m: &mut Model, p: Pick, lines: &mut Vec<String>) {
    lines.push(pick::line("picked", &p, pick::path_of(&p, |id| given(&m.doc, id))));
    // the panel shows up with the first pick: no terminal, no stdout
    m.panels.picks |= m.doc.picks.is_empty();
    m.panels.top = None;
    m.doc.picks.push(p);
}

/// Pick `n` (0-based) taken off, or the last one, told on stdout.
fn unpick(doc: &mut Document, n: Option<usize>, lines: &mut Vec<String>) {
    let n = n.unwrap_or(doc.picks.len().saturating_sub(1));
    if n < doc.picks.len() {
        let p = doc.picks.remove(n);
        lines.push(pick::line("removed", &p, pick::path_of(&p, |id| given(doc, id))));
    }
}

/// Pick `n` (0-based), or all of them, as their stdout lines, and the note
/// once they're copied; None without any.
fn copy_picks(doc: &Document, n: Option<usize>) -> Option<(String, String)> {
    let picks = match n {
        Some(n) => doc.picks.get(n..=n).unwrap_or_default(),
        None => &doc.picks,
    };
    if picks.is_empty() {
        return None;
    }
    let text = pick::copy(picks, |id| given(doc, id));
    let what = if picks.len() == 1 {
        "1 point".to_owned()
    } else {
        format!("{} points", count::short(picks.len()))
    };
    Some((text, format!("copied {what}")))
}

/// A color picked for the file `id`: its tint, and its points (or mesh) in tint mode.
fn picked(doc: &mut Document, id: FileId, tint: [f32; 3]) {
    if let Some(f) = doc.get_mut(id) {
        f.overrides.tint = Some(tint);
        f.overrides.color = Some(ColorMode::Tint);
    }
}

/// Another theme: the files' tints follow; a color the user picked stays.
fn set_theme(m: &mut Model, theme: &'static Theme) {
    if theme.name != m.theme.name {
        debug!(theme = theme.name, "the desktop switched");
        m.theme = theme;
        retint(m.doc.entries_mut(), theme);
    }
}

/// What a pick's line names of the file `id`: its path as given.
fn given(doc: &Document, id: FileId) -> Option<&str> {
    doc.get(id).map(|f| f.given.as_str())
}

/// Whether a file is shown and turned on: what picks and N look at.
pub(crate) fn on(f: &Entry) -> bool {
    matches!(f.state, State::Shown { .. }) && f.visible
}

// }}}

// ========================================== Display ========================================== {{{

/// Each shown file's base tint from `theme`; a color picked is an override,
/// left alone.
pub(crate) fn retint(files: &mut [Entry], theme: &Theme) {
    for f in files {
        if let State::Shown { tint, .. } = &mut f.state {
            *tint = theme.tint(f.id.tint_index());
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
/// settings over `all`, its tint `theme.tint(id.tint_index())`, sizes times `dpr`.
pub(crate) fn file_styles(all: &Display, files: &[Entry], theme: &Theme, dpr: f32) -> Vec<Option<Style>> {
    (files.iter())
        .map(|f| {
            let c = caps(f)?;
            let s = settings(all, &f.overrides, c, theme.tint(f.id.tint_index()));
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
pub(crate) fn base_style(all: &Display, dpr: f32) -> Style {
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
pub(crate) fn layer_styles<'a>(base: Style, files: impl Iterator<Item = (&'a Entry, Option<Style>)>) -> Vec<(FileId, Style)> {
    files
        .filter(|(f, _)| f.in_scene && f.visible)
        .map(|(f, own)| (f.id, own.unwrap_or(base)))
        .collect()
}

/// A: the shown files to turn off or on, in legend order: all off while
/// any file drawn is on, else all on. A file is drawn once it's in the scene,
/// so one that failed after some solids counts, and one loading or failed
/// with nothing in doesn't.
pub(crate) fn flip_all(files: &[Entry]) -> Vec<FileId> {
    let on = !files.iter().any(|f| f.in_scene && f.visible);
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
    use crate::camera::{
        Framing, WindowMetrics,
        copied::{ViewSpec, view_text},
        navigate::Gesture,
        views::Preset,
    };
    use crate::math::{AxisAlignedBoundingBox, InnerSpace, Vec3, Viewport, vec3};
    use crate::{DARK, LIGHT, display::POINT_STEP, render::Shade, test_support::cloud, viewer::input::Input};
    use egui::PointerButton;
    use std::iter;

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

    /// A document of files shown with these caps, each in the scene and
    /// with its id's tint.
    fn shown(caps: Vec<Caps>) -> (Document, Vec<FileId>) {
        let mut doc = Document::new();
        let ids = (caps.into_iter().enumerate())
            .map(|(i, caps)| {
                let id = doc.add(format!("f{i}"), format!("f{i}"));
                let e = doc.get_mut(id).unwrap();
                e.in_scene = true;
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
        let per_file = file_styles(&all, doc.entries(), &LIGHT, 1.0);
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
        doc.get_mut(ids[0]).unwrap().bounds = unit(0.0);
        let failed = doc.get_mut(ids[1]).unwrap();
        (failed.bounds, failed.state) = (unit(2.0), State::Failed);
        let bb = doc.bounds();
        assert_eq!((bb.min(), bb.max()), (vec3(0.0, 0.0, 0.0), vec3(3.0, 3.0, 3.0)));
        let all = Display::default();
        let per_file = file_styles(&all, doc.entries(), &LIGHT, 1.0);
        let files = doc.entries().iter().zip(per_file);
        assert_eq!(layer_styles(base_style(&all, 1.0), files)[1], (ids[1], base_style(&all, 1.0)));
        // the shown file off, the failed one's solids still on: A turns
        // the rest off, which they are, so nothing flips
        doc.get_mut(ids[0]).unwrap().visible = false;
        assert_eq!(flip_all(doc.entries()), []);
    }

    // a file loading or failed with nothing in isn't in the scene: it isn't on
    // for A, which turns the hidden ones back on
    #[test]
    fn files_without_a_layer_are_not_on() {
        let (mut doc, ids) = shown(vec![tinted(&[])]);
        doc.get_mut(ids[0]).unwrap().visible = false;
        let loading = doc.add("loading".to_owned(), "loading".to_owned());
        let failed = doc.add("failed".to_owned(), "failed".to_owned());
        doc.get_mut(failed).unwrap().state = State::Failed;
        assert!(doc.get(loading).is_some_and(|f| f.visible && !f.in_scene));
        assert_eq!(flip_all(doc.entries()), [ids[0]]);
        // all on: A turns the shown one off
        doc.get_mut(ids[0]).unwrap().visible = true;
        assert_eq!(flip_all(doc.entries()), [ids[0]]);
    }

    /// An 800×600 logical window at scale 2.
    const WINDOW: WindowMetrics = WindowMetrics {
        viewport: Viewport {
            x: 0,
            y: 0,
            width: 1600,
            height: 1200,
        },
        dpr: 2.0,
        logical: (800.0, 600.0),
    };

    /// A model of shown files, `clouds[i]` the i-th one's points, if it's
    /// a cloud, each on its own layer, in a box from the origin to (2, 4,
    /// 6) (its points or not); the camera framed on them in `WINDOW`.
    fn model(names: &[&str], clouds: Vec<Option<Vec<[f32; 3]>>>) -> (Model, Vec<FileId>) {
        let (mut doc, ids) = shown(names.iter().map(|_| tinted(&[])).collect());
        let bb = AxisAlignedBoundingBox::new_with_positions(&[vec3(0.0, 0.0, 0.0), vec3(2.0, 4.0, 6.0)]);
        for ((f, name), points) in doc.entries_mut().iter_mut().zip(names).zip(clouds) {
            (f.name, f.given, f.bounds) = ((*name).to_owned(), (*name).to_owned(), bb);
            f.cloud = points.map(cloud);
        }
        let mut view = View::new(Vec3::unit_z());
        view.set_window(WINDOW);
        view.scene_grew(&doc.bounds());
        let panels = Panels::default();
        (
            Model {
                doc,
                view,
                display: Display::default(),
                panels,
                theme: &LIGHT,
            },
            ids,
        )
    }

    #[test]
    fn toggle_says_off_then_on() {
        let (mut m, ids) = model(&["a.pcd", "b.pcd"], vec![None, None]);
        assert_eq!(apply(&mut m, Action::Toggle(ids[1])).lines, ["b.pcd: off"]);
        assert!(!m.doc.entries()[1].visible && m.doc.entries()[0].visible);
        assert_eq!(apply(&mut m, Action::Toggle(ids[1])).lines, ["b.pcd: on"]);
        assert!(m.doc.entries()[1].visible);
    }

    #[test]
    fn toggle_all_turns_everything_off_then_on() {
        let (mut m, ids) = model(&["a.pcd", "b.pcd"], vec![None, None]);
        m.doc.get_mut(ids[1]).unwrap().visible = false;
        assert_eq!(apply(&mut m, Action::ToggleAll).lines, ["a.pcd: off"]);
        assert_eq!(apply(&mut m, Action::ToggleAll).lines, ["a.pcd: on", "b.pcd: on"]);
        assert!(m.doc.entries().iter().all(|f| f.visible));
    }

    #[test]
    fn escape_closes_the_picker_then_quits() {
        let (mut m, ids) = model(&["a.pcd"], vec![None]);
        m.panels.picker = Some(ids[0]);
        let fx = apply(&mut m, Action::Escape);
        assert!(!fx.quit);
        assert_eq!(m.panels.picker, None);
        assert!(apply(&mut m, Action::Escape).quit);
    }

    // the window's center is the camera's target, where the one point is
    #[test]
    fn pick_on_a_cloud_prints_its_line() {
        let (mut m, _) = model(&["a.pcd"], vec![Some(vec![[1.0, 2.0, 3.0]])]);
        assert_eq!(m.view.cam().target(), vec3(1.0, 2.0, 3.0));
        let fx = apply(&mut m, Action::Pick((400.0, 300.0)));
        assert_eq!(fx.lines, [pick::line("picked", &m.doc.picks[0], "a.pcd")]);
        assert_eq!(fx.lines, ["picked #0 1 2 3 a.pcd"]);
        assert_eq!(fx.pick_at, None);
        assert!(m.panels.picks, "the first pick opens the panel");
        // a miss: the next frame looks for a surface, at the physical pixel
        let fx = apply(&mut m, Action::Pick((10.0, 20.0)));
        assert_eq!(fx.lines, Vec::<String>::new());
        assert_eq!(fx.pick_at, Some((20.0, 40.0)));
        assert_eq!(m.doc.picks.len(), 1);
    }

    // a point of a sample has no record number in the file: `#-`, as a
    // mesh's surface
    #[test]
    fn pick_on_a_sample_has_no_index() {
        let (mut m, ids) = model(&["big.pcd"], vec![Some(vec![[1.0, 2.0, 3.0]])]);
        if let Some(c) = m.doc.get_mut(ids[0]).unwrap().cloud.as_mut() {
            c.sampled_from = Some(120_000_000);
        }
        let fx = apply(&mut m, Action::Pick((400.0, 300.0)));
        assert_eq!(fx.lines, ["picked #- 1 2 3 big.pcd"]);
    }

    #[test]
    fn clear_picks_says_each_removed_last_first() {
        let (mut m, ids) = model(&["a.pcd"], vec![None]);
        let at = |i: usize, x: f32| Pick {
            file: Some(ids[0]),
            index: Some(i),
            at: vec3(x, 0.0, 0.0),
        };
        m.doc.picks = vec![at(4, 1.0), at(7, 2.0)];
        assert_eq!(
            apply(&mut m, Action::ClearPicks).lines,
            ["removed #7 2 0 0 a.pcd", "removed #4 1 0 0 a.pcd"]
        );
        assert_eq!(m.doc.picks, []);
    }

    #[test]
    fn copy_view_puts_the_view_text_on_the_clipboard() {
        let (mut m, _) = model(&["a.pcd"], vec![None]);
        let text = view_text(m.view.cam(), m.view.fov(), m.view.ortho());
        assert_eq!(
            apply(&mut m, Action::View(ViewAction::CopyView)),
            Effects {
                clipboard: Some((text, "copied the view".to_owned())),
                ..Effects::default()
            }
        );
    }

    #[test]
    fn set_view_frames_the_document() {
        let (mut m, _) = model(&["a.pcd"], vec![None]);
        apply(&mut m, Action::View(ViewAction::OrbitAround(Some(vec3(1.0, 1.0, 1.0)))));
        apply(&mut m, Action::View(ViewAction::Orbit { dx: 30.0, dy: 10.0 }));
        apply(&mut m, Action::View(ViewAction::Pan { dx: 1.0, dy: 1.0 }));
        assert_eq!(apply(&mut m, Action::View(ViewAction::SetView(Preset::Top))), Effects::default());
        assert!(
            (m.view.cam().target() - vec3(1.0, 2.0, 3.0)).magnitude() < 1e-5,
            "{:?}",
            m.view.cam().target()
        );
        assert_eq!(m.view.framing(), Framing::Preset(Preset::Top));
    }

    #[test]
    fn a_pan_drag_leaves_the_double_clicked_point() {
        let (mut m, _) = model(&["a.pcd"], vec![None]);
        apply(&mut m, Action::View(ViewAction::OrbitAround(Some(vec3(1.0, 1.0, 1.0)))));
        assert_eq!(m.view.framing(), Framing::OrbitPoint);
        let drag = Action::View(ViewAction::Navigate(Gesture::Pan { dx: 5.0, dy: 0.0 }));
        assert_eq!(apply(&mut m, drag), Effects::default());
        assert_eq!(m.view.framing(), Framing::Moved);
    }

    /// The view's state in one letter: framed, moved, or orbiting a point.
    fn state(v: &View) -> char {
        match v.framing() {
            Framing::Preset(_) => 'F',
            Framing::Moved => 'M',
            Framing::OrbitPoint => 'O',
        }
    }

    /// The action of a drag on the view with `button` down.
    fn drag(button: PointerButton, shift: bool) -> Action {
        let mut i = Input::default();
        i.mods.shift = shift;
        i.cursor = Some((300.0, 300.0));
        assert_eq!(i.button(Some(button), true, 2.0), None);
        i.cursor((340.0, 320.0)).unwrap()
    }

    // what every action on the view leaves, before the first piece is in the
    // scene and after, and what a file read later does to it
    #[test]
    fn view_actions_leave_it_framed_moved_or_on_a_point() {
        let wheel = Input::default().wheel(24.0, 24.0, &Panels::default()).unwrap();
        let spec = ViewSpec {
            eye: vec3(9.0, 8.0, 7.0),
            target: vec3(1.0, 1.0, 1.0),
            up: Vec3::unit_z(),
            fov: 30.0,
            ortho: false,
        };
        // the state left from F, M and O and whether the camera changed,
        // with nothing in the scene, then with a file in
        let cases = [
            (drag(PointerButton::Primary, false), ("FMO", false), ("MMO", true)),
            (drag(PointerButton::Primary, true), ("FMM", false), ("MMM", true)),
            (drag(PointerButton::Secondary, false), ("FMM", false), ("MMM", true)),
            (drag(PointerButton::Middle, false), ("FMM", false), ("MMM", true)),
            (wheel, ("FMO", false), ("MMO", true)),
            (Action::View(ViewAction::Orbit { dx: 1.0, dy: 0.0 }), ("MMO", true), ("MMO", true)),
            (Action::View(ViewAction::Pan { dx: 1.0, dy: 0.0 }), ("MMM", true), ("MMM", true)),
            (
                Action::View(ViewAction::OrbitAround(Some(vec3(0.5, 0.0, 0.0)))),
                ("OOO", true),
                ("OOO", true),
            ),
            (Action::View(ViewAction::OrbitAround(None)), ("FFF", false), ("FFF", true)),
            (Action::View(ViewAction::SetCamera(spec)), ("FMO", false), ("MMM", true)),
            (Action::View(ViewAction::Reset), ("FFF", false), ("FFF", true)),
            (Action::View(ViewAction::SetView(Preset::Right)), ("FFF", false), ("FFF", true)),
            (Action::View(ViewAction::SetView(Preset::Top)), ("FFF", false), ("FFF", true)),
            (Action::View(ViewAction::SetView(Preset::Iso)), ("FFF", false), ("FFF", true)),
            (Action::View(ViewAction::Ortho), ("FMO", true), ("FMO", true)),
            (Action::View(ViewAction::Fov(1)), ("FMO", true), ("FMO", true)),
            (Action::View(ViewAction::OrbitAt((3.0, 4.0))), ("FMO", false), ("FMO", false)),
            (Action::View(ViewAction::CopyView), ("FMO", false), ("FMO", false)),
            (Action::View(ViewAction::Paste), ("FMO", false), ("FMO", false)),
            (Action::View(ViewAction::Axes), ("FMO", false), ("FMO", false)),
            (Action::View(ViewAction::Grid), ("FMO", false), ("FMO", false)),
        ];
        let starts = [
            None,
            Some(Action::View(ViewAction::Orbit { dx: 1.0, dy: 1.0 })),
            Some(Action::View(ViewAction::OrbitAround(Some(vec3(1.0, 1.0, 1.0))))),
        ];
        let seen = |m: &Model| m.view.mvp();
        for (a, empty, full) in cases {
            for (in_scene, (left, changed)) in [(false, empty), (true, full)] {
                for (start, want) in starts.into_iter().zip(left.chars()) {
                    let what = format!("{a:?} after {start:?}, a file in the scene: {in_scene}");
                    let (mut m, ids) = model(&["a.pcd"], vec![None]);
                    if !in_scene {
                        m.doc.get_mut(ids[0]).unwrap().in_scene = false;
                        m.view = View::new(Vec3::unit_z());
                        m.view.set_window(WINDOW);
                    }
                    apply(&mut m, Action::View(ViewAction::SetView(Preset::Front)));
                    if let Some(s) = start {
                        apply(&mut m, s);
                    }
                    let before = seen(&m);
                    apply(&mut m, a);
                    assert_eq!(state(&m.view), want, "{what}");
                    let after = seen(&m);
                    assert_eq!(after != before, changed, "{what}: the camera");
                    // a file read later: a framed view shows it all, any other stays
                    let grown = AxisAlignedBoundingBox::new_with_positions(&[vec3(0.0, 0.0, 0.0), vec3(20.0, 4.0, 6.0)]);
                    m.view.scene_grew(&grown);
                    if want == 'F' {
                        assert_eq!(m.view.cam().target(), vec3(10.0, 2.0, 3.0), "{what}: a file later");
                    } else {
                        assert_eq!(seen(&m), after, "{what}: a file later");
                    }
                }
            }
        }
    }

    #[test]
    fn screenshot_fullscreen_paste_are_effects() {
        let (mut m, _) = model(&["a.pcd"], vec![None]);
        assert_eq!(
            apply(&mut m, Action::Screenshot),
            Effects {
                screenshot: true,
                ..Effects::default()
            }
        );
        assert_eq!(
            apply(&mut m, Action::Fullscreen),
            Effects {
                fullscreen: true,
                ..Effects::default()
            }
        );
        assert_eq!(
            apply(&mut m, Action::View(ViewAction::Paste)),
            Effects {
                paste: true,
                ..Effects::default()
            }
        );
        assert_eq!(
            apply(&mut m, Action::View(ViewAction::OrbitAt((3.0, 4.0)))),
            Effects {
                orbit_at: Some((3.0, 4.0)),
                ..Effects::default()
            }
        );
        assert!(apply(&mut m, Action::Quit).quit);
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
