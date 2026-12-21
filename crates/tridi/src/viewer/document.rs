//! The files a window shows, in legend order, each by an id that stays its
//! own however the others come and go, the points picked on them, and what
//! a loader's piece or end does to them.

// ========================================== Imports ========================================== {{{

use super::load::{Ready, State, Upload};
use crate::{
    Cloud, LoadError, Theme, count,
    display::{ColorMode, Overrides},
    file_id::FileId,
    math::AxisAlignedBoundingBox,
    model::LoadResult,
    pick::Pick,
    render::PointsIn,
};
use std::borrow::Cow;

// }}}

// ========================================= Document ========================================== {{{

/// A mesh's vertices and their normals; a cloud's normals alone, its
/// points being in [`Entry::cloud`].
pub(crate) type VertexNormals = (Vec<[f32; 3]>, Vec<[f32; 3]>);

/// One file of the window.
pub(crate) struct Entry {
    pub(crate) id: FileId,
    /// its name in the legend, the title and the lines on stdout
    pub(crate) name: String,
    /// the path as given, or a cloud's name: what the pick lines name
    pub(crate) given: String,
    pub(crate) state: State,
    /// it has a layer in the GPU scene, under its id, from its first piece
    /// on: kept if it fails later, its solids still drawn
    pub(crate) in_scene: bool,
    /// drawn, or turned off with its legend row, its digit or A
    pub(crate) visible: bool,
    /// its pieces' box, grown by each: what the view frames, kept if it
    /// fails later
    pub(crate) bounds: AxisAlignedBoundingBox,
    /// its points, if it's a cloud and shown: what Shift + click picks from
    pub(crate) cloud: Option<Cloud>,
    /// its normals for N: a mesh's vertices and their normals, its pieces'
    /// appended as they come; a cloud's normals alone, one per point of `cloud`
    pub(crate) normals: VertexNormals,
    /// its own settings: a display key with the mouse on its legend row
    /// sets them, a right click on the row clears them
    pub(crate) overrides: Overrides,
}

/// The files of a window, in legend order, and the points picked on them.
pub(crate) struct Document {
    entries: Vec<Entry>,
    /// the points picked, in order: Shift + right click takes the last off
    pub(crate) picks: Vec<Pick>,
    /// the next file's id: one more than the last, never one taken out
    next_id: u32,
    /// files not read yet
    pending: usize,
}

/// What a file all in leaves to say.
pub(crate) enum Finished {
    /// its line on stdout
    Shown(String),
    /// its name and why it failed
    Failed(String, LoadError),
}

impl Document {
    /// No files, no picks.
    pub(crate) fn new() -> Self {
        Self {
            entries: vec![],
            picks: vec![],
            next_id: 0,
            pending: 0,
        }
    }

    /// A file at the legend's end, loading, with a new id.
    pub(crate) fn add(&mut self, name: String, given: String) -> FileId {
        let id = FileId(self.next_id);
        self.entries.push(Entry {
            id,
            name,
            given,
            state: State::Loading,
            in_scene: false,
            visible: true,
            bounds: AxisAlignedBoundingBox::EMPTY,
            cloud: None,
            normals: (vec![], vec![]),
            overrides: Overrides::default(),
        });
        self.next_id += 1;
        self.pending += 1;
        id
    }

    /// A piece of the file `id` read: its cloud, normal lines and box in,
    /// the file in the scene and shown, its count and box grown; the first
    /// takes its tint from `theme`, the one now, which may not be the one
    /// it was read under. What only the GPU takes ([`Entry::points_in`]
    /// adds what the document keeps).
    pub(crate) fn piece(&mut self, id: FileId, r: Ready, theme: &Theme) -> Upload {
        let Some(e) = self.get_mut(id) else { return r.upload };
        if let Some(c) = r.cloud {
            e.cloud = Some(c);
        }
        append(&mut e.normals.0, r.vertices);
        append(&mut e.normals.1, r.normals);
        e.bounds.expand_with_aabb(r.bounds);
        e.in_scene = true;
        if let State::Shown { count, bb, .. } = &mut e.state {
            *count += r.count;
            bb.expand_with_aabb(r.bb);
        } else {
            e.state = State::Shown {
                caps: r.caps,
                tint: theme.tint(e.id.tint_index()),
                count: r.count,
                unit: r.unit,
                bb: r.bb,
                loading: true,
                skipped: 0,
            };
        }
        r.upload
    }

