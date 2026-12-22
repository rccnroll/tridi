//! What a user can do in the window, one `Action` each, whether it came
//! from a key, the mouse or the frame, and the panels it opens and closes.

// ========================================== Imports ========================================== {{{

use crate::{
    Theme,
    camera::{self, View, ViewAction, ViewRequest, WindowMetrics},
    display::{
        Display,
        act::{self, DisplayAction},
        settings,
    },
    document::{self, Document, Entry, FileAction, State},
    file_id::FileId,
    pick::{self, Aim, PickAction, PickEffects, Pickable, Picks},
};

// }}}

// ========================================== Actions ========================================== {{{

/// One thing a user can do. A file's action names it by id.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Action {
    /// what the keys and the mouse do to the view
    View(ViewAction),
    /// what the keys, the wheel and the legend's rows do to how the files are drawn
    Display(DisplayAction),
    /// what the legend's rows and A do to the files
    File(FileAction),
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
    /// what the keys, the mouse and the frame do to the picks
    Pick(PickAction),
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
    /// the file whose color picker is open: the mouse goes to egui, not to the view
    pub(crate) picker: Option<FileId>,
}

/// Esc: closes the color picker if it's open (true); else it quits.
pub(crate) fn close_picker(picker: &mut Option<FileId>) -> bool {
    picker.take().is_some()
}

// }}}

// =========================================== Apply =========================================== {{{

/// What an action changes: the files, the points picked on them, the view,
/// how every file is drawn, the panels, and the theme they're drawn in.
pub(crate) struct Model {
    pub(crate) doc: Document,
    pub(crate) picks: Picks,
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

/// Does what `a` says on the document, the picks, the view and the panels;
/// what's left for the GL, the window and the OS comes back as effects.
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
        Action::Display(a) => act::act(&mut m.display, &mut m.doc, a),
        Action::File(a) => fx.lines = document::act(&mut m.doc, a),
        Action::OpenPicker(id) => m.panels.picker = Some(id),
        Action::ClosePicker => m.panels.picker = None,
        Action::PickColor(id, tint) => act::pick_tint(&mut m.doc, id, tint),
        Action::Legend => m.panels.legend = !m.panels.legend,
        Action::Help => m.panels.help = !m.panels.help,
        Action::Pick(a) => {
            let files = pickables(&m.doc, &m.display);
            let PickEffects {
                lines,
                surface_at,
                clipboard,
            } = pick::act(&mut m.picks, a, &files, &aim(&m.view));
            (fx.lines, fx.pick_at, fx.clipboard) = (lines, surface_at, clipboard);
        }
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

/// Every file as picking sees it, in legend order, drawn as `all` and its
/// own settings say. The points are lent.
pub(crate) fn pickables<'a>(doc: &'a Document, all: &Display) -> Vec<Pickable<'a>> {
    // in logical pixels, as the cursor is; the tint changes no size
    let size = |f: &Entry| {
        f.caps()
            .map_or(0.0, |c| settings(all, &f.overrides, c, [0.0; 3], doc.several()).size)
    };
    (doc.entries().iter())
        .map(|f| Pickable {
            id: f.id,
            name: &f.name,
            given: &f.given,
            in_scene: f.in_scene,
            on: f.is_on(),
            cloud: f.cloud().map(|c| (c, size(f))),
            mesh: match &f.state {
                State::Shown { caps, extent, .. } if caps.mesh => Some((extent.min(), extent.max())),
                State::Shown { .. } | State::Loading | State::Failed => None,
            },
        })
        .collect()
}

/// Where the picks are looked for and marked: the view, in its window.
pub(crate) fn aim(view: &View) -> Aim {
    let WindowMetrics { dpr, logical, .. } = view.window();
    Aim {
        mvp: view.mvp(),
        logical,
        dpr,
    }
}

