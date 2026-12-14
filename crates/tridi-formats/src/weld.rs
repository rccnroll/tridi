//! A mesh too big for a thumbnail, welded onto a grid as it streams by.
//!
//! An even sample of a mesh's triangles doesn't draw the mesh: at a
//! thumbnail's scale each triangle covers a fraction of a pixel, and a
//! pixel is drawn only where a kept one covers its center, so keeping a
//! fifth of them leaves four pixels in five showing what lies behind.
//! Welding keeps the surface whole: past the budget every vertex moves to
//! the first one read in its cell of a grid, and a triangle whose corners
//! land in three cells is kept once; the rest collapse to nothing. A grid
//! finer than the thumbnail's pixels draws the same picture.
//!
//! Under the budget nothing is welded: the mesh is the file's. Past it the
//! grid has the budget's square root of cells along each axis of the box
//! read so far (a million triangles: a thousand), and its cells grow with
//! the box, or by √2, each time the welded mesh outgrows the budget again:
//! it ends at about a quarter to all of the budget. What a
//! read holds is the welded mesh, whatever the file, and for an indexed
//! mesh (whose faces name vertices read earlier) 4 bytes per vertex: where
//! each went.

// ========================================== Imports ========================================== {{{

use std::{
    collections::{HashMap, HashSet},
    f32::consts::SQRT_2,
    mem,
};

// }}}

// ========================================= Constants ========================================= {{{

/// How much thinner than the widest an axis's cells may be: a part 1/64 as
/// thick as it is long keeps its thickness, a sheet's float noise is flat.
const THIN: f32 = 64.0;

// }}}

// ========================================== Welded =========================================== {{{

/// A mesh read through a [`Weld`]: its vertices, each with an attribute `A`
/// (a color, say; `()` costs nothing), and its triangles, each with a tag
/// `T` (a material).
// for tridi's own mesh readers; not part of the semver promise
#[doc(hidden)]
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Welded<A, T> {
    pub positions: Vec<[f32; 3]>,
    pub attrs: Vec<A>,
    pub faces: Vec<[u32; 3]>,
    pub tags: Vec<T>,
    /// The triangles the file has, when they were welded.
    pub sampled_from: Option<usize>,
}

// }}}

// =========================================== Weld ============================================ {{{

/// A mesh as it is read: every vertex and triangle offered, kept whole under
/// `budget` triangles (or vertices), welded past it.
// for tridi's own mesh readers; not part of the semver promise
#[doc(hidden)]
#[derive(Debug, Clone)]
pub struct Weld<A = (), T = ()> {
    budget: Option<usize>,
    mesh: Welded<A, T>,
    /// Once welding began: the grid's origin and its cells' sides, one per
    /// axis (a long thin part keeps its width).
    grid: Option<([f32; 3], [f32; 3])>,
    cells: HashMap<[i64; 3], u32>,
    /// Once welding began, where each vertex offered by `vertex` went.
    moved: Vec<u32>,
    kept: HashSet<[u32; 3]>,
    /// How many times the grid's cells were made √2 times wider.
    level: u32,
    vertices: usize,
    triangles: usize,
    lo: [f32; 3],
    hi: [f32; 3],
}

impl<A: Clone + Default, T: Copy> Weld<A, T> {
    /// Nothing welded when `budget` is None.
    #[must_use]
    pub fn new(budget: Option<usize>) -> Self {
        Self {
            budget,
            mesh: empty(),
            grid: None,
            cells: HashMap::new(),
            moved: vec![],
            kept: HashSet::new(),
            level: 0,
            vertices: 0,
            triangles: 0,
            lo: [f32::INFINITY; 3],
            hi: [f32::NEG_INFINITY; 3],
        }
    }

    /// Offers the next vertex: the faces name it by its number, from 0.
    pub fn vertex(&mut self, p: [f32; 3], attr: A) {
        self.vertices += 1;
        self.extend(p);
        if self.grid.is_some() {
            let at = self.at(p, attr);
            self.moved.push(at);
        } else {
            self.mesh.positions.push(p);
            self.mesh.attrs.push(attr);
        }
        self.check();
    }

