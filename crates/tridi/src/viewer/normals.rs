//! N: the normals as short lines on screen, at most one per screen cell so
//! they never cover the cloud, the ones facing away from the eye flagged.

// ========================================== Imports ========================================== {{{

use crate::{
    camera::project::{ndc, to_px},
    math::{InnerSpace, Mat4, Vec3, Vec4},
};
use std::hash::{DefaultHasher, Hash, Hasher};

// }}}

// ========================================= Constants ========================================= {{{

/// A screen cell's side, logical px: at most one line per cell.
pub(crate) const CELL: f32 = 20.0;

/// A line's length, logical px.
pub(crate) const LENGTH: f32 = 15.0;

/// While the view moves, at most about this many points are looked at, a
/// stride through each file; the first frame it holds still, all of them.
pub(crate) const MOVING_POINTS: usize = 400_000;

/// How much farther than the scene drawn at its pixel a point can be and
/// still count as seen, a share of that distance: a vertex sits on its own
/// faces, a point on its own sprite, give or take the depth buffer's steps.
const DEPTH_SLACK: f32 = 0.01;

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

/// A file's normals for `NormalLines::lines`: its place on the command
/// line, its points, and their normals, one per point.
pub(crate) type FileNormals<'a> = (usize, &'a [[f32; 3]], &'a [[f32; 3]]);

/// How the scene is seen: the camera matrix (projection × view), the eye,
/// in orthographic the direction it looks along (every ray's), and the
/// window's size in logical px.
pub(crate) struct Sight {
    pub mvp: Mat4,
    pub eye: Vec3,
    pub along: Option<Vec3>,
    pub size: (f32, f32),
}

/// The scene's depth buffer as drawn: `width` × `height` physical px, rows
/// from the bottom, 0..1; `unproject` the inverse of the camera's
/// projection, to compare depths as distances.
pub(crate) struct DepthBuffer {
    pub values: Vec<f32>,
    pub width: usize,
    pub height: usize,
    pub unproject: Mat4,
}

/// The lines of the last frame, kept until the camera, the window or the
/// files with normals on change.
#[derive(Default)]
pub(crate) struct NormalLines {
    key: Option<u64>,
    /// whether the lines kept looked at every point, not a moving view's stride
    complete: bool,
    lines: Vec<Line>,
    computed: usize,
    processed: usize,
}

impl NormalLines {
    /// The lines to draw: per CELL (20 logical px) the point nearest the eye among the files with normals on,
    /// its normal as a LENGTH (15 logical px) line on screen; away when the normal points away from the eye.
    /// Recomputed only when `key` (camera matrix, window size, layers shown, which files are on) changes.
    ///
    /// The length is that of a normal across the line of sight: one tilted
    /// toward or away from the eye is foreshortened, as it is in 3D, so a
    /// normal pointing straight at the eye is a dot, not a line in whatever
    /// direction perspective gives it.
    ///
    /// A point the scene hides (the far side of a closed surface, a file
    /// behind another) has no line: `depth` gives the depth buffer, read
    /// only when the lines are recomputed. A new `key` (the view moving)
    /// looks at `MOVING_POINTS` at most; the same key again, when there are
    /// more, at all of them: until then `complete()` is false.
    pub(crate) fn lines(&mut self, key: u64, files: &[FileNormals], sight: &Sight, depth: impl FnOnce() -> Option<DepthBuffer>) -> &[Line] {
        let stride = if self.key == Some(key) {
            if self.complete {
                return &self.lines;
            }
            1
        } else {
            stride(files.iter().map(|(_, p, n)| p.len().min(n.len())).sum())
        };
        self.key = Some(key);
        self.complete = stride == 1;
        let (lines, processed) = compute(files, sight, depth().as_ref(), stride);
        (self.lines, self.processed) = (lines, processed);
        self.computed += 1;
        &self.lines
    }

    /// Whether the lines kept looked at every point: if not, a frame with the
    /// same key does.
    pub(crate) fn complete(&self) -> bool {
        self.complete
    }

    /// How many times it recomputed.
    #[cfg(test)]
    pub(crate) fn computed(&self) -> usize {
        self.computed
    }