    /// The file `id` all in, `result` the STEP solids given up on or why it
    /// failed: its line on stdout or its failure; None if it isn't shown.
    pub(crate) fn finish(&mut self, id: FileId, result: LoadResult<usize>) -> Option<Finished> {
        self.pending = self.pending.saturating_sub(1);
        let f = self.get_mut(id)?;
        match result {
            Ok(n) => {
                if let State::Shown { loading, skipped, .. } = &mut f.state {
                    (*loading, *skipped) = (false, n);
                }
                // a load that went well sent at least one piece
                done_line(f, n).map(Finished::Shown)
            }
            Err(e) => {
                f.state = State::Failed;
                Some(Finished::Failed(f.name.clone(), e))
            }
        }
    }

    /// Every file read, or failed.
    pub(crate) fn all_in(&self) -> bool {
        self.pending == 0
    }

    pub(crate) fn get(&self, id: FileId) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    pub(crate) fn get_mut(&mut self, id: FileId) -> Option<&mut Entry> {
        self.entries.iter_mut().find(|e| e.id == id)
    }

    pub(crate) fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub(crate) fn entries_mut(&mut self) -> &mut [Entry] {
        &mut self.entries
    }

    /// The box of every file with a piece in: a hidden one too, and one
    /// that failed after some solids, so turning a file off moves neither
    /// the framing nor the triad nor the grid.
    pub(crate) fn bounds(&self) -> AxisAlignedBoundingBox {
        let mut bb = AxisAlignedBoundingBox::EMPTY;
        for e in &self.entries {
            bb.expand_with_aabb(e.bounds);
        }
        bb
    }
}

impl Entry {
    /// How many of its points or triangles are shown, `count` of `unit`,
    /// each number written by `number`: `12 points`, or for a sample of a
    /// scan too big to hold, `showing 40M of 120M points` in the legend
    /// (`count::short`), `showing 40,000,000 of 120,000,000 points` on
    /// stdout (`count::full`).
    pub(crate) fn counted(&self, count: usize, unit: &str, number: fn(usize) -> String) -> String {
        let count = number(count);
        match self.cloud.as_ref().and_then(|c| c.sampled_from) {
            Some(all) => format!("showing {count} of {} {unit}", number(all)),
            None => format!("{count} {unit}"),
        }
    }

    /// Its cloud as the scene takes it: the points and normals it keeps,
    /// lent, with `colors` and `fields`, which only the GPU takes; None if
    /// it has no cloud.
    pub(crate) fn points_in(&self, colors: Option<Vec<[u8; 3]>>, fields: Vec<Vec<f32>>) -> Option<PointsIn<'_>> {
        let c = self.cloud.as_ref()?;
        Some(PointsIn {
            points: Cow::Borrowed(&c.points),
            colors,
            normals: Some(Cow::Borrowed(self.normals.1.as_slice())).filter(|n| !n.is_empty()),
            fields,
        })
    }
}

/// `src` at the end of `dst`: moved, not copied, when `dst` is empty (a
/// cloud's normals, a file's first piece).
fn append<T>(dst: &mut Vec<T>, mut src: Vec<T>) {
    if dst.is_empty() {
        *dst = src;
    } else {
        dst.append(&mut src);
    }
}

