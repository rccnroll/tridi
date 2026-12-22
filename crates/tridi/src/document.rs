//! The files a window shows, in legend order, each by an id that stays its
//! own however the others come and go: what each can show and its own
//! settings, what a loader's piece or end does to them, and what a user does
//! to which are drawn.

// ========================================== Imports ========================================== {{{

use crate::{
    Cloud, LoadError, Theme,
    color::{ColorMode, one_color},
    count,
    file_id::FileId,
    load::{
        Item, LoadResult,
        merge::merged,
        mesh::{bbox, triangles, vertex_normals},
        split_normals,
    },
    math::{self, AxisAlignedBoundingBox, CpuModel, Vec3},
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
#[expect(clippy::struct_excessive_bools, reason = "four independent facts of a file")]
pub(crate) struct Caps {
    pub mesh: bool,
    pub rgb: bool,
    /// its own colors are one for all its points, more than one
    pub one_color: bool,
    pub normals: bool,
    pub fields: Vec<String>,
}

impl Caps {
    /// What `Auto` means for this file, never `Auto` itself: its own colors
    /// if it has them and they're kept, else its tint among `several` files,
    /// else the height ramp. With several files open one color for every
    /// point (our scans' grey rgb) says nothing, and two of them overlapping
    /// would look like one cloud.
    pub(crate) fn auto(&self, several: bool) -> ColorMode {
        match (self.rgb && !(several && self.one_color), several) {
            (true, _) => ColorMode::Rgb,
            (false, true) => ColorMode::Tint,
            (false, false) => ColorMode::Height,
        }
    }

    /// What it's made of, as its count says.
    pub(crate) fn unit(&self) -> &'static str {
        if self.mesh { "triangles" } else { "points" }
    }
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
    /// what it can show, how many points or triangles so far and the tight
    /// box of them, the extent stdout says; `loading` until the last of a
    /// STEP file's solids is in, then how many were given up on
    Shown {
        caps: Caps,
        count: usize,
        extent: AxisAlignedBoundingBox,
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

/// What the document keeps of a file: what picking and N's lines read.
pub(crate) enum Geometry {
    /// its points, what Shift + click picks from, with their records in the
    /// file (no colors: the GPU has them), and its normals, one per point
    /// (none if it has none)
    Cloud { cloud: Cloud, normals: Vec<[f32; 3]> },
    /// its vertices, placed, and their normals, a STEP file's solids' one
    /// after the other
    Mesh { vertices: Vec<[f32; 3]>, normals: Vec<[f32; 3]> },
}

impl Geometry {
    /// Its normals to draw, a cloud's or a mesh's vertices'; empty if it has none.
    pub(crate) fn normals(&self) -> &[[f32; 3]] {
        match self {
            Self::Cloud { normals, .. } | Self::Mesh { normals, .. } => normals,
        }
    }
}

/// A file read on a loader thread, or one of a STEP file's solids, made
/// ready for the scene.
pub(crate) struct Piece {
    pub(crate) upload: Upload,
    /// what its file can show, the same for each of a STEP file's solids
    pub(crate) caps: Caps,
    pub(crate) count: usize,
    /// the tight box of its points or placed vertices: the extent stdout
    /// says, what a surface pick's file is found by
    pub(crate) extent: AxisAlignedBoundingBox,
    /// its box as the scene places it: what the view frames
    pub(crate) placed: AxisAlignedBoundingBox,
    pub(crate) geometry: Geometry,
}

impl Piece {
    /// Makes what was read ready for the scene, with what its file can show.
    pub(crate) fn read(item: Item) -> Self {
        match item {
            Item::Cloud(mut c, fields) => {
                let one_color = one_color(&c);
                let (normals, fields) = split_normals(fields);
                // a cloud's box in the scene is its tight box
                let bb = bbox(c.points.iter().copied().map(Vec3::from));
                Self {
                    extent: bb,
                    placed: bb,
                    caps: Caps {
                        mesh: false,
                        rgb: c.colors.is_some(),
                        one_color,
                        normals: normals.is_some(),
                        fields: fields.iter().map(|f| f.name.clone()).collect(),
                    },
                    count: c.points.len(),
                    upload: Upload::Cloud {
                        colors: c.colors.take(),
                        fields: fields.into_iter().map(|f| f.values).collect(),
                    },
                    geometry: Geometry::Cloud {
                        cloud: c,
                        normals: normals.unwrap_or_default(),
                    },
                }
            }
            Item::Mesh(m) => {
                // as few parts as draw it: one draw call each, every frame
                let m = merged(m);
                let (vertices, normals) = vertex_normals(&m);
                Self {
                    geometry: Geometry::Mesh { vertices, normals },
                    extent: bbox(m.geometries.iter().flat_map(|g| {
                        match &g.geometry {
                            math::Geometry::Triangles(t) => t
                                .positions
                                .to_f32()
                                .into_iter()
                                .map(|v| (g.transformation * v.extend(1.0)).truncate())
                                .collect(),
                            math::Geometry::Points(_) => vec![],
                        }
                    })),
                    // its parts boxed apart, as the scene places them
                    placed: mesh_bounds(&m),
                    // its own colors or material; its vertex normals shade it
                    caps: Caps {
                        mesh: true,
                        rgb: true,
                        one_color: false,
                        normals: true,
                        fields: vec![],
                    },
                    count: triangles(&m),
                    upload: Upload::Mesh(m),
                }
            }
        }
    }
}

// }}}

// ========================================= Document ========================================== {{{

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
    /// its pieces' box as the scene places them, grown by each: what the
    /// view frames, kept if it fails later
    pub(crate) placed: AxisAlignedBoundingBox,
    /// None until its first piece; kept if it fails later
    pub(crate) geometry: Option<Geometry>,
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
            placed: AxisAlignedBoundingBox::EMPTY,
            geometry: None,
            overrides: Overrides::default(),
        });
        self.next_id += 1;
        self.pending += 1;
        id
    }

    /// A piece of the file `id` read: its geometry and box in, the file in
    /// the scene and shown, its count and boxes grown. What only the GPU
    /// takes ([`Entry::points_in`] adds what the document keeps).
    pub(crate) fn piece(&mut self, id: FileId, p: Piece) -> Upload {
        let Some(e) = self.get_mut(id) else { return p.upload };
        match (&mut e.geometry, p.geometry) {
            (
                Some(Geometry::Mesh { vertices, normals }),
                Geometry::Mesh {
                    vertices: mut more,
                    normals: mut theirs,
                },
            ) => {
                vertices.append(&mut more);
                normals.append(&mut theirs);
            }
            // the first piece, moved in: a cloud comes in one
            (kept, first) => *kept = Some(first),
        }
        e.placed.expand_with_aabb(p.placed);
        e.in_scene = true;
        if let State::Shown { count, extent, .. } = &mut e.state {
            *count += p.count;
            extent.expand_with_aabb(p.extent);
        } else {
            e.state = State::Shown {
                caps: p.caps,
                count: p.count,
                extent: p.extent,
                loading: true,
                skipped: 0,
            };
        }
        p.upload
    }

    /// The file `id` all in, `result` the STEP solids given up on or why it
    /// failed: its line on stdout, its tint `theme`'s, or its failure; None if
    /// it isn't shown.
    pub(crate) fn finish(&mut self, id: FileId, result: LoadResult<usize>, theme: &Theme) -> Option<Finished> {
        self.pending = self.pending.saturating_sub(1);
        let several = self.several();
        let f = self.get_mut(id)?;
        match result {
            Ok(n) => {
                if let State::Shown { loading, skipped, .. } = &mut f.state {
                    (*loading, *skipped) = (false, n);
                }
                // a load that went well sent at least one piece
                done_line(f, several, theme, n).map(Finished::Shown)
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

    /// Whether it has several files: what a file's `Auto` means depends on it.
    pub(crate) fn several(&self) -> bool {
        self.entries.len() > 1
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

    /// The box of every file with a piece in: a hidden one too, and one
    /// that failed after some solids, so turning a file off moves neither
    /// the framing nor the triad nor the grid.
    pub(crate) fn bounds(&self) -> AxisAlignedBoundingBox {
        let mut bb = AxisAlignedBoundingBox::EMPTY;
        for e in &self.entries {
            bb.expand_with_aabb(e.placed);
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

    /// Its tint in `theme`, while its own settings give it none: its id's, so
    /// the order the files finish in changes nothing.
    pub(crate) fn base_tint(&self, theme: &Theme) -> [f32; 3] {
        theme.tint(self.id.tint_index())
    }

    /// Its points, if it's a cloud with its piece in.
    pub(crate) fn cloud(&self) -> Option<&Cloud> {
        match &self.geometry {
            Some(Geometry::Cloud { cloud, .. }) => Some(cloud),
            Some(Geometry::Mesh { .. }) | None => None,
        }
    }

    /// How many of its points or triangles are shown, `count` of `unit`,
    /// each number written by `number`: `12 points`, or for a sample of a
    /// scan too big to hold, `showing 40M of 120M points` in the legend
    /// (`count::short`), `showing 40,000,000 of 120,000,000 points` on
    /// stdout (`count::full`).
    pub(crate) fn counted(&self, count: usize, unit: &str, number: fn(usize) -> String) -> String {
        let count = number(count);
        match self.cloud().and_then(|c| c.sampled_from) {
            Some(all) => format!("showing {count} of {} {unit}", number(all)),
            None => format!("{count} {unit}"),
        }
    }

    /// Its cloud as the scene takes it: the points and normals it keeps,
    /// lent, with `colors` and `fields`, which only the GPU takes; None if
    /// it has no cloud.
    pub(crate) fn points_in(&self, colors: Option<Vec<[u8; 3]>>, fields: Vec<Vec<f32>>) -> Option<PointsIn<'_>> {
        let Some(Geometry::Cloud { cloud, normals }) = &self.geometry else {
            return None;
        };
        Some(PointsIn {
            points: Cow::Borrowed(&cloud.points),
            colors,
            normals: Some(Cow::Borrowed(normals.as_slice())).filter(|n| !n.is_empty()),
            fields,
        })
    }
}

/// What stdout says of a file all in, one of `several` or alone, `skipped`
/// the STEP solids given up on: its size, its extent, its tint in `theme`
/// when that's what it shows at the start; None if it isn't shown.
fn done_line(e: &Entry, several: bool, theme: &Theme, skipped: usize) -> Option<String> {
    let State::Shown { caps, count, extent, .. } = &e.state else {
        return None;
    };
    let size = extent.max() - extent.min();
    // the tint, when it's what the points get at the start
    let tag = if caps.auto(several) == ColorMode::Tint {
        let [red, green, blue] = e.base_tint(theme);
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
        e.counted(*count, caps.unit(), count::full),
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
        LIGHT, MESH,
        load::{Purpose, load},
        test_support::{close, cloud, tmp},
    };
    use std::{path::Path, ptr};
    use tridi_formats::load_cloud;

    /// A document of files named as given, in that order.
    fn doc<const N: usize>(names: [&str; N]) -> (Document, [FileId; N]) {
        let mut d = Document::new();
        let ids = names.map(|n| d.add(n.to_owned(), format!("dir/{n}")));
        (d, ids)
    }

    fn caps(mesh: bool, rgb: bool) -> Caps {
        Caps {
            mesh,
            rgb,
            one_color: false,
            normals: false,
            fields: vec![],
        }
    }

    fn shown(caps: Caps, count: usize, max: [f32; 3]) -> State {
        State::Shown {
            caps,
            count,
            extent: AxisAlignedBoundingBox::new_with_positions(&[vec3(0.0, 0.0, 0.0), max.into()]),
            loading: false,
            skipped: 0,
        }
    }

    // the line a file all in prints, as `App::done` printed it before the document
    #[test]
    fn done_line_is_unchanged() {
        let (mut d, [a, b]) = doc(["a.pcd", "b.step"]);
        let theme = Theme {
            palette: [[0.12, 0.34, 0.56]; 6],
            ..LIGHT
        };
        d.get_mut(a).unwrap().state = shown(caps(false, false), 2, [1.0, 2.0, 3.0]);
        d.get_mut(b).unwrap().state = shown(caps(true, true), 12, [1.0; 3]);
        assert_eq!(
            done_line(d.get(a).unwrap(), true, &theme, 0).as_deref(),
            Some("a.pcd: 2 points, extent [1.000, 2.000, 3.000]  color [0.12, 0.34, 0.56]")
        );
        assert_eq!(
            done_line(d.get(b).unwrap(), true, &theme, 2).as_deref(),
            Some("b.step: 12 triangles, extent [1.000, 1.000, 1.000], 2 solids skipped")
        );
        // still loading: nothing to say
        let (d, [c]) = doc(["c.pcd"]);
        assert_eq!(done_line(d.get(c).unwrap(), false, &theme, 0), None);
        // a sample of a scan too big to hold says so
        let (mut d, [big]) = doc(["s.pcd"]);
        let entry = d.get_mut(big).unwrap();
        entry.state = shown(caps(false, true), 40_000_000, [1.0; 3]);
        let mut sample = Cloud::default();
        sample.sampled_from = Some(120_000_000);
        entry.geometry = Some(Geometry::Cloud {
            cloud: sample,
            normals: vec![],
        });
        assert_eq!(
            done_line(d.get(big).unwrap(), false, &theme, 0).as_deref(),
            Some("s.pcd: showing 40,000,000 of 120,000,000 points, extent [1.000, 1.000, 1.000]")
        );
        // the legend says it short
        let row = d.get(big).unwrap();
        assert_eq!(row.counted(40_000_000, "points", count::short), "showing 40M of 120M points");
    }

    /// A cloud of `count` points, its box from the origin to `max`, with
    /// one normal.
    fn piece(count: usize, max: [f32; 3]) -> Piece {
        let bb = AxisAlignedBoundingBox::new_with_positions(&[vec3(0.0, 0.0, 0.0), max.into()]);
        Piece {
            upload: Upload::Cloud {
                colors: None,
                fields: vec![],
            },
            caps: Caps {
                normals: true,
                ..caps(false, true)
            },
            count,
            extent: bb,
            placed: bb,
            geometry: Geometry::Cloud {
                cloud: cloud(vec![[0.0; 3], max]),
                normals: vec![[0.0, 0.0, 1.0]],
            },
        }
    }

    /// A model of nothing.
    fn no_parts() -> CpuModel {
        CpuModel {
            name: String::new(),
            geometries: vec![],
            materials: vec![],
        }
    }

    /// A STEP file's solid of `count` triangles in the same box, with one
    /// vertex and its normal.
    fn solid(count: usize, max: [f32; 3]) -> Piece {
        Piece {
            upload: Upload::Mesh(no_parts()),
            caps: caps(true, true),
            geometry: Geometry::Mesh {
                vertices: vec![max],
                normals: vec![[0.0, 0.0, 1.0]],
            },
            ..piece(count, max)
        }
    }

    /// A shown file's count, the max corner of its box and whether it's
    /// still loading.
    fn counted(e: &Entry) -> Option<(usize, Vec3, bool)> {
        match &e.state {
            State::Shown {
                count, extent, loading, ..
            } => Some((*count, extent.max(), *loading)),
            State::Loading | State::Failed => None,
        }
    }

    // a file's pieces: the first shows it, still loading; the next grow its
    // count, its boxes and its normal lines. A cloud comes in one
    #[test]
    fn pieces_grow_the_file() {
        let (mut d, [a, b, scan]) = doc(["a.step", "b.pcd", "scan.pcd"]);
        let upload = d.piece(scan, piece(2, [1.0; 3]));
        assert!(matches!(upload, Upload::Cloud { .. }));
        let points = d.get(scan).unwrap().points_in(None, vec![]).map(|p| p.points.len());
        assert_eq!(points, Some(2), "the scene gets the piece, from the document");
        assert!(matches!(d.piece(a, solid(2, [1.0; 3])), Upload::Mesh(_)));
        let e = d.get(a).unwrap();
        assert!(e.in_scene);
        assert_eq!(counted(e), Some((2, vec3(1.0, 1.0, 1.0), true)));
        d.piece(a, solid(3, [2.0, 1.0, 1.0]));
        let e = d.get(a).unwrap();
        assert_eq!(counted(e), Some((5, vec3(2.0, 1.0, 1.0), true)));
        let kept = match &e.geometry {
            Some(Geometry::Mesh { vertices, normals }) => (vertices.len(), normals.len()),
            Some(Geometry::Cloud { .. }) | None => (0, 0),
        };
        assert_eq!((e.placed.max(), kept.0, kept.1), (vec3(2.0, 1.0, 1.0), 2, 2));
        // the other file isn't touched, and the document's box holds both pieces
        assert!(matches!(d.get(b).unwrap().state, State::Loading));
        assert_eq!(d.bounds().max(), vec3(2.0, 1.0, 1.0));
    }

    // a file all in: its line for stdout, the STEP solids given up on in it;
    // the window waits for every file, failed ones too
    #[test]
    fn finish_tells_its_line() {
        let (mut d, [a, b]) = doc(["a.pcd", "b.pcd"]);
        d.piece(a, piece(2, [1.0, 2.0, 3.0]));
        let line = "a.pcd: 2 points, extent [1.000, 2.000, 3.000], 1 solids skipped";
        assert!(matches!(d.finish(a, Ok(1), &LIGHT), Some(Finished::Shown(l)) if l == line));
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
        assert!(d.finish(b, Ok(0), &LIGHT).is_none());
        assert!(d.all_in());
    }

    // a file that fails: its name and why, the pieces it sent kept
    #[test]
    fn finish_reports_a_failure() {
        let (mut d, [a]) = doc(["a.step"]);
        d.piece(a, piece(2, [1.0; 3]));
        let failed = d.finish(a, Err(LoadError::NoMesh), &LIGHT);
        assert!(matches!(failed, Some(Finished::Failed(name, LoadError::NoMesh)) if name == "a.step"));
        let e = d.get(a).unwrap();
        assert!(matches!(e.state, State::Failed));
        assert!(e.in_scene && !e.placed.is_empty(), "its solids stay");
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
        (f.in_scene, f.state) = (true, shown(caps(false, false), 1, [1.0; 3]));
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
            if let Upload::Mesh(m) = Piece::read(item).upload {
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
        let kept = match &Piece::read(item).geometry {
            Geometry::Cloud { cloud, .. } => cloud.points.as_ptr(),
            Geometry::Mesh { .. } => ptr::null(),
        };
        assert_eq!(kept, at);
    }

    // what a file can show, and today's rule as its auto
    #[test]
    fn caps_of_a_cloud() {
        let r = Piece::read(item(None, &["nx", "intensity", "ny", "nz", "curvature"]));
        let c = &r.caps;
        assert!(!c.mesh && !c.rgb && c.normals);
        // N's: a normal per point, kept beside the points picking uses
        assert!(matches!(&r.geometry, Geometry::Cloud { normals, .. } if normals.len() == 2));
        assert_eq!(c.fields, ["intensity", "curvature"]);
        assert_eq!(c.auto(false), ColorMode::Height);
        // several files: a tint, unless its own colors say something
        assert_eq!(Piece::read(item(None, &[])).caps.auto(true), ColorMode::Tint);
        let grey = Some(vec![[128; 3]; 2]);
        let r = Piece::read(item(grey.clone(), &[]));
        assert!(r.caps.rgb);
        assert_eq!(r.caps.auto(true), ColorMode::Tint);
        assert_eq!(Piece::read(item(grey, &[])).caps.auto(false), ColorMode::Rgb);
        let two = Some(vec![[128; 3], [26; 3]]);
        assert_eq!(Piece::read(item(two, &[])).caps.auto(true), ColorMode::Rgb);
    }

    // what auto is of the same file alone and among several: one grey for
    // every point says nothing next to others
    #[test]
    fn auto_follows_the_file_count() {
        let three = |colors: Option<Vec<[u8; 3]>>| {
            let mut c = cloud(vec![[0.0; 3], [1.0; 3], [2.0; 3]]);
            c.colors = colors;
            Item::Cloud(c, vec![])
        };
        let mesh = || Item::Mesh(no_parts());
        let auto = |item: Item, several: bool| Piece::read(item).caps.auto(several);
        let grey = || three(Some(vec![[128; 3]; 3]));
        assert_eq!((auto(grey(), false), auto(grey(), true)), (ColorMode::Rgb, ColorMode::Tint));
        // the last point's color alone is enough to tell
        let two = || three(Some(vec![[128; 3], [128; 3], [26; 3]]));
        assert_eq!((auto(two(), false), auto(two(), true)), (ColorMode::Rgb, ColorMode::Rgb));
        assert_eq!(
            (auto(three(None), false), auto(three(None), true)),
            (ColorMode::Height, ColorMode::Tint)
        );
        assert_eq!((auto(mesh(), false), auto(mesh(), true)), (ColorMode::Rgb, ColorMode::Rgb));
    }

    /// The colors a cloud's piece leaves to the GPU.
    fn uploaded(p: Piece) -> Vec<[u8; 3]> {
        match p.upload {
            Upload::Cloud { colors, .. } => colors.unwrap_or_default(),
            Upload::Mesh(_) => vec![],
        }
    }

    // 4. colors already present -> untouched, even among several files
    //    (fixtures written by Open3D: rgb as U4, one ascii and one binary_compressed)
    #[test]
    fn own_colors_untouched() {
        for f in ["rgb_ascii.pcd", "rgb_compressed.pcd"] {
            let c = load_cloud(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/data").join(f)).unwrap();
            assert_eq!(c.points.len(), 40, "{f}");
            assert!(
                close(c.points[1], [0.5, -1.0, 0.1]) && close(c.points[39], [19.5, -39.0, 152.1]),
                "{f}"
            );
            let p = Piece::read(Item::Cloud(c, vec![]));
            assert_eq!(p.caps.auto(true), ColorMode::Rgb, "{f}");
            let col = uploaded(p);
            // 0.2 of 255 is 51
            assert_eq!((col[0], col[39]), ([0, 255, 51], [255, 0, 51]), "{f}");
        }
    }

    // 4b. one color for every point (the scan pipeline's grey rgb): kept
    //     with one file, a tint with several
    #[test]
    fn single_color_tinted_only_with_several_files() {
        let read = |name: &str, data: &[u8]| Piece::read(Item::Cloud(load_cloud(&tmp(name, data)).unwrap(), vec![]));
        let grey = read("grey.xyzrgb", b"0 0 0 0.5 0.5 0.5\n0 0 1 0.5 0.5 0.5\n");
        assert_eq!((grey.caps.auto(false), grey.caps.auto(true)), (ColorMode::Rgb, ColorMode::Tint));
        // on the GPU either way: C can still show them
        assert_eq!(uploaded(grey), [[128; 3]; 2]);
        let two = read("two.xyzrgb", b"0 0 0 0.5 0.5 0.5\n0 0 1 0.1 0.5 0.5\n");
        assert_eq!(two.caps.auto(true), ColorMode::Rgb);
        assert_eq!(uploaded(two)[1], [26, 128, 128]);
    }

    // today's rule: own colors, else a tint among several files, else the height ramp
    #[test]
    fn auto_is_todays_rule() {
        assert_eq!(caps(false, true).auto(true), ColorMode::Rgb);
        assert_eq!(caps(false, true).auto(false), ColorMode::Rgb);
        assert_eq!(caps(false, false).auto(true), ColorMode::Tint);
        assert_eq!(caps(false, false).auto(false), ColorMode::Height);
    }
}

// }}}
