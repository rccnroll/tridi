//! N: the normals as short lines on screen, at most one per screen cell so
//! they never cover the cloud, the ones facing away from the eye flagged.

// ========================================== Imports ========================================== {{{

use std::hash::{DefaultHasher, Hash, Hasher};
use three_d::{InnerSpace, Mat4, Vec3, Vec4};

use crate::pick::{ndc, to_px};

// }}}

// ========================================= Constants ========================================= {{{

/// A screen cell's side, logical px: at most one line per cell.
pub(crate) const CELL: f32 = 20.0;

/// A line's length, logical px.
pub(crate) const LENGTH: f32 = 15.0;

// }}}

// ========================================== Lines ============================================ {{{

/// A normal on screen, logical px from the top left: from its point along
/// its normal; `away` when the normal faces away from the eye.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Line {
    pub from: (f32, f32),
    pub to: (f32, f32),
    pub file: usize,
    pub away: bool,
}

/// The lines of the last frame, kept until the camera, the window or the
/// files with normals on change.
/// A file's normals for `NormalLines::lines`: its place on the command
/// line, its points, and their normals, one per point.
pub(crate) type FileNormals<'a> = (usize, &'a [[f32; 3]], &'a [[f32; 3]]);

#[derive(Default)]
pub(crate) struct NormalLines {
    key: Option<u64>,
    lines: Vec<Line>,
    computed: usize,
}

impl NormalLines {
    /// The lines to draw: per CELL (20 logical px) the point nearest the eye among the files with normals on,
    /// its normal as a LENGTH (15 logical px) line on screen; away when the normal points away from the eye.
    /// Recomputed only when `key` (camera matrix, window size, which files are on) changes.
    ///
    /// The length is that of a normal across the line of sight: one tilted
    /// toward or away from the eye is foreshortened, as it is in 3D, so a
    /// normal pointing straight at the eye is a dot, not a line in whatever
    /// direction perspective gives it. `files` is each file's place on the
    /// command line, its points and their normals, one per point.
    pub(crate) fn lines(&mut self, key: u64, files: &[FileNormals], mvp: Mat4, eye: Vec3, size: (f32, f32)) -> &[Line] {
        if self.key != Some(key) {
            self.key = Some(key);
            self.lines = compute(files, mvp, eye, size);
            self.computed += 1;
        }
        &self.lines
    }

    /// How many times it recomputed.
    #[cfg(test)]
    pub(crate) fn computed(&self) -> usize {
        self.computed
    }
}

/// What the lines depend on, hashed: the camera matrix, the window's size,
/// and each file with normals on (its place, its points so far: a STEP
/// file's next solid adds some).
pub(crate) fn key(mvp: Mat4, size: (f32, f32), files: impl Iterator<Item = (usize, usize)>) -> u64 {
    let mut h = DefaultHasher::new();
    let m: &[f32; 16] = mvp.as_ref();
    for v in m.iter().chain([&size.0, &size.1]) {
        v.to_bits().hash(&mut h);
    }
    for f in files {
        f.hash(&mut h);
    }
    h.finish()
}

/// One pass over the points: each cell keeps its point nearest the eye
/// (file, point, depth), then each winner becomes a line.
fn compute(files: &[FileNormals], mvp: Mat4, eye: Vec3, size: (f32, f32)) -> Vec<Line> {
    let (cols, rows) = (cells(size.0), cells(size.1));
    let mut best: Vec<Option<(f32, usize, usize)>> = vec![None; cols * rows];
    for (slot, (_, points, normals)) in files.iter().enumerate() {
        for (k, p) in points.iter().enumerate().take(normals.len()) {
            let Some(n) = ndc(Vec3::from(*p), mvp) else { continue };
            let (x, y) = to_px(n, size);
            let cell = cell(y, rows) * cols + cell(x, cols);
            if let Some(b) = best.get_mut(cell)
                && b.is_none_or(|(z, ..)| n.z < z)
            {
                *b = Some((n.z, slot, k));
            }
        }
    }
    best.into_iter()
        .flatten()
        .filter_map(|(_, slot, k)| {
            let (file, points, normals) = files.get(slot)?;
            line(*file, Vec3::from(*points.get(k)?), Vec3::from(*normals.get(k)?), mvp, eye, size)
        })
        .collect()
}

