//! Picking a cloud's point, or a mesh's surface, with the mouse: the picks
//! and their panel's state, and what a user can do to them. Which point is
//! under the cursor, and which mesh a surface point is on, is in `find`; the
//! lines picks print, their markers and the panel's rows are in `list`. It
//! knows the window's files only as the [`Pickable`]s it's handed.

// ======================================== Sub-modules ======================================== {{{

mod find;
pub(crate) mod list;

// }}}

// ========================================== Imports ========================================== {{{

use crate::{
    Cloud, count,
    file_id::FileId,
    math::{Mat4, Vec3},
};
use list::PANEL_ROWS;

// }}}

// ========================================= Constants ========================================= {{{

/// How far from the cursor (logical px) a point can be and still be picked;
/// [`act`] widens it to half the drawn point size.
const PICK_RADIUS: f32 = 6.0;

// }}}

// ========================================== Actions ========================================== {{{

/// One thing a user can do to the picks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum PickAction {
    /// Shift + click at this logical pixel
    At((f32, f32)),
    /// the mesh surface the frame found under a Shift click
    Surface(Vec3),
    /// pick `n` (0-based) taken off, or the last one
    Unpick(Option<usize>),
    /// Delete: every pick off
    Clear,
    /// a click on pick row `n`, or Ctrl+C on the panel (None: all)
    Copy(Option<usize>),
    /// the wheel on the picks panel
    Scroll { up: bool },
    /// P: the picks panel
    Panel,
}

/// What an action on the picks leaves to the frame and the OS.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct PickEffects {
    /// stdout, in order
    pub(crate) lines: Vec<String>,
    /// a Shift click on no cloud point: read the depth there after the next
    /// frame, physical px from the top left, then `Surface` what it finds
    pub(crate) surface_at: Option<(f32, f32)>,
    /// the text, the note once it's copied
    pub(crate) clipboard: Option<(String, String)>,
}

// }}}

// =========================================== Picks =========================================== {{{

/// A picked point: its file, its record in that file, and where it is. A
/// mesh's surface has no record, and its file is None when the meshes' boxes
/// there overlap.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pick {
    file: Option<FileId>,
    index: Option<usize>,
    at: Vec3,
}

/// The points picked, and the panel that lists them.
#[derive(Debug, Default)]
pub(crate) struct Picks {
    /// in the order picked: Shift + right click takes the last off
    list: Vec<Pick>,
    /// P: the picks panel, opened by the first pick
    panel: bool,
    /// the first pick the panel shows, scrolled with the wheel; None follows the newest
    top: Option<usize>,
}

impl Picks {
    /// A pick kept, told on stdout.
    fn keep(&mut self, p: Pick, files: &[Pickable], lines: &mut Vec<String>) {
        lines.push(list::line("picked", &p, list::path_of(&p, |id| given(files, id))));
        // the panel shows up with the first pick: no terminal, no stdout
        self.panel |= self.list.is_empty();
        self.top = None;
        self.list.push(p);
    }

    /// Pick `n` (0-based) taken off, or the last one, told on stdout.
    fn unpick(&mut self, n: Option<usize>, files: &[Pickable], lines: &mut Vec<String>) {
        let n = n.unwrap_or(self.list.len().saturating_sub(1));
        if n < self.list.len() {
            let p = self.list.remove(n);
            lines.push(list::line("removed", &p, list::path_of(&p, |id| given(files, id))));
        }
    }

    /// Pick `n` (0-based), or all of them, as their stdout lines, and the note
    /// once they're copied; None without any.
    fn copy(&self, n: Option<usize>, files: &[Pickable]) -> Option<(String, String)> {
        let picks = match n {
            Some(n) => self.list.get(n..=n).unwrap_or_default(),
            None => &self.list,
        };
        if picks.is_empty() {
            return None;
        }
        let text = list::copy(picks, |id| given(files, id));
        let what = if picks.len() == 1 {
            "1 point".to_owned()
        } else {
            format!("{} points", count::short(picks.len()))
        };
        Some((text, format!("copied {what}")))
    }
}

// }}}

// =========================================== Files =========================================== {{{