    /// Offers a polygon of vertices offered before, fan-triangulated:
    /// `[a, b, c, d]` is `a b c`, `a c d`. An error if it names one that
    /// wasn't (a whole read leaves that to its caller, who knows the count).
    pub fn polygon(&mut self, idx: &[u32], tag: T) -> Result<(), &'static str> {
        let Some((&first, rest)) = idx.split_first() else {
            return Ok(());
        };
        for w in rest.windows(2) {
            if let [b, c] = *w {
                self.triangle([first, b, c], tag)?;
            }
        }
        Ok(())
    }

    /// Offers one triangle of vertices offered before.
    pub fn triangle(&mut self, t: [u32; 3], tag: T) -> Result<(), &'static str> {
        let offered = |i: u32| usize::try_from(i).is_ok_and(|i| i < self.vertices);
        if self.budget.is_some() && !t.iter().all(|&i| offered(i)) {
            return Err("a face naming a vertex not read yet");
        }
        self.triangles += 1;
        let t = if self.grid.is_some() {
            t.map(|i| usize::try_from(i).ok().and_then(|i| self.moved.get(i)).copied().unwrap_or(0))
        } else {
            t
        };
        self.keep(t, tag);
        self.check();
        Ok(())
    }

    /// Offers a triangle by its corners (a soup, as STL): no vertex numbers.
    pub fn corners(&mut self, corners: [[f32; 3]; 3], tag: T) {
        self.triangles += 1;
        for p in corners {
            self.extend(p);
        }
        let t = if self.grid.is_some() {
            corners.map(|p| self.at(p, A::default()))
        } else {
            corners.map(|p| {
                self.mesh.positions.push(p);
                self.mesh.attrs.push(A::default());
                u32::try_from(self.mesh.positions.len() - 1).unwrap_or(u32::MAX)
            })
        };
        self.keep(t, tag);
        self.check();
    }

    /// The mesh read.
    #[must_use]
    pub fn finish(self) -> Welded<A, T> {
        let mut mesh = self.mesh;
        mesh.sampled_from = self.grid.map(|_| self.triangles);
        mesh
    }

    fn extend(&mut self, p: [f32; 3]) {
        for ((lo, hi), v) in self.lo.iter_mut().zip(&mut self.hi).zip(p) {
            (*lo, *hi) = (lo.min(v), hi.max(v));
        }
    }

    /// The kept vertex of `p`'s cell, `p` itself if it is the first there.
    fn at(&mut self, p: [f32; 3], attr: A) -> u32 {
        let (origin, side) = self.grid.unwrap_or(([0.0; 3], [1.0; 3]));
        let mesh = &mut self.mesh;
        *self.cells.entry(cell(p, origin, side)).or_insert_with(|| {
            mesh.positions.push(p);
            mesh.attrs.push(attr);
            u32::try_from(mesh.positions.len() - 1).unwrap_or(u32::MAX)
        })
    }

    /// Keeps a triangle: welded, only if its corners are three and it isn't
    /// kept already.
    fn keep(&mut self, t: [u32; 3], tag: T) {
        if self.grid.is_some() {
            let [a, b, c] = t;
            if a == b || b == c || a == c || !self.kept.insert(rotated(t)) {
                return;
            }
        }
        self.mesh.faces.push(t);
        self.mesh.tags.push(tag);
    }

    /// Welds onto a coarser grid while the mesh is over the budget, leaving
    /// it under half of it: room to grow before the next. A grid of one
    /// cell a side is the coarsest: a budget under what it keeps (the box's
    /// corners, 27 vertices at most) stops there.
    fn check(&mut self) {
        let Some(budget) = self.budget else { return };
        let over = |m: &Welded<A, T>, most: usize| m.faces.len() > most || m.positions.len() > most;
        if !over(&self.mesh, budget) {
            return;
        }
        while over(&self.mesh, budget.div_euclid(2)) {
            // the box read so far, on the grid of this level; the next level
            // when that is no coarser than the grid in use
            let mut side = self.sides(budget);
            if let Some((_, old)) = self.grid {
                if side.iter().zip(&old).all(|(new, old)| new <= old) {
                    if self.cells(budget) <= 1.0 {
                        break;
                    }
                    self.level += 1;
                    side = self.sides(budget);
                }
                for (new, old) in side.iter_mut().zip(old) {
                    *new = new.max(old);
                }
            }
            self.weld(side);
        }
    }

    /// How many cells along an axis: `budget`'s square root, divided by √2
    /// at each level. A surface's triangles halve from one level to the
    /// next, so the mesh lands within a factor of two of where `check` aims;
    /// halving the cells quartered them, and a noisy scan, whose folds go as
    /// its cells grow past the noise, fell from over the budget to a sixth.
    fn cells(&self, budget: usize) -> f32 {
        wide_f32(budget.isqrt()) / SQRT_2.powi(i32::try_from(self.level).unwrap_or(i32::MAX))
    }

    /// The cells' sides on the box read so far: `cells` of them along each
    /// axis.
    fn sides(&self, budget: usize) -> [f32; 3] {
        let cells = self.cells(budget);
        let extent = [0, 1, 2].map(|k| self.hi.get(k).zip(self.lo.get(k)).map_or(0.0, |(hi, lo)| hi - lo));
        // an axis with next to nothing on it (a flat part's noise) gets
        // cells as wide as 1/THIN of the widest's
        let least = extent.iter().fold(0.0, |m: f32, &e| m.max(e)) / THIN;
        extent.map(|e| (e.max(least) / cells.max(1.0)).max(f32::MIN_POSITIVE))
    }

    /// Moves every vertex kept to the first of its cell on a grid of `side`.
    fn weld(&mut self, side: [f32; 3]) {
        let origin = self.grid.map_or(self.lo, |(origin, _)| origin);
        let first = self.grid.is_none();
        self.grid = Some((origin, side));
        let old = mem::replace(&mut self.mesh, empty());
        self.cells.clear();
        self.kept.clear();
        let to: Vec<u32> = old.positions.iter().zip(old.attrs).map(|(&p, a)| self.at(p, a)).collect();
        let moved = |i: u32| usize::try_from(i).ok().and_then(|i| to.get(i)).copied().unwrap_or(0);
        for (t, tag) in old.faces.into_iter().zip(old.tags) {
            self.keep(t.map(moved), tag);
        }
        // the vertices read so far were the kept ones, in order
        if first {
            self.moved = to;
        } else {
            for m in &mut self.moved {
                *m = moved(*m);
            }
        }
    }
}

