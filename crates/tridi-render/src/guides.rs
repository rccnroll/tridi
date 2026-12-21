//! The scene's guides: the ground grid and the axis triad.

// ========================================== Imports ========================================== {{{

use std::{cell::RefCell, convert::Infallible};
use three_d::{Blend, Context, DepthTest, HasContext, Program, RenderStates, RenderTarget, VertexBuffer, WriteMask, context};
use three_d_asset::{AxisAlignedBoundingBox, Camera, InnerSpace, Mat4, ProjectionType, Vec3};

use super::points;

// }}}

// ========================================= Constants ========================================= {{{

const LINE_FS: &str = include_str!("shaders/line_fs.glsl");

/// the grid's opacity over what's behind it
const GRID_ALPHA: f32 = 0.35;

/// the grid's lines each way from the one nearest the target, per unit of
/// the view's width over its height (a step is a 19th of the height at
/// most, so 10 reach a square view's side), and at most, however wide the
/// window and far in the view
const GRID_REACH: f32 = 20.0;

const GRID_REACH_MAX: i16 = 80;

// }}}

// =========================================== Steps =========================================== {{{

/// The height `cam` shows at its target, in the scene's units: what the
/// grid's step follows as the view zooms, what a pixel of drag or a pan
/// step moves.
#[must_use]
pub fn view_height(cam: &Camera) -> f32 {
    let d = (cam.position() - cam.target()).magnitude();
    match *cam.projection_type() {
        // three-d scales an orthographic height by the distance to the target
        ProjectionType::Orthographic { height } => d * height,
        ProjectionType::Perspective { field_of_view_y } | ProjectionType::Planar { field_of_view_y } => {
            2.0 * d * (field_of_view_y.0 / 2.0).tan()
        }
    }
}

/// The grid's lines each way from the target for a view `aspect` (width
/// over height): enough to the sides of a wide one, never past
/// `GRID_REACH_MAX`.
pub(crate) fn grid_reach(aspect: f32) -> i16 {
    let lines = (GRID_REACH * aspect.max(1.0)).ceil();
    if lines.is_finite() && lines < f32::from(GRID_REACH_MAX) {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "a whole number from 20 up to 80"
        )]
        let lines = lines as i16;
        lines
    } else {
        GRID_REACH_MAX
    }
}

/// A grid's step for an extent (the view's height at the target): 1, 2 or
/// 5 times a power of ten, the smallest that draws fewer than 20 lines
/// across it (so 8 at least). 1.0 for an extent that's zero or not finite.
pub(crate) fn grid_step(extent: f32) -> f32 {
    let e = f64::from(extent);
    if !(e.is_finite() && e > 0.0) {
        return 1.0;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "the log10 of a finite f32, within ±46"
    )]
    let k0 = (e / 20.0).log10().floor() as i32;
    // 10^k0 <= e / 20 < 10^(k0 + 1): the step is among these; a negative
    // power divides, so 2e-4 comes out as the f32 nearest to it
    let steps = (k0..=k0 + 1).flat_map(|k| {
        let p = 10_f64.powi(k.abs());
        [1.0, 2.0, 5.0].map(|m| if k < 0 { m / p } else { m * p })
    });
    let step = steps.into_iter().find(|s| s * 20.0 > e * (1.0 + 1e-6)).unwrap_or(e);
    #[expect(clippy::as_conversions, clippy::cast_possible_truncation, reason = "a step below an f32 extent")]
    let step = step as f32;
    step
}

// }}}

// =========================================== Guides ========================================== {{{

/// The grid's lines on the GPU: their step, their reach each way, the
/// buffer and its vertex count.
type GridLines = (f32, i16, VertexBuffer<Vec3>, i32);

/// The triad and the grid, over the files' box.
pub(super) struct Guides {
    ctx: Context,
    /// the triad, when asked for: remade as the bounds change
    with_axes: bool,
    axes: Option<(VertexBuffer<Vec3>, VertexBuffer<Vec3>)>,
    /// the grid, when asked for: its lines around the origin for one step
    /// and reach, remade when the zoom or the window changes those, and its
    /// vertex count; its
    /// shader is built the first time it's asked for, so thumbnails never
    /// build it
    with_grid: bool,
    grid: RefCell<Option<GridLines>>,
    line: Option<Program>,
    /// the files' box, as the viewer's document or a thumbnail's inputs
    /// give it: where the triad sits and the grid's plane
    bounds: AxisAlignedBoundingBox,
    /// +Z for scans and CAD, +Y when every file is glTF (its convention)
    up: Vec3,
}

