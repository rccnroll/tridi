//! The files a window shows, in legend order, each by an id that stays its
//! own however the others come and go, and the points picked on them.

// ========================================== Imports ========================================== {{{

use three_d::{AxisAlignedBoundingBox, Mat4, SquareMatrix};

use super::load::State;
use crate::{
    Cloud, FileId,
    display::{ColorMode, Overrides},
    pick::Pick,
};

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
    /// its pieces' box as the scene places them, grown by each: what the
    /// view frames, kept if it fails later
    pub(crate) bounds: AxisAlignedBoundingBox,
    /// its points, if it's a cloud and shown: what Shift + click picks from
    pub(crate) cloud: Option<Cloud>,
    /// its normals for N: a mesh's vertices and their normals, its pieces'
    /// appended as they come; a cloud's normals alone, one per point of `cloud`
    pub(crate) normals: VertexNormals,
    /// its own settings: a display key with the mouse on its legend row
    /// sets them, a right click on the row clears them
    pub(crate) overrides: Overrides,
    /// its tint's place in the theme's palette: the order it came in, so
    /// a file taken out recolors no other
    pub(crate) slot: usize,
    /// where it's placed in the scene: the identity for now
    pub(crate) transform: Mat4,
}

/// The files of a window, in legend order, and the points picked on them.
pub(crate) struct Document {
    entries: Vec<Entry>,
    /// the points picked, in order: Shift + right click takes the last off
    pub(crate) picks: Vec<Pick>,
    /// the next file's id: one more than the last, never one taken out
    next_id: u32,
    /// the next file's tint slot: how many files came in so far
    next_slot: usize,
}

impl Document {
    /// No files, no picks.
    pub(crate) fn new() -> Self {
        Self {
            entries: vec![],
            picks: vec![],
            next_id: 0,
            next_slot: 0,
        }
    }

    /// A file at the legend's end, loading, with a new id and the next tint slot.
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
            slot: self.next_slot,
            transform: Mat4::identity(),
        });
        self.next_id += 1;
        self.next_slot += 1;
        id
    }

    /// The file `id` taken out, if it's there; the others keep their ids and slots.
    #[cfg_attr(not(test), expect(dead_code, reason = "live updates call it"))]
    pub(crate) fn remove(&mut self, id: FileId) -> Option<Entry> {
        let at = self.position(id)?;
        Some(self.entries.remove(at))
    }

    pub(crate) fn get(&self, id: FileId) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    pub(crate) fn get_mut(&mut self, id: FileId) -> Option<&mut Entry> {
        self.entries.iter_mut().find(|e| e.id == id)
    }

    /// The file's place in the legend.
    pub(crate) fn position(&self, id: FileId) -> Option<usize> {
        self.entries.iter().position(|e| e.id == id)
    }

    pub(crate) fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub(crate) fn entries_mut(&mut self) -> &mut [Entry] {
        &mut self.entries
    }

    /// The box of every file with a piece in, each where it's placed: a
    /// hidden one too, and one that failed after some solids, so turning a
    /// file off moves neither the framing nor the triad nor the grid.
    pub(crate) fn bounds(&self) -> AxisAlignedBoundingBox {
        let mut bb = AxisAlignedBoundingBox::EMPTY;
        for e in &self.entries {
            let mut b = e.bounds;
            if e.transform != Mat4::identity() {
                b.transform(e.transform);
            }
            bb.expand_with_aabb(b);
        }
        bb
    }
}

/// What stdout says of a file all in, `skipped` the STEP solids given up
/// on: its size, its extent, its tint when that's what it shows at the
/// start; None if it isn't shown.
pub(crate) fn done_line(e: &Entry, skipped: usize) -> Option<String> {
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
        format!(", {skipped} solids skipped")
    } else {
        String::new()
    };
    Some(format!(
        "{}: {count} {unit}, extent [{:.3}, {:.3}, {:.3}]{tag}{skip}",
        e.name, size.x, size.y, size.z
    ))
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::Caps;
    use three_d::{AxisAlignedBoundingBox, vec3};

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
    }

    #[test]
    fn ids_are_never_reused() {
        let (mut d, ids) = doc(["a", "b", "c"]);
        let [_, b, _] = ids;
        assert!(d.remove(b).is_some(), "b was there");
        let new = d.add("d".to_owned(), "d".to_owned());
        assert!(!ids.contains(&new), "{new:?} in {ids:?}");
        // a new file is placed nowhere special
        assert_eq!(d.get(new).unwrap().transform, Mat4::identity());
    }

    #[test]
    fn remove_keeps_the_others() {
        let (mut d, [a, b, c]) = doc(["a", "b", "c"]);
        assert_eq!(d.remove(b).map(|e| e.name), Some("b".to_owned()));
        assert_eq!(d.get(c).unwrap().name, "c");
        assert_eq!((d.position(a), d.position(c), d.position(b)), (Some(0), Some(1), None));
        assert!(d.remove(b).is_none(), "gone already");
        let names: Vec<&str> = d.entries().iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["a", "c"]);
    }

    #[test]
    fn tint_slots_follow_insertion() {
        let (mut d, [a, b, c]) = doc(["a", "b", "c"]);
        let slot = |d: &Document, id| d.get(id).map(|e| e.slot);
        assert_eq!((slot(&d, a), slot(&d, b), slot(&d, c)), (Some(0), Some(1), Some(2)));
        d.remove(b);
        let new = d.add("d".to_owned(), "d".to_owned());
        assert_eq!((slot(&d, c), slot(&d, new)), (Some(2), Some(3)));
    }
}

// }}}