    /// How many points the last recompute looked at.
    #[cfg(test)]
    pub(crate) fn processed(&self) -> usize {
        self.processed
    }
}

/// What the lines depend on, hashed: the camera matrix, the window's size,
/// each file's `visible` (None until its first piece is drawn; any file,
/// normals or not, may cover the points: the depth buffer changes), and
/// each file with normals on (its place, its points so far: a STEP file's
/// next solid adds some).
pub(crate) fn key(mvp: Mat4, size: (f32, f32), visible: &[Option<bool>], files: impl Iterator<Item = (usize, usize)>) -> u64 {
    let mut h = DefaultHasher::new();
    let m: &[f32; 16] = mvp.as_ref();
    for v in m.iter().chain([&size.0, &size.1]) {
        v.to_bits().hash(&mut h);
    }
    visible.hash(&mut h);
    for f in files {
        f.hash(&mut h);
    }
    h.finish()
}

/// The step through the points that looks at `MOVING_POINTS` of `total` at most.
fn stride(total: usize) -> usize {
    total.div_ceil(MOVING_POINTS).max(1)
}

/// One pass over every `stride`-th point with a usable normal: each cell
/// keeps its point nearest the eye (depth, file, point); then each winner
/// the scene doesn't hide becomes a line. Returns the lines and how many
/// points it looked at.
fn compute(files: &[FileNormals], sight: &Sight, depth: Option<&DepthBuffer>, stride: usize) -> (Vec<Line>, usize) {
    let size = sight.size;
    let (cols, rows) = (cells(size.0), cells(size.1));
    let mut best: Vec<Option<(f32, usize, usize)>> = vec![None; cols * rows];
    let mut processed = 0;
    for (slot, (_, points, normals)) in files.iter().enumerate() {
        for (k, (p, n)) in points.iter().zip(*normals).enumerate().step_by(stride) {
            processed += 1;
            if !usable(*n) {
                continue;
            }
            let Some(at) = ndc(Vec3::from(*p), sight.mvp) else { continue };
            let (x, y) = to_px(at, size);
            let cell = cell(y, rows) * cols + cell(x, cols);
            if let Some(b) = best.get_mut(cell)
                && b.is_none_or(|(z, ..)| at.z < z)
            {
                *b = Some((at.z, slot, k));
            }
        }
    }
    let lines = best
        .into_iter()
        .flatten()
        .filter_map(|(_, slot, k)| {
            let (file, points, normals) = files.get(slot)?;
            line(*file, Vec3::from(*points.get(k)?), Vec3::from(*normals.get(k)?), sight, depth)
        })
        .collect();
    (lines, processed)
}

/// Point `at`'s normal on screen; None if the normal has no direction or
/// the scene hides the point.
fn line(file: usize, at: Vec3, normal: Vec3, sight: &Sight, depth: Option<&DepthBuffer>) -> Option<Line> {
    let (mvp, size) = (sight.mvp, sight.size);
    let ray = match sight.along {
        Some(along) => unit(-along)?,
        None => unit(sight.eye - at)?,
    };
    let normal = unit(normal)?;
    let at_ndc = ndc(at, mvp)?;
    let from = to_px(at_ndc, size);
    if depth.is_some_and(|d| hidden(d, from, at_ndc.z, size)) {
        return None;
    }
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

/// Whether a point at `px` (logical px) and depth `z` (NDC) lies behind what
/// the scene drew there: farther than the farthest of the 3 × 3 pixels
/// around it, beyond `DEPTH_SLACK`. Taking the farthest lets a vertex on a
/// slanted face or a silhouette (background next to it) count as seen.
fn hidden(d: &DepthBuffer, px: (f32, f32), z: f32, size: (f32, f32)) -> bool {
    let scale = to_f32(d.width) / size.0.max(1.0);
    let (col, row) = (pixel(px.0 * scale), pixel(px.1 * scale));
    let row = d.height.saturating_sub(1).saturating_sub(row);
    let mut far = None::<f32>;
    for r in row.saturating_sub(1)..=row.saturating_add(1).min(d.height.saturating_sub(1)) {
        for c in col.saturating_sub(1)..=col.saturating_add(1).min(d.width.saturating_sub(1)) {
            if let Some(v) = d.values.get(r * d.width + c) {
                far = Some(far.map_or(*v, |f| f.max(*v)));
            }
        }
    }
    let Some(far) = far.filter(|f| *f < 1.0) else { return false };
    let distance = |z: f32| {
        let p = d.unproject * Vec4::new(0.0, 0.0, z, 1.0);
        -p.z / p.w
    };
    let (point, drawn) = (distance(z), distance(2.0 * far - 1.0));
    point > drawn + DEPTH_SLACK * drawn.abs()
}

/// A normal that has a direction: not zero, nothing NaN or infinite.
fn usable([x, y, z]: [f32; 3]) -> bool {
    let m = x * x + y * y + z * z;
    m > 0.0 && m.is_finite()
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
    pixel(px / CELL).min(count.saturating_sub(1))
}

/// The whole pixel `px` falls in; a negative or NaN one is 0.
fn pixel(px: f32) -> usize {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a window's pixels: small, and a negative or NaN one is 0"
    )]
    let p = px as usize;
    p
}