/// Point `at`'s normal on screen, None if the normal has no direction.
fn line(file: usize, at: Vec3, normal: Vec3, mvp: Mat4, eye: Vec3, size: (f32, f32)) -> Option<Line> {
    let (normal, ray) = (unit(normal)?, unit(eye - at)?);
    let from = to_px(ndc(at, mvp)?, size);
    // where a step along the normal moves the point on screen: the
    // derivative of the projection, exact, whatever the scale of the scene
    let (clip, step) = (mvp * at.extend(1.0), mvp * normal.extend(0.0));
    let ndc_step: Vec4 = (step * clip.w - clip * step.w) / (clip.w * clip.w);
    let (dx, dy) = (ndc_step.x * size.0 / 2.0, -ndc_step.y * size.1 / 2.0);
    let cos: f32 = normal.dot(ray);
    let across = (1.0 - cos * cos).max(0.0).sqrt();
    let on_screen = dx.hypot(dy);
    let scale = if on_screen > f32::EPSILON {
        LENGTH * across / on_screen
    } else {
        0.0
    };
    Some(Line {
        from,
        to: (from.0 + dx * scale, from.1 + dy * scale),
        file,
        away: cos < 0.0,
    })
}

/// `v` a unit long, None if it has no direction.
fn unit(v: Vec3) -> Option<Vec3> {
    let m = v.magnitude();
    (m > 0.0 && m.is_finite()).then(|| v / m)
}

/// How many cells `px` logical px make, at least one.
fn cells(px: f32) -> usize {
    cell(px, usize::MAX).saturating_add(1)
}

