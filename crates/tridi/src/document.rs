//! The files a window shows, in legend order, each by an id that stays its
//! own however the others come and go: what each can show and its own
//! settings, what a loader's piece or end does to them, and what a user does
//! to which are drawn.

// ========================================== Imports ========================================== {{{

use crate::{
    Cloud, LoadError, Theme,
    color::{ColorMode, auto_mode, own_colors},
    count,
    file_id::FileId,
    load::{
        Item, LoadResult,
        merge::merged,
        mesh::{bbox, triangles, vertex_normals},
        split_normals,
    },
    math::{AxisAlignedBoundingBox, CpuModel, Geometry, Vec3},
};
use std::borrow::Cow;
use tridi_render::{PointsIn, mesh_bounds};

// }}}

// ========================================== Actions ========================================== {{{

/// One thing a user can do to which files are drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum FileAction {
    /// a click on a legend row: that file off or on
    Toggle(FileId),
    /// A: every file off, or all back on
    ToggleAll,
}

// }}}

// =========================================== State =========================================== {{{

/// What a file can show, known once it's read.
pub(crate) struct Caps {
    pub mesh: bool,
    pub rgb: bool,
    pub normals: bool,
    pub fields: Vec<String>,
    /// What `Auto` means for this file: never `Auto` itself.
    pub auto: ColorMode,
}

/// One file's own values, each falling back to `display::Display`.
#[derive(Default)]
pub(crate) struct Overrides {
    /// the point size in steps from all files' (`Display::size_step`), so
    /// it follows theirs
    pub size_offset: Option<i32>,
    pub color: Option<ColorMode>,
    pub tint: Option<[f32; 3]>,
    pub wire: Option<bool>,
    pub other_shading: Option<bool>,
    pub cull: Option<bool>,
    pub normals: Option<bool>,
}

pub(crate) enum State {
    Loading,
    Failed,
    /// what it can show, its base tint, how many
    /// points or triangles so far and their bbox; `loading` until the last
    /// of a STEP file's solids is in, then how many were given up on
    Shown {
        caps: Caps,
        tint: [f32; 3],
        count: usize,
        unit: &'static str,
        bb: AxisAlignedBoundingBox,
        loading: bool,
        skipped: usize,
    },
}

// }}}

// ========================================== Pieces =========================================== {{{

/// What only the GPU takes of a piece. A cloud's points and normals aren't
/// here: the document keeps them (picking, N's lines) and the upload
/// borrows them from it.
pub(crate) enum Upload {
    Mesh(CpuModel),
    Cloud {
        colors: Option<Vec<[u8; 3]>>,
        fields: Vec<Vec<f32>>,
    },
}

/// A file read on a loader thread, or one of a STEP file's solids, made
/// ready for the scene.
pub(crate) struct Piece {
    pub(crate) upload: Upload,
    /// what its file can show, the same for each of a STEP file's solids
    pub(crate) caps: Caps,
    pub(crate) count: usize,
    pub(crate) unit: &'static str,
    /// the tight box of its points or placed vertices: the extent stdout
    /// says, what a surface pick's file is found by
    pub(crate) bb: AxisAlignedBoundingBox,
    /// its box as the scene places it: what the view frames
    pub(crate) bounds: AxisAlignedBoundingBox,
    /// a cloud's points, kept for picking, with their records in the file
    /// (no colors: the GPU has them)
    pub(crate) cloud: Option<Cloud>,
    /// N's lines: a mesh's vertices, placed, and their normals; a cloud's
    /// normals, one per point of `cloud` (none if it has none)
    pub(crate) vertices: Vec<[f32; 3]>,
    pub(crate) normals: Vec<[f32; 3]>,
}