/// A buffer's size for float math.
fn to_f32(n: usize) -> f32 {
    #[expect(clippy::as_conversions, clippy::cast_precision_loss, reason = "a window's pixels: small")]
    let f = n as f32;
    f
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        camera::views::FOV,
        math::{Camera, SquareMatrix, Viewport, Zero, degrees, vec3},
    };
    use std::f32::consts::PI;

    /// Looking down -Z at the origin from z = `d`, a `size` window: the
    /// camera matrix, the eye, and a world unit's size in px at the origin.
    fn cam(d: f32, size: (u32, u32)) -> (Mat4, Vec3, f32) {
        let eye = vec3(0.0, 0.0, d);
        let cam = Camera::new_perspective(
            Viewport::new_at_origo(size.0, size.1),
            eye,
            Vec3::zero(),
            Vec3::unit_y(),
            degrees(FOV),
            d * 0.01,
            d * 10.0,
        );
        #[expect(clippy::as_conversions, clippy::cast_precision_loss, reason = "a small window")]
        let px = size.1 as f32 / (2.0 * d * (FOV.to_radians() / 2.0).tan());
        (cam.projection() * cam.view(), eye, px)
    }

    fn sight(mvp: Mat4, eye: Vec3, size: (f32, f32)) -> Sight {
        Sight {
            mvp,
            eye,
            along: None,
            size,
        }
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
        assert_eq!(n.lines(1, &[(0, &pts, &up)], &sight(mvp, eye, (210.0, 110.0)), || None).len(), 1);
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
        let lines = n.lines(2, &[(0, &pts, &up)], &sight(mvp, eye, (400.0, 400.0)), || None);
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
            let lines = n.lines(1, &[(0, &pts, &up)], &sight(mvp, eye, (400.0, 300.0)), || None);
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
        assert!(!n.lines(1, &[(0, &pts, &toward)], &sight(mvp, eye, (400.0, 300.0)), || None)[0].away);
        let flipped = [[-0.3, 0.0, -1.0]];
        assert!(n.lines(2, &[(0, &pts, &flipped)], &sight(mvp, eye, (400.0, 300.0)), || None)[0].away);
    }

    #[test]
    fn nearest_point_wins_the_cell() {
        // both on the line of sight, at depth 1 and 5 from the eye
        let (mvp, eye, _) = cam(10.0, (400, 300));
        let (near, far) = ([[0.0, 0.0, 9.0]], [[0.0, 0.0, 5.0]]);
        let up = [[0.0, 1.0, 0.0]];
        let mut n = NormalLines::default();
        let lines = n.lines(1, &[(3, &far, &up), (7, &near, &up)], &sight(mvp, eye, (400.0, 300.0)), || None);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].file, 7);
        let lines = n.lines(2, &[(7, &near, &up), (3, &far, &up)], &sight(mvp, eye, (400.0, 300.0)), || None);
        assert_eq!(lines[0].file, 7);
        // in one file too: the nearer's line is the longer, closer to the eye
        let both = [[0.0, 0.0, 5.0], [0.0, 0.0, 9.0]];
        let normals = [[0.0, 1.0, 0.0], [0.0, 1.0, 1.0]];
        let lines = n.lines(3, &[(0, &both, &normals)], &sight(mvp, eye, (400.0, 300.0)), || None);
        assert!(len(&lines[0]) < LENGTH - 1.0, "the nearer point's tilted normal: {:?}", lines[0]);
    }

    #[test]
    fn lines_cached_until_camera_moves() {
        let (mvp, eye, _) = cam(10.0, (400, 300));
        let (pts, up) = ([[0.0; 3]], [[0.0, 1.0, 0.0]]);
        let mut n = NormalLines::default();
        n.lines(1, &[(0, &pts, &up)], &sight(mvp, eye, (400.0, 300.0)), || None);
        n.lines(1, &[(0, &pts, &up)], &sight(mvp, eye, (400.0, 300.0)), || None);
        assert_eq!(n.computed(), 1);
        n.lines(2, &[(0, &pts, &up)], &sight(mvp, eye, (400.0, 300.0)), || None);
        assert_eq!(n.computed(), 2);
    }

    // hiding or showing a file, with normals or not, changes what covers the
    // points: the same camera and files with normals on, a new key
    #[test]
    fn key_changes_with_any_layer_shown_or_hidden() {
        let (mvp, eye, _) = cam(10.0, (400, 300));
        let files = || [(0, 1)].into_iter();
        let (both, cad_hidden) = (
            key(mvp, (400.0, 300.0), &[Some(true), Some(true)], files()),
            key(mvp, (400.0, 300.0), &[Some(true), Some(false)], files()),
        );
        assert_ne!(both, cad_hidden);
        // the second file's first piece drawn: it may cover the points too
        assert_ne!(key(mvp, (400.0, 300.0), &[Some(true), None], files()), both);
        let (pts, up) = ([[0.0; 3]], [[0.0, 1.0, 0.0]]);
        let mut n = NormalLines::default();
        n.lines(both, &[(0, &pts, &up)], &sight(mvp, eye, (400.0, 300.0)), || None);
        n.lines(cad_hidden, &[(0, &pts, &up)], &sight(mvp, eye, (400.0, 300.0)), || None);
        assert_eq!(n.computed(), 2);
    }

    /// Points spread over the unit sphere, normals outward.
    fn sphere(n: u16) -> (Vec<[f32; 3]>, Vec<[f32; 3]>) {
        let golden = PI * (3.0 - 5.0_f32.sqrt());
        let pts: Vec<[f32; 3]> = (0..n)
            .map(|k| {
                let y = 1.0 - 2.0 * (f32::from(k) + 0.5) / f32::from(n);
                let r = (1.0 - y * y).sqrt();
                let a = golden * f32::from(k);
                [r * a.cos(), y, r * a.sin()]
            })
            .collect();
        (pts.clone(), pts)
    }

    // a closed surface seen from outside: the far side's points win the
    // cells no near point falls in, and face away; the scene hides them
    #[test]
    fn hidden_points_have_no_line() {
        let size = (200_u32, 200_u32);
        let eye = vec3(0.0, 0.0, 1.8);
        let cam = Camera::new_perspective(
            Viewport::new_at_origo(size.0, size.1),
            eye,
            Vec3::zero(),
            Vec3::unit_y(),
            degrees(FOV),
            0.01,
            10.0,
        );
        let (mvp, proj) = (cam.projection() * cam.view(), cam.projection());
        let (pts, normals) = sphere(120);
        let view = sight(mvp, eye, (200.0, 200.0));
        let mut n = NormalLines::default();
        let alone = n.lines(1, &[(0, &pts, &normals)], &view, || None);
        assert!(alone.iter().any(|l| l.away), "without the depth buffer the far side shows");
        // the sphere drawn: each pixel's ray against it, the nearest hit's depth
        let inv = mvp.invert().unwrap();
        let values = (0..size.1)
            .flat_map(|row| (0..size.0).map(move |col| (col, row)))
            .map(|(col, row)| {
                let (x, y) = (
                    (f32::from(u16::try_from(col).unwrap()) + 0.5) / 100.0 - 1.0,
                    (f32::from(u16::try_from(row).unwrap()) + 0.5) / 100.0 - 1.0,
                );
                let far = inv * Vec4::new(x, y, 1.0, 1.0);
                let dir = (far.truncate() / far.w - eye).normalize();
                // |eye + t dir| = 1
                let (half, rest) = (eye.dot(dir), eye.magnitude2() - 1.0);
                let disc = half * half - rest;
                if disc < 0.0 {
                    return 1.0;
                }
                let hit = eye + dir * (-half - disc.sqrt());
                let clip = mvp * hit.extend(1.0);
                f32::midpoint(clip.z / clip.w, 1.0)
            })
            .collect();
        let depth = DepthBuffer {
            values,
            width: 200,
            height: 200,
            unproject: proj.invert().unwrap(),
        };
        let seen = n.lines(2, &[(0, &pts, &normals)], &view, || Some(depth));
        assert!(!seen.is_empty(), "the near side still shows");
        assert!(seen.iter().all(|l| !l.away), "{} away", seen.iter().filter(|l| l.away).count());
    }

    // a moving view looks at a stride of the points, a still one at all
    #[test]
    fn subsample_while_moving() {
        let (mvp, eye, _) = cam(10.0, (400, 300));
        let total = MOVING_POINTS * 2 + 1;
        let pts: Vec<[f32; 3]> = (0..total)
            .map(|k| {
                let t = to_f32(k % 1000) / 1000.0 - 0.5;
                [t, t * 0.5, 0.0]
            })
            .collect();
        let up = vec![[0.0, 1.0, 0.0]; total];
        let view = sight(mvp, eye, (400.0, 300.0));
        let mut n = NormalLines::default();
        n.lines(1, &[(0, &pts, &up)], &view, || None);
        assert!(n.processed() <= MOVING_POINTS && !n.complete(), "moving: {}", n.processed());
        n.lines(1, &[(0, &pts, &up)], &view, || None);
        assert!(n.processed() == total && n.complete(), "still: {}", n.processed());
        n.lines(1, &[(0, &pts, &up)], &view, || None);
        assert_eq!(n.computed(), 2, "still again: kept");
        // few points: the first pass is the full one
        n.lines(2, &[(0, &pts[..10], &up[..10])], &view, || None);
        assert!(n.complete());
    }

    // a point without a usable normal doesn't take its cell from one with
    #[test]
    fn unusable_normals_skipped() {
        let (mvp, eye, _) = cam(10.0, (400, 300));
        let (near, far) = ([[0.0, 0.0, 9.0]], [[0.0, 0.0, 5.0]]);
        let up = [[0.0, 1.0, 0.0]];
        let mut n = NormalLines::default();
        for bad in [[0.0; 3], [f32::NAN, 0.0, 1.0]] {
            let lines = n.lines(1, &[(3, &near, &[bad]), (7, &far, &up)], &sight(mvp, eye, (400.0, 300.0)), || None);
            assert_eq!(lines.iter().map(|l| l.file).collect::<Vec<_>>(), [7]);
            n = NormalLines::default();
        }
    }

    // in orthographic every ray is the view's: a normal off to the side
    // faces the eye if it faces the screen
    #[test]
    fn orthographic_rays_are_parallel() {
        let eye = vec3(0.0, 0.0, 1.0);
        let cam = Camera::new_orthographic(
            Viewport::new_at_origo(400, 400),
            eye,
            Vec3::zero(),
            Vec3::unit_y(),
            20.0,
            0.01,
            10.0,
        );
        let mvp = cam.projection() * cam.view();
        let (pts, normal) = ([[5.0, 0.0, 0.0]], [[1.0, 0.0, 0.05]]);
        let mut view = sight(mvp, eye, (400.0, 400.0));
        view.along = Some(vec3(0.0, 0.0, -1.0));
        let mut n = NormalLines::default();
        assert!(!n.lines(1, &[(0, &pts, &normal)], &view, || None)[0].away);
    }
}

// }}}