impl Guides {
    pub(super) fn new(ctx: &Context, with_axes: bool, up: Vec3) -> Self {
        Self {
            ctx: ctx.clone(),
            with_axes,
            axes: None,
            with_grid: false,
            grid: RefCell::default(),
            line: None,
            bounds: AxisAlignedBoundingBox::EMPTY,
            up,
        }
    }

    pub(super) fn bounds(&self) -> AxisAlignedBoundingBox {
        self.bounds
    }

    pub(super) fn up(&self) -> Vec3 {
        self.up
    }

    /// The files' box: the triad goes to its min corner, the grid to its
    /// lowest point along the up axis.
    pub(super) fn set_bounds(&mut self, bb: AxisAlignedBoundingBox) {
        self.bounds = bb;
        self.place_axes();
    }

    /// X: the triad on or off.
    pub(super) fn set_axes(&mut self, on: bool) {
        self.with_axes = on;
        self.place_axes();
    }

    /// G: the ground grid on or off.
    pub(super) fn set_grid(&mut self, on: bool) {
        if on && self.line.is_none() {
            match Program::from_source(&self.ctx, points::VS, LINE_FS) {
                Ok(p) => self.line = Some(p),
                Err(e) => warn!("no grid: cannot build its shader: {e}"),
            }
        }
        self.with_grid = on && self.line.is_some();
    }

    /// The grid's step through `cam`, the side of its squares in the files'
    /// units, while it's shown: it follows the zoom, 8 to 19 squares across
    /// the view's height at the target.
    pub(super) fn grid_size(&self, cam: &Camera) -> Option<f32> {
        (self.with_grid && !self.bounds.is_empty()).then(|| grid_step(view_height(cam)))
    }

    /// The grid's two axes: the plane across the up axis.
    fn grid_axes(&self) -> (Vec3, Vec3) {
        if self.up.y > 0.5 {
            (Vec3::unit_x(), Vec3::unit_z())
        } else {
            (Vec3::unit_x(), Vec3::unit_y())
        }
    }

    /// Draws the grid through `cam`, `mvp` its matrix, in `rgb`: in the plane through
    /// the bounds' lowest point along the up axis, `grid_reach` lines each
    /// way from the multiple of the step nearest the target. The lines are
    /// made around the origin, again only when the step or the reach
    /// changes, and moved under the target.
    fn draw_grid(&self, line: &Program, cam: &Camera, mvp: Mat4, rgb: Vec3) {
        let Some(step) = self.grid_size(cam) else { return };
        let (a, b) = self.grid_axes();
        let lines = grid_reach(cam.viewport().aspect());
        let mut grid = self.grid.borrow_mut();
        if !matches!(&*grid, Some((s, l, ..)) if s.to_bits() == step.to_bits() && *l == lines) {
            let reach = step * f32::from(lines);
            let p: Vec<Vec3> = (-lines..=lines)
                .flat_map(|k| {
                    let t = step * f32::from(k);
                    [a * t - b * reach, a * t + b * reach, b * t - a * reach, b * t + a * reach]
                })
                .collect();
            *grid = i32::try_from(p.len())
                .ok()
                .map(|n| (step, lines, VertexBuffer::new_with_data(&self.ctx, &p), n));
        }
        let Some((_, _, pos, n)) = &*grid else { return };
        let target = cam.target();
        let snap = |d: Vec3| d * ((target.dot(d) / step).round() * step);
        let at = self.up * self.bounds.min().dot(self.up) + snap(a) + snap(b);
        line.use_uniform("mvp", mvp * Mat4::from_translation(at));
        line.use_uniform("rgba", rgb.extend(GRID_ALPHA));
        line.use_vertex_attribute("pos", pos);
        let states = RenderStates {
            blend: Blend::TRANSPARENCY,
            write_mask: WriteMask::COLOR,
            depth_test: DepthTest::LessOrEqual,
            ..Default::default()
        };
        // SAFETY: the buffer bound just above holds the grid's n vertices
        line.draw_with(states, cam.viewport(), || unsafe {
            self.ctx.draw_arrays(context::LINES, 0, *n);
        });
    }