/// What stdout says of a file all in, `skipped` the STEP solids given up
/// on: its size, its extent, its tint when that's what it shows at the
/// start; None if it isn't shown.
fn done_line(e: &Entry, skipped: usize) -> Option<String> {
    let State::Shown {
        caps,
        tint,
        count,
        unit,
        bb,
        ..
    } = &e.state
    else {
        return None;
    };
    let size = bb.max() - bb.min();
    // the tint, when it's what the points get at the start
    let tag = if caps.auto == ColorMode::Tint {
        let [red, green, blue] = *tint;
        format!("  color [{red:.2}, {green:.2}, {blue:.2}]")
    } else {
        String::new()
    };
    let skip = if skipped > 0 {
        format!(", {} solids skipped", count::full(skipped))
    } else {
        String::new()
    };
    Some(format!(
        "{}: {}, extent [{:.3}, {:.3}, {:.3}]{tag}{skip}",
        e.name,
        e.counted(*count, unit, count::full),
        size.x,
        size.y,
        size.z
    ))
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::{View, WindowMetrics};
    use crate::math::{AxisAlignedBoundingBox, Vec3, Viewport, vec3};
    use crate::{DARK, LIGHT, display::Caps, test_support::cloud};

    /// A document of files named as given, in that order.
    fn doc<const N: usize>(names: [&str; N]) -> (Document, [FileId; N]) {
        let mut d = Document::new();
        let ids = names.map(|n| d.add(n.to_owned(), format!("dir/{n}")));
        (d, ids)
    }

    fn shown(auto: ColorMode, count: usize, unit: &'static str, max: [f32; 3], tint: [f32; 3]) -> State {
        State::Shown {
            caps: Caps {
                mesh: unit == "triangles",
                rgb: false,
                normals: false,
                fields: vec![],
                auto,
            },
            tint,
            count,
            unit,
            bb: AxisAlignedBoundingBox::new_with_positions(&[vec3(0.0, 0.0, 0.0), max.into()]),
            loading: false,
            skipped: 0,
        }
    }

    // the line a file all in prints, as `App::done` printed it before the document
    #[test]
    fn done_line_is_unchanged() {
        let (mut d, [a, b]) = doc(["a.pcd", "b.step"]);
        d.get_mut(a).unwrap().state = shown(ColorMode::Tint, 2, "points", [1.0, 2.0, 3.0], [0.12, 0.34, 0.56]);
        d.get_mut(b).unwrap().state = shown(ColorMode::Rgb, 12, "triangles", [1.0; 3], [0.5; 3]);
        assert_eq!(
            done_line(d.get(a).unwrap(), 0).as_deref(),
            Some("a.pcd: 2 points, extent [1.000, 2.000, 3.000]  color [0.12, 0.34, 0.56]")
        );
        assert_eq!(
            done_line(d.get(b).unwrap(), 2).as_deref(),
            Some("b.step: 12 triangles, extent [1.000, 1.000, 1.000], 2 solids skipped")
        );
        // still loading: nothing to say
        let (d, [c]) = doc(["c.pcd"]);
        assert_eq!(done_line(d.get(c).unwrap(), 0), None);
        // a sample of a scan too big to hold says so
        let (mut d, [big]) = doc(["s.pcd"]);
        let entry = d.get_mut(big).unwrap();
        entry.state = shown(ColorMode::Rgb, 40_000_000, "points", [1.0; 3], [0.5; 3]);
        let mut sample = Cloud::default();
        sample.sampled_from = Some(120_000_000);
        entry.cloud = Some(sample);
        assert_eq!(
            done_line(d.get(big).unwrap(), 0).as_deref(),
            Some("s.pcd: showing 40,000,000 of 120,000,000 points, extent [1.000, 1.000, 1.000]")
        );
        // the legend says it short
        let row = d.get(big).unwrap();
        assert_eq!(row.counted(40_000_000, "points", count::short), "showing 40M of 120M points");
    }

    /// A piece of `count` points, its box from the origin to `max`, with
    /// one normal line.
    fn ready(count: usize, max: [f32; 3]) -> Ready {
        let bb = AxisAlignedBoundingBox::new_with_positions(&[vec3(0.0, 0.0, 0.0), max.into()]);
        Ready {
            upload: Upload::Cloud {
                colors: None,
                fields: vec![],
            },
            caps: Caps {
                mesh: false,
                rgb: true,
                normals: true,
                fields: vec![],
                auto: ColorMode::Rgb,
            },
            count,
            unit: "points",
            bb,
            bounds: bb,
            cloud: Some(cloud(vec![[0.0; 3], max])),
            vertices: vec![max],
            normals: vec![[0.0, 0.0, 1.0]],
        }
    }

    /// A shown file's count, the max corner of its box, its tint and
    /// whether it's still loading.
    fn counted(e: &Entry) -> Option<(usize, Vec3, [f32; 3], bool)> {
        match &e.state {
            State::Shown {
                count, bb, tint, loading, ..
            } => Some((*count, bb.max(), *tint, *loading)),
            State::Loading | State::Failed => None,
        }
    }

    // a file's pieces: the first shows it in the theme of the time, still
    // loading; the next grow its count, its box and its normal lines
    #[test]
    fn pieces_grow_the_file() {
        let (mut d, [a, b]) = doc(["a.step", "b.pcd"]);
        let upload = d.piece(a, ready(2, [1.0; 3]), &LIGHT);
        assert!(matches!(upload, Upload::Cloud { .. }));
        let e = d.get(a).unwrap();
        let points = e.points_in(None, vec![]).map(|p| p.points.len());
        assert_eq!(points, Some(2), "the scene gets the piece, from the document");
        assert!(e.in_scene);
        assert_eq!(counted(e), Some((2, vec3(1.0, 1.0, 1.0), LIGHT.tint(0), true)));
        d.piece(a, ready(3, [2.0, 1.0, 1.0]), &DARK);
        let e = d.get(a).unwrap();
        assert_eq!(counted(e), Some((5, vec3(2.0, 1.0, 1.0), LIGHT.tint(0), true)));
        assert_eq!((e.bounds.max(), e.normals.0.len(), e.normals.1.len()), (vec3(2.0, 1.0, 1.0), 2, 2));
        // the other file isn't touched, and the document's box holds both pieces
        assert!(matches!(d.get(b).unwrap().state, State::Loading));
        assert_eq!(d.bounds().max(), vec3(2.0, 1.0, 1.0));
    }

    // a file all in: its line for stdout, the STEP solids given up on in it;
    // the window waits for every file, failed ones too
    #[test]
    fn finish_tells_its_line() {
        let (mut d, [a, b]) = doc(["a.pcd", "b.pcd"]);
        d.piece(a, ready(2, [1.0, 2.0, 3.0]), &LIGHT);
        let line = "a.pcd: 2 points, extent [1.000, 2.000, 3.000], 1 solids skipped";
        assert!(matches!(d.finish(a, Ok(1)), Some(Finished::Shown(l)) if l == line));
        assert!(matches!(
            d.get(a).unwrap().state,
            State::Shown {
                loading: false,
                skipped: 1,
                ..
            }
        ));
        assert!(!d.all_in(), "b is still loading");
        // a load that sent no piece: nothing to say, but in
        assert!(d.finish(b, Ok(0)).is_none());
        assert!(d.all_in());
    }

    // a file that fails: its name and why, the pieces it sent kept
    #[test]
    fn finish_reports_a_failure() {
        let (mut d, [a]) = doc(["a.step"]);
        d.piece(a, ready(2, [1.0; 3]), &LIGHT);
        let failed = d.finish(a, Err(LoadError::NoMesh));
        assert!(matches!(failed, Some(Finished::Failed(name, LoadError::NoMesh)) if name == "a.step"));
        let e = d.get(a).unwrap();
        assert!(matches!(e.state, State::Failed));
        assert!(e.in_scene && !e.bounds.is_empty(), "its solids stay");
        assert!(d.all_in());
    }

    #[test]
    fn ids_are_never_reused() {
        let (mut d, ids) = doc(["a", "b", "c"]);
        let new = d.add("d".to_owned(), "d".to_owned());
        assert!(!ids.contains(&new), "{new:?} in {ids:?}");
    }

    #[test]
    fn tint_follows_the_id() {
        let (mut d, [a, b, c]) = doc(["a", "b", "c"]);
        let new = d.add("d".to_owned(), "d".to_owned());
        assert_eq!((a.tint_index(), b.tint_index(), c.tint_index(), new.tint_index()), (0, 1, 2, 3));
    }

    // a hidden file still counts in the bounds: R and the views frame as
    // with it shown
    #[test]
    fn hidden_files_still_frame() {
        let mut doc = Document::new();
        let ids = [0.0_f32, 2.0].map(|at| {
            let id = doc.add(format!("{at}"), format!("{at}"));
            let corners = [vec3(at, at, at), vec3(at + 1.0, at + 1.0, at + 1.0)];
            doc.get_mut(id).unwrap().bounds = AxisAlignedBoundingBox::new_with_positions(&corners);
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
}

// }}}