/// What picking sees of one of the window's files.
pub(crate) struct Pickable<'a> {
    pub(crate) id: FileId,
    /// its name in the legend: what the panel shows
    pub(crate) name: &'a str,
    /// the path as given, or a cloud's name: what the pick lines print
    pub(crate) given: &'a str,
    /// it has something in the scene
    pub(crate) in_scene: bool,
    /// shown and turned on: only then is it picked, and its picks marked
    pub(crate) on: bool,
    /// a cloud's points, lent, and the size they're drawn at, logical px
    pub(crate) cloud: Option<(&'a Cloud, f32)>,
    /// a shown mesh's box: its min and max corners
    pub(crate) mesh: Option<(Vec3, Vec3)>,
}

/// From the scene to the cursor's pixels.
pub(crate) struct Aim {
    /// the camera's projection × view
    pub(crate) mvp: Mat4,
    /// the window's size in logical pixels, as the cursor is
    pub(crate) logical: (f32, f32),
    /// the window's scale factor
    pub(crate) dpr: f32,
}

/// What a pick's line names of the file `id`: its path as given.
fn given<'a>(files: &[Pickable<'a>], id: FileId) -> Option<&'a str> {
    files.iter().find(|f| f.id == id).map(|f| f.given)
}

// }}}

// ============================================ Act ============================================ {{{

/// Does what `a` says on the picks; `files` are all of the window's, in
/// legend order. What's left for the frame and the OS comes back.
pub(crate) fn act(picks: &mut Picks, a: PickAction, files: &[Pickable], aim: &Aim) -> PickEffects {
    let mut fx = PickEffects::default();
    match a {
        PickAction::At(at) => pick_at(picks, at, files, aim, &mut fx),
        PickAction::Surface(at) => pick_surface(picks, at, files, &mut fx.lines),
        PickAction::Unpick(n) => picks.unpick(n, files, &mut fx.lines),
        PickAction::Clear => {
            while !picks.list.is_empty() {
                picks.unpick(None, files, &mut fx.lines);
            }
        }
        PickAction::Copy(n) => fx.clipboard = picks.copy(n, files),
        PickAction::Scroll { up } => picks.top = list::scroll(picks.list.len(), picks.top, PANEL_ROWS, up),
        PickAction::Panel => picks.panel = !picks.panel,
    }
    fx
}

/// Whether the scene has anything in: before the first piece there's
/// nothing to pick.
fn in_scene(files: &[Pickable]) -> bool {
    files.iter().any(|f| f.in_scene)
}

/// Shift + click at `at` (logical pixels): the point of a shown cloud
/// under it, kept and told on stdout; none there, the next frame looks
/// for a shown mesh's surface.
fn pick_at(picks: &mut Picks, at: (f32, f32), files: &[Pickable], aim: &Aim, fx: &mut PickEffects) {
    if !in_scene(files) {
        return;
    }
    let clouds = files.iter().filter(|f| f.on).filter_map(|f| {
        let (c, size) = f.cloud?;
        // a big point is picked anywhere it's drawn
        Some((f.id, c.points.as_slice(), PICK_RADIUS.max(size / 2.0)))
    });
    let Some((file, i)) = find::under(clouds, aim.mvp, aim.logical, at) else {
        fx.surface_at = Some((at.0 * aim.dpr, at.1 * aim.dpr));
        return;
    };
    let Some((c, _)) = files.iter().find(|f| f.id == file).and_then(|f| f.cloud) else {
        return;
    };
    let Some(&at) = c.points.get(i) else { return };
    let p = Pick {
        file: Some(file),
        index: c.file_index(i),
        at: at.into(),
    };
    picks.keep(p, files, &mut fx.lines);
}