impl Piece {
    /// Makes what was read ready for the scene, with what its file can show;
    /// `tint` is its file's base tint, `several` whether other files are open.
    pub(crate) fn read(item: Item, tint: [f32; 3], several: bool) -> Self {
        match item {
            Item::Cloud(mut c, fields) => {
                let own = own_colors(&c, several.then_some(tint)).is_some();
                let (normals, fields) = split_normals(fields);
                // a cloud's box in the scene is its tight box
                let bb = bbox(c.points.iter().copied().map(Vec3::from));
                Self {
                    bb,
                    bounds: bb,
                    caps: Caps {
                        mesh: false,
                        rgb: c.colors.is_some(),
                        normals: normals.is_some(),
                        fields: fields.iter().map(|f| f.name.clone()).collect(),
                        auto: auto_mode(own, several),
                    },
                    count: c.points.len(),
                    unit: "points",
                    upload: Upload::Cloud {
                        colors: c.colors.take(),
                        fields: fields.into_iter().map(|f| f.values).collect(),
                    },
                    cloud: Some(c),
                    vertices: vec![],
                    normals: normals.unwrap_or_default(),
                }
            }
            Item::Mesh(m) => {
                // as few parts as draw it: one draw call each, every frame
                let m = merged(m);
                let (vertices, normals) = vertex_normals(&m);
                Self {
                    vertices,
                    normals,
                    bb: bbox(m.geometries.iter().flat_map(|g| {
                        match &g.geometry {
                            Geometry::Triangles(t) => t
                                .positions
                                .to_f32()
                                .into_iter()
                                .map(|v| (g.transformation * v.extend(1.0)).truncate())
                                .collect(),
                            Geometry::Points(_) => vec![],
                        }
                    })),
                    // its parts boxed apart, as the scene places them
                    bounds: mesh_bounds(&m),
                    // its own colors or material; its vertex normals shade it
                    caps: Caps {
                        mesh: true,
                        rgb: true,
                        normals: true,
                        fields: vec![],
                        auto: ColorMode::Rgb,
                    },
                    cloud: None,
                    count: triangles(&m),
                    unit: "triangles",
                    upload: Upload::Mesh(m),
                }
            }
        }
    }
}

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