/// Another theme: the files' tints follow; a color the user picked stays.
fn set_theme(m: &mut Model, theme: &'static Theme) {
    if theme.name != m.theme.name {
        debug!(theme = theme.name, "the desktop switched");
        m.theme = theme;
    }
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::{
        Framing,
        copied::{ViewSpec, view_text},
        navigate::Gesture,
        views::{Preset, view_dir},
    };
    use crate::math::{AxisAlignedBoundingBox, InnerSpace, Vec3, Viewport, vec3};
    use crate::{
        DARK, LIGHT, MESH,
        color::ColorMode,
        display::{
            STEP_MAX, point_size,
            styles::{file_styles, file_tint},
        },
        document::{Finished, Geometry, Piece},
        load::{Purpose, load},
        test_support::{cloud, own, shown, tinted, tmp},
        viewer::input::Input,
    };
    use egui::PointerButton;
    use tridi_render::Shade;

    #[test]
    fn esc_closes_the_picker_before_it_quits() {
        let mut picker = Some(FileId(1));
        assert!(close_picker(&mut picker), "the first Esc closes the picker");
        assert_eq!(picker, None);
        assert!(!close_picker(&mut picker), "the next one quits");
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
        for ((id, name), points) in ids.iter().zip(names).zip(clouds) {
            let f = doc.get_mut(*id).unwrap();
            (f.name, f.given, f.placed) = ((*name).to_owned(), (*name).to_owned(), bb);
            f.geometry = points.map(|p| Geometry::Cloud {
                cloud: cloud(p),
                normals: vec![],
            });
        }
        let mut view = View::new(Vec3::unit_z());
        view.set_window(WINDOW);
        view.scene_grew(&doc.bounds());
        let panels = Panels::default();
        (
            Model {
                doc,
                picks: Picks::default(),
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
        assert_eq!(apply(&mut m, Action::File(FileAction::Toggle(ids[1]))).lines, ["b.pcd: off"]);
        assert!(!m.doc.entries()[1].visible && m.doc.entries()[0].visible);
        assert_eq!(apply(&mut m, Action::File(FileAction::Toggle(ids[1]))).lines, ["b.pcd: on"]);
        assert!(m.doc.entries()[1].visible);
    }

    #[test]
    fn toggle_all_turns_everything_off_then_on() {
        let (mut m, ids) = model(&["a.pcd", "b.pcd"], vec![None, None]);
        m.doc.get_mut(ids[1]).unwrap().visible = false;
        assert_eq!(apply(&mut m, Action::File(FileAction::ToggleAll)).lines, ["a.pcd: off"]);
        assert_eq!(apply(&mut m, Action::File(FileAction::ToggleAll)).lines, ["a.pcd: on", "b.pcd: on"]);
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

    // a pick through the files as they are: the paths, the sizes drawn, the
    // boxes and what's on; what it leaves goes on to the frame and the OS
    #[test]
    fn a_pick_reaches_the_files_and_the_effects() {
        let at = vec3(1.0, 2.0, 3.0);
        let (mut m, ids) = model(&["a.pcd", "part.stl"], vec![Some(vec![at.into()]), None]);
        m.doc.get_mut(ids[0]).unwrap().given = "scans/a.pcd".to_owned();
        if let State::Shown { caps, extent, .. } = &mut m.doc.get_mut(ids[1]).unwrap().state {
            caps.mesh = true;
            *extent = AxisAlignedBoundingBox::new_with_positions(&[vec3(0.0, 0.0, 0.0), vec3(2.0, 4.0, 6.0)]);
        }
        let click = |px| Action::Pick(PickAction::At(px));
        // 8 px off: past the pick radius, but on the point drawn that big
        let off = click((408.0, 300.0));
        assert_eq!(apply(&mut m, off).pick_at, Some((816.0, 600.0)));
        m.display.size_step = STEP_MAX;
        assert!(point_size(STEP_MAX) > 16.0);
        assert_eq!(apply(&mut m, off).lines, ["picked #0 1 2 3 scans/a.pcd"]);
        let surface = Action::Pick(PickAction::Surface(at));
        assert_eq!(apply(&mut m, surface).lines, ["picked #- 1 2 3 part.stl"]);
        let text = "picked #0 1 2 3 scans/a.pcd\n".to_owned();
        let copied = apply(&mut m, Action::Pick(PickAction::Copy(Some(0)))).clipboard;
        assert_eq!(copied, Some((text, "copied 1 point".to_owned())));
        // turned off or failed: neither is picked
        m.doc.get_mut(ids[0]).unwrap().visible = false;
        m.doc.get_mut(ids[1]).unwrap().state = State::Failed;
        assert_eq!(apply(&mut m, off).lines, Vec::<String>::new());
        assert_eq!(apply(&mut m, surface).lines, Vec::<String>::new());
        // nothing in the scene yet: not even a surface is looked for
        for id in ids {
            m.doc.get_mut(id).unwrap().in_scene = false;
        }
        assert_eq!(apply(&mut m, off), Effects::default());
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
        use Preset::{Front, Iso, Right, Top};
        const F: Framing = Framing::Preset(Front);
        const M: Framing = Framing::Moved;
        const O: Framing = Framing::OrbitPoint;
        let wheel = Input::default().wheel(24.0, 24.0, &Panels::default()).unwrap();
        let spec = ViewSpec {
            eye: vec3(9.0, 8.0, 7.0),
            target: vec3(1.0, 1.0, 1.0),
            up: Vec3::unit_z(),
            fov: 30.0,
            ortho: false,
        };
        let view = Action::View;
        let framed = |p| [Framing::Preset(p); 3];
        // the state left from F, M and O and whether the camera changed,
        // with nothing in the scene, then with a file in
        let cases = [
            (drag(PointerButton::Primary, false), ([F, M, O], false), ([M, M, O], true)),
            (drag(PointerButton::Primary, true), ([F, M, M], false), ([M, M, M], true)),
            (drag(PointerButton::Secondary, false), ([F, M, M], false), ([M, M, M], true)),
            (drag(PointerButton::Middle, false), ([F, M, M], false), ([M, M, M], true)),
            (wheel, ([F, M, O], false), ([M, M, O], true)),
            (view(ViewAction::Orbit { dx: 1.0, dy: 0.0 }), ([M, M, O], true), ([M, M, O], true)),
            (view(ViewAction::Pan { dx: 1.0, dy: 0.0 }), ([M, M, M], true), ([M, M, M], true)),
            (
                view(ViewAction::OrbitAround(Some(vec3(0.5, 0.0, 0.0)))),
                ([O, O, O], true),
                ([O, O, O], true),
            ),
            (view(ViewAction::OrbitAround(None)), (framed(Iso), false), (framed(Iso), true)),
            (view(ViewAction::SetCamera(spec)), ([F, M, O], false), ([M, M, M], true)),
            (view(ViewAction::Reset), (framed(Iso), false), (framed(Iso), true)),
            (view(ViewAction::SetView(Right)), (framed(Right), false), (framed(Right), true)),
            (view(ViewAction::SetView(Top)), (framed(Top), false), (framed(Top), true)),
            (view(ViewAction::SetView(Iso)), (framed(Iso), false), (framed(Iso), true)),
            (view(ViewAction::Ortho), ([F, M, O], true), ([F, M, O], true)),
            (view(ViewAction::Fov(1)), ([F, M, O], true), ([F, M, O], true)),
            (view(ViewAction::OrbitAt((3.0, 4.0))), ([F, M, O], false), ([F, M, O], false)),
            (view(ViewAction::CopyView), ([F, M, O], false), ([F, M, O], false)),
            (view(ViewAction::Paste), ([F, M, O], false), ([F, M, O], false)),
            (view(ViewAction::Axes), ([F, M, O], false), ([F, M, O], false)),
            (view(ViewAction::Grid), ([F, M, O], false), ([F, M, O], false)),
        ];
        let starts = [
            None,
            Some(Action::View(ViewAction::Orbit { dx: 1.0, dy: 1.0 })),
            Some(Action::View(ViewAction::OrbitAround(Some(vec3(1.0, 1.0, 1.0))))),
        ];
        let seen = |m: &Model| m.view.mvp();
        for (a, empty, full) in cases {
            for (in_scene, (left, changed)) in [(false, empty), (true, full)] {
                for (start, want) in starts.into_iter().zip(left) {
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
                    assert_eq!(m.view.framing(), want, "{what}");
                    let after = seen(&m);
                    assert_eq!(after != before, changed, "{what}: the camera");
                    // a file read later: a framed view shows it all, any other stays
                    let grown = AxisAlignedBoundingBox::new_with_positions(&[vec3(0.0, 0.0, 0.0), vec3(20.0, 4.0, 6.0)]);
                    m.view.scene_grew(&grown);
                    if let Framing::Preset(p) = want {
                        assert_eq!(m.view.cam().target(), vec3(10.0, 2.0, 3.0), "{what}: a file later");
                        let (to_eye, _) = view_dir(p, m.view.up());
                        let off = (m.view.cam().view_direction() + to_eye).magnitude();
                        assert!(off < 1e-5, "{what}: a file later, seen from {p:?}, {off} off");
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

    // a hidden file still counts in the bounds: R and the views frame as
    // with it shown
    #[test]
    fn hidden_files_still_frame() {
        let mut doc = Document::new();
        let ids = [0.0_f32, 2.0].map(|at| {
            let id = doc.add(format!("{at}"), format!("{at}"));
            let corners = [vec3(at, at, at), vec3(at + 1.0, at + 1.0, at + 1.0)];
            doc.get_mut(id).unwrap().placed = AxisAlignedBoundingBox::new_with_positions(&corners);
            id
        });
        let framed = |doc: &Document| {
            let mut v = View::new(Vec3::unit_z());
            v.set_window(WindowMetrics {
                viewport: Viewport::new_at_origo(800, 600),
                dpr: 1.0,
                logical: (800.0, 600.0),
            });
            v.scene_grew(&doc.bounds());
            (v.cam().position(), v.cam().target(), v.cam().z_near(), v.cam().z_far())
        };
        let shown = framed(&doc);
        doc.get_mut(ids[1]).unwrap().visible = false;
        let bb = doc.bounds();
        assert_eq!((bb.min(), bb.max()), (vec3(0.0, 0.0, 0.0), vec3(3.0, 3.0, 3.0)));
        assert_eq!(framed(&doc), shown);
    }

    // a file's own settings stay through what changes its state under them: a
    // STEP file's next solid, and the desktop's theme, which a file without
    // any follows, in the scene and on stdout
    #[test]
    fn overrides_survive_a_later_piece_and_a_theme_switch() {
        let piece = |name: &str, text: &str| {
            let mut pieces = vec![];
            load(&tmp(name, text.as_bytes()), MESH, Purpose::View, &|| false, &mut |item| {
                pieces.push(Piece::read(item));
            })
            .unwrap();
            pieces.pop().unwrap()
        };
        let solid = || piece("solid.off", "OFF\n3 1 0\n0 0 0\n1 0 0\n0 1 0\n3 0 1 2\n");
        let (mut m, _) = model(&["x"], vec![None]);
        m.doc = Document::new();
        let [part, scan] = ["part.step", "scan.xyz"].map(|n| m.doc.add(n.to_owned(), n.to_owned()));
        m.doc.piece(part, solid());
        m.doc.piece(scan, piece("scan.xyz", "0 0 0\n1 2 3\n"));
        let tint = |m: &Model, i: usize| file_tint(&m.doc.entries()[i], m.theme).unwrap();
        assert_eq!((tint(&m, 0), tint(&m, 1)), (LIGHT.tint(0), LIGHT.tint(1)));

        apply(&mut m, Action::Display(DisplayAction::Resize { target: Some(part), by: 2 }));
        apply(&mut m, Action::Display(DisplayAction::Cycle(Some(part))));
        assert_eq!(own(&m.doc, 0).color, Some(ColorMode::Tint), "RGB, its auto, is passed by");
        let picked = [0.1, 0.2, 0.3];
        apply(&mut m, Action::PickColor(part, picked));
        m.doc.piece(part, solid());
        apply(&mut m, Action::SetTheme(&DARK));

        let o = own(&m.doc, 0);
        assert_eq!((o.size_offset, &o.color, o.tint), (Some(2), &Some(ColorMode::Tint), Some(picked)));
        assert_eq!((tint(&m, 0), tint(&m, 1)), (picked, DARK.tint(1)));
        let styles = file_styles(&m.display, &m.doc, m.theme, 1.0);
        let drawn: Vec<_> = styles.iter().map(|s| s.map(|s| (s.size, s.shade, s.tint)).unwrap()).collect();
        assert_eq!(
            drawn,
            [(point_size(2), Shade::Tint, picked), (point_size(0), Shade::Tint, DARK.tint(1))]
        );
        let [red, green, blue] = DARK.tint(1);
        let line = format!("scan.xyz: 2 points, extent [1.000, 2.000, 3.000]  color [{red:.2}, {green:.2}, {blue:.2}]");
        assert!(matches!(m.doc.finish(scan, Ok(0), m.theme), Some(Finished::Shown(l)) if l == line));
    }
}

// }}}