fn empty<A, T>() -> Welded<A, T> {
    Welded {
        positions: vec![],
        attrs: vec![],
        faces: vec![],
        tags: vec![],
        sampled_from: None,
    }
}

/// A triangle turned to start at its least vertex: one key for its three
/// rotations, its facing kept.
fn rotated([a, b, c]: [u32; 3]) -> [u32; 3] {
    if a <= b && a <= c {
        [a, b, c]
    } else if b <= c {
        [b, c, a]
    } else {
        [c, a, b]
    }
}

/// The cell of a grid of `side` from `origin` that holds `p`.
fn cell(p: [f32; 3], origin: [f32; 3], side: [f32; 3]) -> [i64; 3] {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "a cell's number: floored, and saturating past i64"
    )]
    let index = |k: usize| ((p.get(k).unwrap_or(&0.0) - origin.get(k).unwrap_or(&0.0)) / side.get(k).unwrap_or(&1.0)).floor() as i64;
    [index(0), index(1), index(2)]
}

fn wide_f32(n: usize) -> f32 {
    u16::try_from(n).map_or(f32::from(u16::MAX), f32::from)
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        f32::consts::{PI, TAU},
        sync::mpsc,
        thread,
        time::Duration,
    };

    /// A `k` x `k` grid of unit squares, two triangles each, as vertices
    /// and faces offered to `w`.
    fn sheet(w: &mut Weld, k: u16) {
        for y in 0..=k {
            for x in 0..=k {
                w.vertex([f32::from(x), f32::from(y), 0.0], ());
            }
        }
        let at = |x: u16, y: u16| u32::from(y) * (u32::from(k) + 1) + u32::from(x);
        for y in 0..k {
            for x in 0..k {
                w.triangle([at(x, y), at(x + 1, y), at(x + 1, y + 1)], ()).unwrap();
                w.triangle([at(x, y), at(x + 1, y + 1), at(x, y + 1)], ()).unwrap();
            }
        }
    }

    /// The area the triangles of `m` cover, facing +z.
    fn area(mesh: &Welded<(), ()>) -> f32 {
        let at = |i: u32| mesh.positions[usize::try_from(i).unwrap()];
        mesh.faces
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(at);
                ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])) / 2.0
            })
            .sum()
    }

    // under the budget a mesh is the file's
    #[test]
    fn a_mesh_under_the_budget_is_whole() {
        let mut w = Weld::new(Some(1000));
        sheet(&mut w, 10);
        let m = w.finish();
        assert_eq!((m.positions.len(), m.faces.len(), m.sampled_from), (121, 200, None));
    }

    // past it, the surface stays whole: what it covers is the same, every
    // triangle facing as it did, in what the budget holds
    #[test]
    fn a_welded_mesh_covers_what_the_mesh_covers() {
        let mut w = Weld::new(Some(2000));
        sheet(&mut w, 300);
        let m = w.finish();
        assert!(m.faces.len() <= 2000 && m.positions.len() <= 2000, "{} faces", m.faces.len());
        assert_eq!(m.sampled_from, Some(180_000));
        let covered = area(&m);
        // the last row and column of cells may stop short of the edge
        assert!(covered > 300.0 * 300.0 * 0.85 && covered <= 300.0 * 300.0, "{covered}");
    }

    // a soup welds the same way: its corners meet in cells
    #[test]
    fn a_soup_welds_into_a_surface() {
        let mut w: Weld = Weld::new(Some(500));
        for x in 0..200_u16 {
            for y in 0..200_u16 {
                let (x, y) = (f32::from(x), f32::from(y));
                w.corners([[x, y, 0.0], [x + 1.0, y, 0.0], [x + 1.0, y + 1.0, 0.0]], ());
                w.corners([[x, y, 0.0], [x + 1.0, y + 1.0, 0.0], [x, y + 1.0, 0.0]], ());
            }
        }
        let m = w.finish();
        assert!(m.faces.len() <= 500 && !m.faces.is_empty());
        assert!(area(&m) > 200.0 * 200.0 * 0.8);
    }

    // a mesh lands near its budget, not far under it, where a coarser grid
    // folds a noisy surface's triangles away faster than its cells: a
    // scan-like blob of 180k triangles, welded to between a quarter of the
    // budget and all of it
    #[test]
    fn a_noisy_scan_lands_near_the_budget() {
        let (nu, nv) = (300_u16, 300_u16);
        // a fixed noise (an LCG), up to 3/4 of a triangle's side
        let mut seed = 1_u64;
        let mut noise = || {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            f32::from(u16::try_from(seed >> 48).unwrap()) / f32::from(u16::MAX) - 0.5
        };
        let mut points = vec![];
        for u in 0..nu {
            for v in 0..nv {
                let (u, v) = (
                    f32::from(u) / f32::from(nu) * TAU,
                    0.02 + f32::from(v) / f32::from(nv - 1) * (PI - 0.04),
                );
                let radius = 100.0 * (1.0 + 0.15 * (3.0 * u).sin() * (2.0 * v).sin()) + 3.0 * noise();
                points.push([radius * v.sin() * u.cos(), radius * v.sin() * u.sin(), 1.3 * radius * v.cos()]);
            }
        }
        let at = |u: u16, v: u16| points[usize::from(u % nu) * usize::from(nv) + usize::from(v)];
        for budget in [30_000_usize, 40_000, 50_000, 60_000] {
            let mut weld: Weld = Weld::new(Some(budget));
            // as a scanner writes them: one half of each quad, then the other
            for half in 0..2 {
                for u in 0..nu {
                    for v in 0..nv - 1 {
                        let (here, next, across, up) = (at(u, v), at(u + 1, v), at(u + 1, v + 1), at(u, v + 1));
                        weld.corners(if half == 0 { [here, across, next] } else { [here, up, across] }, ());
                    }
                }
            }
            let kept = weld.finish().faces.len();
            assert!((budget.div_euclid(4)..=budget).contains(&kept), "{kept} triangles of {budget}");
        }
    }

    // a long thin strip, welded, is still there: each axis has its cells
    #[test]
    fn a_thin_strip_is_welded_not_lost() {
        let mut w: Weld = Weld::new(Some(50));
        for x in 0..50_u16 {
            let x = f32::from(x);
            w.corners([[x, 0.0, 0.0], [x + 1.0, 0.0, 0.0], [x + 1.0, 1.0, 0.0]], ());
        }
        let m = w.finish();
        assert!(!m.faces.is_empty() && m.faces.len() <= 50, "{} faces", m.faces.len());
    }

    // a budget under what one cell a side keeps (a few vertices: the box's
    // corners) ends at that grid, it doesn't weld forever (found by the
    // fuzzer: a budget of 1 hung)
    #[test]
    fn a_tiny_budget_ends() {
        for budget in [0, 1, 2, 5] {
            let (tx, rx) = mpsc::channel();
            thread::spawn(move || {
                let mut w = Weld::new(Some(budget));
                sheet(&mut w, 10);
                tx.send(w.finish()).unwrap();
            });
            let m = rx.recv_timeout(Duration::from_secs(10));
            assert!(m.is_ok_and(|m| m.positions.len() <= 27), "budget {budget}: no end");
        }
    }

    // a welded read can't take a face before its vertices
    #[test]
    fn a_face_before_its_vertices_is_an_error() {
        let mut w: Weld = Weld::new(Some(10));
        assert!(w.triangle([0, 1, 2], ()).is_err());
        let mut whole: Weld = Weld::new(None);
        whole.triangle([0, 1, 2], ()).unwrap();
    }
}

// }}}