/// The files of a window, in legend order.
pub(crate) struct Document {
    entries: Vec<Entry>,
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
    /// No files.
    pub(crate) fn new() -> Self {
        Self {
            entries: vec![],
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
    pub(crate) fn piece(&mut self, id: FileId, p: Piece, theme: &Theme) -> Upload {
        let Some(e) = self.get_mut(id) else { return p.upload };
        if let Some(c) = p.cloud {
            e.cloud = Some(c);
        }
        append(&mut e.normals.0, p.vertices);
        append(&mut e.normals.1, p.normals);
        e.bounds.expand_with_aabb(p.bounds);
        e.in_scene = true;
        if let State::Shown { count, bb, .. } = &mut e.state {
            *count += p.count;
            bb.expand_with_aabb(p.bb);
        } else {
            e.state = State::Shown {
                caps: p.caps,
                tint: theme.tint(e.id.tint_index()),
                count: p.count,
                unit: p.unit,
                bb: p.bb,
                loading: true,
                skipped: 0,
            };
        }
        p.upload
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
    /// Whether it's shown and turned on: what picks and N look at.
    pub(crate) fn is_on(&self) -> bool {
        matches!(self.state, State::Shown { .. }) && self.visible
    }

    /// What it can show, None while it isn't shown (loading, failed).
    pub(crate) fn caps(&self) -> Option<&Caps> {
        match &self.state {
            State::Shown { caps, .. } => Some(caps),
            State::Loading | State::Failed => None,
        }
    }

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

// ============================================ Act ============================================ {{{

/// Does what `a` says on the files; what stdout says of it comes back, in order.
pub(crate) fn act(doc: &mut Document, a: FileAction) -> Vec<String> {
    let mut lines = vec![];
    match a {
        FileAction::Toggle(id) => toggle(doc, id, &mut lines),
        FileAction::ToggleAll => {
            for id in flip_all(doc.entries()) {
                toggle(doc, id, &mut lines);
            }
        }
    }
    lines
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

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::{AxisAlignedBoundingBox, Vec3, vec3};
    use crate::{
        DARK, LIGHT, MESH,
        load::{Purpose, load},
        test_support::cloud,
    };
    use std::ptr;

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
    fn piece(count: usize, max: [f32; 3]) -> Piece {
        let bb = AxisAlignedBoundingBox::new_with_positions(&[vec3(0.0, 0.0, 0.0), max.into()]);
        Piece {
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
        let upload = d.piece(a, piece(2, [1.0; 3]), &LIGHT);
        assert!(matches!(upload, Upload::Cloud { .. }));
        let e = d.get(a).unwrap();
        let points = e.points_in(None, vec![]).map(|p| p.points.len());
        assert_eq!(points, Some(2), "the scene gets the piece, from the document");
        assert!(e.in_scene);
        assert_eq!(counted(e), Some((2, vec3(1.0, 1.0, 1.0), LIGHT.tint(0), true)));
        d.piece(a, piece(3, [2.0, 1.0, 1.0]), &DARK);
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
        d.piece(a, piece(2, [1.0, 2.0, 3.0]), &LIGHT);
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
        d.piece(a, piece(2, [1.0; 3]), &LIGHT);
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

    // a file loading or failed with nothing in isn't in the scene: it isn't on
    // for A, which turns the hidden ones back on
    #[test]
    fn files_without_a_layer_are_not_on() {
        let (mut doc, ids) = doc(["f0"]);
        let f = doc.get_mut(ids[0]).unwrap();
        (f.in_scene, f.state) = (true, shown(ColorMode::Tint, 1, "points", [1.0; 3], LIGHT.tint(0)));
        f.visible = false;
        let loading = doc.add("loading".to_owned(), "loading".to_owned());
        let failed = doc.add("failed".to_owned(), "failed".to_owned());
        doc.get_mut(failed).unwrap().state = State::Failed;
        assert!(doc.get(loading).is_some_and(|f| f.visible && !f.in_scene));
        assert_eq!(flip_all(doc.entries()), [ids[0]]);
        // all on: A turns the shown one off
        doc.get_mut(ids[0]).unwrap().visible = true;
        assert_eq!(flip_all(doc.entries()), [ids[0]]);
    }

    /// Two points with these colors and these fields, all 0 and 1.
    fn item(colors: Option<Vec<[u8; 3]>>, fields: &[&str]) -> Item {
        let n = fields.len();
        let pcd = format!(
            "VERSION 0.7\nFIELDS x y z {}\nSIZE 4 4 4{}\nTYPE F F F{}\nCOUNT 1 1 1{}\nWIDTH 2\nHEIGHT 1\nPOINTS 2\nDATA ascii\n0 0 0{}\n1 1 1{}\n",
            fields.join(" "),
            " 4".repeat(n),
            " F".repeat(n),
            " 1".repeat(n),
            " 0".repeat(n),
            " 1".repeat(n),
        );
        let (_, fields) = tridi_formats::parse_cloud_with_fields(pcd.as_bytes(), "pcd", tridi_formats::ReadOptions::ALL).unwrap();
        let points = vec![[0.0; 3], [1.0; 3]];
        let mut cloud = Cloud::default();
        (cloud.points, cloud.colors) = (points, colors);
        Item::Cloud(cloud, fields)
    }

    // an OBJ whose every triangle has a material of its own (a CAD export
    // colored face by face) is drawn as one part, not one draw call a
    // material: the reviewer's 100k-material OBJ took seconds a frame
    #[test]
    fn a_model_of_many_materials_is_one_part() {
        use crate::test_support::tmp;
        use std::fmt::Write as _;
        let (mut obj, mut mtl) = ("mtllib many.mtl\nv 0 0 0\nv 1 0 0\nv 1 1 0\n".to_owned(), String::new());
        for k in 0..1000_u16 {
            writeln!(
                mtl,
                "newmtl m{k}\nNs 10\nKa 0 0 0\nKd {} 0.5 0.25\nKs 0 0 0\nd 1\nillum 2",
                f32::from(k) / 1000.0
            )
            .unwrap();
            writeln!(obj, "usemtl m{k}\nf 1 2 3").unwrap();
        }
        tmp("many.mtl", mtl.as_bytes());
        let path = tmp("many.obj", obj.as_bytes());
        let mut parts = vec![];
        load(&path, MESH, Purpose::View, &|| false, &mut |item| {
            if let Upload::Mesh(m) = Piece::read(item, LIGHT.tint(0), false).upload {
                parts.push(m.geometries.len());
            }
        })
        .unwrap();
        assert_eq!(parts, [1]);
    }

    // the points picking uses are the reader's, not a copy of them
    #[test]
    fn a_cloud_is_kept_not_copied() {
        let item = item(None, &["nx", "ny", "nz"]);
        let at = match &item {
            Item::Cloud(c, _) => c.points.as_ptr(),
            Item::Mesh(_) => ptr::null(),
        };
        let r = Piece::read(item, LIGHT.tint(0), false);
        assert_eq!(r.cloud.unwrap().points.as_ptr(), at);
    }

    // what a file can show, and today's rule as its auto
    #[test]
    fn caps_of_a_cloud() {
        let tint = LIGHT.tint(3);
        let r = Piece::read(item(None, &["nx", "intensity", "ny", "nz", "curvature"]), tint, false);
        let c = &r.caps;
        assert!(!c.mesh && !c.rgb && c.normals);
        // N's: a normal per point, kept beside the points picking uses
        assert_eq!((r.normals.len(), r.vertices.len()), (2, 0));
        assert_eq!(c.fields, ["intensity", "curvature"]);
        assert_eq!(c.auto, ColorMode::Height);
        // several files: a tint, unless its own colors say something
        assert_eq!(Piece::read(item(None, &[]), tint, true).caps.auto, ColorMode::Tint);
        let grey = Some(vec![[128; 3]; 2]);
        let r = Piece::read(item(grey.clone(), &[]), tint, true);
        assert!(r.caps.rgb);
        assert_eq!(r.caps.auto, ColorMode::Tint);
        assert_eq!(Piece::read(item(grey, &[]), tint, false).caps.auto, ColorMode::Rgb);
        let two = Some(vec![[128; 3], [26; 3]]);
        assert_eq!(Piece::read(item(two, &[]), tint, true).caps.auto, ColorMode::Rgb);
    }
}

// }}}