    /// The triad at the bounds' min corner, if asked for.
    fn place_axes(&mut self) {
        let ctx = &self.ctx;
        self.axes = None;
        if self.with_axes {
            let (lo, ext) = (self.bounds.min(), self.bounds.max() - self.bounds.min());
            let size = match ext.x.max(ext.y).max(ext.z) * 0.2 {
                s if s > 0.0 => s,
                _ => 0.1,
            };
            let (mut p, mut c) = (vec![], vec![]);
            for axis in [Vec3::unit_x(), Vec3::unit_y(), Vec3::unit_z()] {
                p.extend([lo, lo + axis * size]);
                c.extend([axis, axis]);
            }
            self.axes = Some((VertexBuffer::new_with_data(ctx, &p), VertexBuffer::new_with_data(ctx, &c)));
        }
    }

    /// Draws the grid, then the triad, onto `target` through `cam`; `prog` is
    /// the point shader, `grid_rgb` the grid's color.
    pub(super) fn draw(&self, target: &RenderTarget, prog: &Program, cam: &Camera, grid_rgb: Vec3) {
        let ctx = &self.ctx;
        let mvp = cam.projection() * cam.view();
        let Ok(_) = target.write::<Infallible>(|| {
            // over what's drawn, behind what's in front of it, and not in
            // the depth a double click reads
            if let Some(line) = &self.line {
                self.draw_grid(line, cam, mvp, grid_rgb);
            }
            if let Some((pos, col)) = &self.axes {
                prog.use_uniform("mvp", mvp);
                prog.use_uniform("mode", 0_i32);
                prog.use_vertex_attribute("pos", pos);
                prog.use_vertex_attribute("color", col);
                // three-d's Program only draws triangles: lines go straight to GL
                // SAFETY: the buffers bound just above hold the triad's 6 vertices
                prog.draw_with(RenderStates::default(), cam.viewport(), || unsafe {
                    ctx.draw_arrays(context::LINES, 0, 6);
                });
            }
            Ok(())
        });
    }
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use three_d_asset::{Viewport, degrees, vec3};

    // the height at the target: 2 d tan(fov / 2) in perspective, d times
    // three-d's height in orthographic
    #[test]
    fn view_height_at_the_target() {
        let vp = Viewport::new_at_origo(100, 100);
        let mut cam = Camera::new_perspective(
            vp,
            vec3(0.0, 0.0, 10.0),
            vec3(0.0, 0.0, 0.0),
            Vec3::unit_y(),
            degrees(90.0),
            0.1,
            100.0,
        );
        assert!((view_height(&cam) - 20.0).abs() < 1e-4, "{}", view_height(&cam));
        cam.set_orthographic_projection(0.5, 0.1, 100.0);
        assert!((view_height(&cam) - 5.0).abs() < 1e-4, "{}", view_height(&cam));
    }

    // a wide window gets lines out to its sides, within the cap
    #[test]
    fn grid_reaches_the_sides() {
        assert_eq!(grid_reach(1.0), 20);
        assert_eq!(grid_reach(0.5), 20, "a tall window: the height's reach");
        assert_eq!(grid_reach(16.0 / 9.0), 36);
        // half the width, 19 squares a height at most: 9.5 per unit of aspect
        for aspect in [1.0_f32, 1.78, 2.4, 3.5] {
            assert!(f32::from(grid_reach(aspect)) >= 9.5 * aspect, "{aspect}");
        }
        assert_eq!((grid_reach(10.0), grid_reach(f32::NAN)), (GRID_REACH_MAX, 20));
    }

    // zooming in, the squares divide; zooming out, they merge
    #[test]
    fn grid_step_follows_the_view() {
        let steps = [1500.0, 900.0, 350.0, 150.0].map(grid_step);
        assert_eq!(steps, [100.0, 50.0, 20.0, 10.0]);
    }

    #[test]
    fn grid_step_round() {
        assert_eq!(grid_step(1.0), 0.1);
        assert_eq!(grid_step(37.0), 2.0);
        assert_eq!(grid_step(0.003), 0.0002);
        // 5 to 20 lines across any extent
        for e in [0.07_f32, 1.0, 3.3, 9.99, 10.0, 12.5, 480.0, 1.0e6] {
            let lines = e / grid_step(e);
            assert!((5.0..=20.0).contains(&lines), "{e}: {lines} lines");
        }
    }
}

// }}}