/// The surface point a Shift click found at `at`: a pick if it's on a
/// shown mesh, its file the one whose box holds it, if only one does.
fn pick_surface(picks: &mut Picks, at: Vec3, files: &[Pickable], lines: &mut Vec<String>) {
    if !in_scene(files) {
        return;
    }
    let meshes = (files.iter().filter(|f| f.on)).filter_map(|f| f.mesh.map(|(lo, hi)| (f.id, lo, hi)));
    if let Some(p) = find::surface(at, meshes) {
        picks.keep(p, files, lines);
    }
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::{
        list::{marks, panel_view},
        *,
    };
    use crate::{
        camera::{View, WindowMetrics},
        math::{AxisAlignedBoundingBox, Viewport, vec3},
        test_support::cloud,
    };

    /// A view of the box from the origin to (2, 4, 6), an 800×600 logical
    /// window at scale 2.
    fn view() -> View {
        let mut view = View::new(Vec3::unit_z());
        view.set_window(WindowMetrics {
            viewport: Viewport::new_at_origo(1600, 1200),
            dpr: 2.0,
            logical: (800.0, 600.0),
        });
        let corners = [vec3(0.0, 0.0, 0.0), vec3(2.0, 4.0, 6.0)];
        view.scene_grew(&AxisAlignedBoundingBox::new_with_positions(&corners));
        view
    }

    fn aim() -> Aim {
        let view = view();
        let WindowMetrics { dpr, logical, .. } = view.window();
        Aim {
            mvp: view.mvp(),
            logical,
            dpr,
        }
    }

    /// A shown file with neither points nor a mesh, in the scene.
    fn file(id: u32, name: &str) -> Pickable<'_> {
        Pickable {
            id: FileId(id),
            name,
            given: name,
            in_scene: true,
            on: true,
            cloud: None,
            mesh: None,
        }
    }

    // the window's center is the camera's target, where the one point is
    #[test]
    fn pick_on_a_cloud_prints_its_line() {
        let c = cloud(vec![[1.0, 2.0, 3.0]]);
        let files = [Pickable {
            cloud: Some((&c, 1.0)),
            ..file(0, "a.pcd")
        }];
        let mut picks = Picks::default();
        assert_eq!(view().cam().target(), vec3(1.0, 2.0, 3.0));
        let fx = act(&mut picks, PickAction::At((400.0, 300.0)), &files, &aim());
        assert_eq!(fx.lines, [list::line("picked", &picks.list[0], "a.pcd")]);
        assert_eq!(fx.lines, ["picked #0 1 2 3 a.pcd"]);
        assert_eq!(fx.surface_at, None);
        assert!(picks.panel, "the first pick opens the panel");
        // a miss: the next frame looks for a surface, at the physical pixel
        let fx = act(&mut picks, PickAction::At((10.0, 20.0)), &files, &aim());
        assert_eq!(fx.lines, Vec::<String>::new());
        assert_eq!(fx.surface_at, Some((20.0, 40.0)));
        assert_eq!(picks.list.len(), 1);
    }

    // a point of a sample has no record number in the file: `#-`, as a
    // mesh's surface
    #[test]
    fn pick_on_a_sample_has_no_index() {
        let mut c = cloud(vec![[1.0, 2.0, 3.0]]);
        c.sampled_from = Some(120_000_000);
        let files = [Pickable {
            cloud: Some((&c, 1.0)),
            ..file(0, "big.pcd")
        }];
        let fx = act(&mut Picks::default(), PickAction::At((400.0, 300.0)), &files, &aim());
        assert_eq!(fx.lines, ["picked #- 1 2 3 big.pcd"]);
    }

    // a file turned off: its cloud isn't picked and the click looks for a
    // surface, its mesh's surface isn't picked, its picks' marks hide, a
    // surface pick of no one file's stays; a sample's pick has no record
    #[test]
    fn hidden_files_are_not_picked_and_sampled_ones_print_no_record() {
        let at = vec3(1.0, 2.0, 3.0);
        let c = cloud(vec![at.into()]);
        let mut sample = c.clone();
        sample.sampled_from = Some(120_000_000);
        let files = |c, on| {
            [
                Pickable {
                    on,
                    cloud: Some((c, 1.0)),
                    ..file(0, "a.pcd")
                },
                Pickable {
                    on,
                    mesh: Some((vec3(0.0, 0.0, 0.0), vec3(2.0, 4.0, 6.0))),
                    ..file(1, "part.stl")
                },
            ]
        };
        let mut picks = Picks::default();
        let marked = |picks: &Picks, files: &[Pickable]| marks(picks, files, &aim()).iter().map(|(n, _)| *n).collect::<Vec<_>>();
        // both on: each is picked, and marked
        let on = files(&c, true);
        let fx = act(&mut picks, PickAction::At((400.0, 300.0)), &on, &aim());
        assert_eq!(fx.lines, ["picked #0 1 2 3 a.pcd"]);
        let fx = act(&mut picks, PickAction::Surface(at), &on, &aim());
        assert_eq!(fx.lines, ["picked #- 1 2 3 part.stl"]);
        picks.list.push(Pick {
            file: None,
            index: None,
            at,
        });
        assert_eq!(marked(&picks, &on), [1, 2, 3]);
        let off = files(&c, false);
        let fx = act(&mut picks, PickAction::At((400.0, 300.0)), &off, &aim());
        assert_eq!(fx.lines, Vec::<String>::new());
        assert_eq!(fx.surface_at, Some((800.0, 600.0)));
        let fx = act(&mut picks, PickAction::Surface(at), &off, &aim());
        assert_eq!(fx.lines, Vec::<String>::new());
        assert_eq!(picks.list.len(), 3);
        assert_eq!(marked(&picks, &off), [3]);
        let fx = act(&mut picks, PickAction::At((400.0, 300.0)), &files(&sample, true), &aim());
        assert!(fx.lines[0].starts_with("picked #- "), "{:?}", fx.lines);
    }

    #[test]
    fn clear_picks_says_each_removed_last_first() {
        let at = |i: usize, x: f32| Pick {
            file: Some(FileId(0)),
            index: Some(i),
            at: vec3(x, 0.0, 0.0),
        };
        let mut picks = Picks {
            list: vec![at(4, 1.0), at(7, 2.0)],
            ..Picks::default()
        };
        assert_eq!(
            act(&mut picks, PickAction::Clear, &[file(0, "a.pcd")], &aim()).lines,
            ["removed #7 2 0 0 a.pcd", "removed #4 1 0 0 a.pcd"]
        );
        assert_eq!(picks.list, []);
    }

    /// The panel's rows as shown: each pick's number and its distance from
    /// the one before.
    fn rows(picks: &Picks, files: &[Pickable]) -> Vec<(String, String)> {
        let view = panel_view(picks, files);
        (view.rows.into_iter()).map(|(_, [n, _, _, _, _, delta], ..)| (n, delta)).collect()
    }

    // only a pick into an empty list opens the panel: P's word holds after it
    #[test]
    fn the_first_pick_opens_the_panel_and_p_closes_it() {
        let files = [Pickable {
            mesh: Some((vec3(0.0, 0.0, 0.0), vec3(2.0, 4.0, 6.0))),
            ..file(0, "part.stl")
        }];
        let mut picks = Picks::default();
        // the rows shown after each action
        let mut after = |a| {
            act(&mut picks, a, &files, &aim());
            rows(&picks, &files).len()
        };
        let pick = PickAction::Surface(vec3(1.0, 2.0, 3.0));
        assert_eq!(after(pick), 1, "the first pick opens it");
        assert_eq!(after(PickAction::Panel), 0, "P closes it");
        assert_eq!(after(pick), 0, "a second pick leaves it closed");
        assert_eq!(after(PickAction::Clear), 0);
        assert_eq!(after(pick), 1, "a pick into an emptied list opens it again");
    }

    // more picks than the panel's rows, each a step further from the one
    // before: the k-th is k from the (k-1)-th
    #[test]
    fn a_pick_shows_the_newest_and_a_removal_keeps_the_scroll() {
        let files = [Pickable {
            mesh: Some((vec3(0.0, 0.0, 0.0), vec3(100.0, 1.0, 1.0))),
            ..file(0, "part.stl")
        }];
        let mut picks = Picks::default();
        let mut x = 0.0;
        for k in 1..=11_u8 {
            x += f32::from(k);
            act(&mut picks, PickAction::Surface(vec3(x, 0.0, 0.0)), &files, &aim());
        }
        // rows `from` to `to`, by number and distance
        let expected =
            |from: usize, to: usize| -> Vec<(String, String)> { (from..=to).map(|n| (n.to_string(), format!("Δ {n}.000"))).collect() };
        let out_of_view = |picks: &Picks| {
            let v = panel_view(picks, &files);
            (v.above, v.below)
        };
        // the newest eight; the first in view still has its distance
        assert_eq!(rows(&picks, &files), expected(4, 11));
        assert_eq!(out_of_view(&picks), (3, 0));
        for _ in 0..2 {
            act(&mut picks, PickAction::Scroll { up: true }, &files, &aim());
        }
        assert_eq!(rows(&picks, &files), expected(2, 9));
        assert_eq!(out_of_view(&picks), (1, 2));
        // Shift + right click: the last pick goes, not the last in view
        act(&mut picks, PickAction::Unpick(None), &files, &aim());
        assert_eq!(rows(&picks, &files), expected(2, 9));
        assert_eq!(out_of_view(&picks), (1, 1));
        // a pick: back to the newest
        act(&mut picks, PickAction::Surface(vec3(x, 0.0, 0.0)), &files, &aim());
        assert_eq!(rows(&picks, &files), expected(4, 11));
        assert_eq!(out_of_view(&picks), (3, 0));
    }
}

// }}}