/// The cell `px` falls in, the last of `count` at most.
fn cell(px: f32, count: usize) -> usize {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a window's pixels over the cell's: small, and a negative or NaN one is 0"
    )]
    let c = (px / CELL) as usize;
    c.min(count.saturating_sub(1))
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use three_d::{Camera, Viewport, Zero, degrees, vec3};

    /// Looking down -Z at the origin from z = `d`, a `size` window: the
    /// camera matrix, the eye, and a world unit's size in px at the origin.
    fn cam(d: f32, size: (u32, u32)) -> (Mat4, Vec3, f32) {
        let eye = vec3(0.0, 0.0, d);
        let cam = Camera::new_perspective(
            Viewport::new_at_origo(size.0, size.1),
            eye,
            Vec3::zero(),
            Vec3::unit_y(),
            degrees(crate::FOV),
            d * 0.01,
            d * 10.0,
        );
        #[expect(clippy::as_conversions, clippy::cast_precision_loss, reason = "a small window")]
        let px = size.1 as f32 / (2.0 * d * (crate::FOV.to_radians() / 2.0).tan());
        (cam.projection() * cam.view(), eye, px)
    }

    fn len(l: &Line) -> f32 {
        (l.to.0 - l.from.0).hypot(l.to.1 - l.from.1)
    }

    #[test]
    fn one_line_per_cell() {
        // the window's center is the middle of a cell
        let (mvp, eye, px) = cam(10.0, (210, 110));
        let pts: Vec<[f32; 3]> = (0..10_000_u16)
            .map(|k| {
                let t = f32::from(k) / 10_000.0 - 0.5;
                [t * 2.0 / px, -t * 2.0 / px, 0.0]
            })
            .collect();
        let up = vec![[0.0, 1.0, 0.0]; pts.len()];
        let mut n = NormalLines::default();
        assert_eq!(n.lines(1, &[(0, &pts, &up)], mvp, eye, (210.0, 110.0)).len(), 1);
        // from the center (a cell corner) up and right, 10 cells a side
        let (mvp, eye, px) = cam(10.0, (400, 400));
        let pts: Vec<[f32; 3]> = (0..100_u8)
            .flat_map(|i| (0..100_u8).map(move |j| (i, j)))
            .map(|(i, j)| {
                let at = |k: u8| (0.5 + f32::from(k) * 199.0 / 99.0) / px;
                [at(i), at(j), 0.0]
            })
            .collect();
        let up = vec![[0.0, 1.0, 0.0]; pts.len()];
        let lines = n.lines(2, &[(0, &pts, &up)], mvp, eye, (400.0, 400.0));
        assert!((90..=100).contains(&lines.len()), "{} lines", lines.len());
    }

    #[test]
    fn length_fixed_on_screen() {
        // normals across the line of sight: a full length at any distance
        let pts = [[-0.2, 0.0, 0.0], [0.0, 0.0, 0.0], [0.2, 0.0, 0.0]];
        let up = [[0.0, 1.0, 0.0]; 3];
        for d in [1.0, 100.0] {
            let (mvp, eye, _) = cam(d, (400, 300));
            let mut n = NormalLines::default();
            let lines = n.lines(1, &[(0, &pts, &up)], mvp, eye, (400.0, 300.0));
            assert_ne!(lines.len(), 0);
            for l in lines {
                assert!((len(l) - LENGTH).abs() < 0.01, "at {d}: {l:?}");
                assert!(l.to.1 < l.from.1, "up in the world is up on screen");
            }
        }
    }

    #[test]
    fn away_normals_flagged() {
        let (mvp, eye, _) = cam(10.0, (400, 300));
        let pts = [[0.0, 0.0, 0.0]];
        let mut n = NormalLines::default();
        let toward = [[0.3, 0.0, 1.0]];
        assert!(!n.lines(1, &[(0, &pts, &toward)], mvp, eye, (400.0, 300.0))[0].away);
        let flipped = [[-0.3, 0.0, -1.0]];
        assert!(n.lines(2, &[(0, &pts, &flipped)], mvp, eye, (400.0, 300.0))[0].away);
    }

    #[test]
    fn nearest_point_wins_the_cell() {
        // both on the line of sight, at depth 1 and 5 from the eye
        let (mvp, eye, _) = cam(10.0, (400, 300));
        let (near, far) = ([[0.0, 0.0, 9.0]], [[0.0, 0.0, 5.0]]);
        let up = [[0.0, 1.0, 0.0]];
        let mut n = NormalLines::default();
        let lines = n.lines(1, &[(3, &far, &up), (7, &near, &up)], mvp, eye, (400.0, 300.0));
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].file, 7);
        let lines = n.lines(2, &[(7, &near, &up), (3, &far, &up)], mvp, eye, (400.0, 300.0));
        assert_eq!(lines[0].file, 7);
        // in one file too: the nearer's line is the longer, closer to the eye
        let both = [[0.0, 0.0, 5.0], [0.0, 0.0, 9.0]];
        let normals = [[0.0, 1.0, 0.0], [0.0, 1.0, 1.0]];
        let lines = n.lines(3, &[(0, &both, &normals)], mvp, eye, (400.0, 300.0));
        assert!(len(&lines[0]) < LENGTH - 1.0, "the nearer point's tilted normal: {:?}", lines[0]);
    }

    #[test]
    fn lines_cached_until_camera_moves() {
        let (mvp, eye, _) = cam(10.0, (400, 300));
        let (pts, up) = ([[0.0; 3]], [[0.0, 1.0, 0.0]]);
        let mut n = NormalLines::default();
        n.lines(1, &[(0, &pts, &up)], mvp, eye, (400.0, 300.0));
        n.lines(1, &[(0, &pts, &up)], mvp, eye, (400.0, 300.0));
        assert_eq!(n.computed(), 1);
        n.lines(2, &[(0, &pts, &up)], mvp, eye, (400.0, 300.0));
        assert_eq!(n.computed(), 2);
    }
}

// }}}
