//! What is read back from a drawn target.

// ========================================== Imports ========================================== {{{

use three_d::{RenderTarget, ScissorBox};

use super::px_f32;
use crate::math::Viewport;

// }}}

// ========================================= Constants ========================================= {{{

/// The depth read around a double click: this many pixels each way, a box
/// 5 pixels a side, so a click between a sparse cloud's points still lands
/// on one.
const DEPTH_REACH: i32 = 2;

// }}}

// =========================================== Depth =========================================== {{{

/// The depth of the scene around `px` (physical pixels from the top left)
/// in `target`, `vp` big: the sample closest to `px` within `DEPTH_REACH`
/// that isn't background, with its pixel's center. None if the whole box
/// is background.
pub(crate) fn depth_near(target: &RenderTarget, vp: Viewport, px: (f32, f32)) -> Option<((f32, f32), f32)> {
    let (w, h) = (i32::try_from(vp.width).ok()?, i32::try_from(vp.height).ok()?);
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "a pixel on screen: far inside i32, clamped to the viewport below"
    )]
    let (col, row) = (px.0.floor() as i32, h - 1 - px.1.floor() as i32);
    let (x0, y0) = ((col - DEPTH_REACH).max(0), (row - DEPTH_REACH).max(0));
    let (x1, y1) = ((col + DEPTH_REACH + 1).min(w), (row + DEPTH_REACH + 1).min(h));
    let (bw, bh) = (u32::try_from(x1 - x0).ok()?, u32::try_from(y1 - y0).ok()?);
    if bw == 0 || bh == 0 {
        return None;
    }
    let depths = target.read_depth_partially(ScissorBox {
        x: x0,
        y: y0,
        width: bw,
        height: bh,
    });
    let at = (usize::try_from(col - x0).ok()?, usize::try_from(row - y0).ok()?);
    let width = usize::try_from(bw).ok()?;
    let ((x, y), depth) = nearest_valid(&depths, width, at)?;
    // the sample's pixel, from the top left, at its center
    let sx = u32::try_from(x0).ok()? + u32::try_from(x).ok()?;
    let sy = u32::try_from(y0).ok()? + u32::try_from(y).ok()?;
    Some(((px_f32(sx) + 0.5, px_f32(vp.height.saturating_sub(sy + 1)) + 0.5), depth))
}

/// The sample of `depths` (rows of `width`) closest to `at` (column, row)
/// that isn't background (1.0): its column and row, and its depth.
fn nearest_valid(depths: &[f32], width: usize, at: (usize, usize)) -> Option<((usize, usize), f32)> {
    (depths.chunks(width.max(1)).enumerate())
        .flat_map(|(y, row)| row.iter().enumerate().map(move |(x, d)| ((x, y), *d)))
        .filter(|(_, d)| *d < 1.0)
        .min_by_key(|((x, y), _)| x.abs_diff(at.0).pow(2) + y.abs_diff(at.1).pow(2))
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_depth_in_the_box() {
        // 3 x 2, rows from the bottom; 1.0 is the background
        let d = [1.0, 0.4, 1.0, 0.7, 1.0, 1.0];
        assert_eq!(
            nearest_valid(&d, 3, (1, 1)),
            Some(((1, 0), 0.4)),
            "the closest pixel, not the nearest depth"
        );
        assert_eq!(nearest_valid(&d, 3, (0, 1)), Some(((0, 1), 0.7)));
        assert_eq!(nearest_valid(&[1.0; 6], 3, (1, 1)), None);
    }

    // the depth a double click reads, on llvmpipe: a sparse grid of points
    // on z = 0, the view's center on its middle; the point read back lies on
    // the grid, near the middle, in perspective and in orthographic
    #[cfg(feature = "thumbnail")]
    #[test]
    fn depth_read_unprojects_on_llvmpipe() {
        use crate::{
            file_id::FileId,
            math::{Vec3, Viewport},
            render::{Input, PointsIn, Scene, Shade, Style, headless},
            test_support::{FOV, iso, llvmpipe, set_ortho, unproject},
        };
        use three_d::{ClearState, DepthTexture2D, Interpolation, RenderTarget, Texture2D, Wrapping};
        llvmpipe();
        let (ctx, _keep) = headless().unwrap();
        let points: Vec<[f32; 3]> = (0..21_u16)
            .flat_map(|row| (0..21_u16).map(move |col| [f32::from(col) / 20.0 - 0.5, f32::from(row) / 20.0 - 0.5, 0.0]))
            .collect();
        let input = Input::Points(PointsIn {
            points: points.into(),
            colors: None,
            normals: None,
            fields: vec![],
        });
        let scene = Scene::new(&ctx, vec![input], false, Vec3::unit_z(), [[1.0; 3]; 2], [[1.0; 3]; 5]).unwrap();
        let style = Style {
            shade: Shade::Tint,
            size: 3.0,
            ..Style::default()
        };
        let size = 256;
        let vp = Viewport::new_at_origo(size, size);
        let color = Texture2D::new_empty::<[u8; 4]>(
            &ctx,
            size,
            size,
            Interpolation::Nearest,
            Interpolation::Nearest,
            None,
            Wrapping::ClampToEdge,
            Wrapping::ClampToEdge,
        );
        let depth = DepthTexture2D::new::<f32>(&ctx, size, size, Wrapping::ClampToEdge, Wrapping::ClampToEdge);
        let mut cam = iso(&scene.bounds(), scene.up(), vp);
        for ortho in [false, true] {
            set_ortho(&mut cam, ortho, FOV);
            let target = RenderTarget::new(color.as_color_target(None), depth.as_depth_target());
            target.clear(ClearState::color_and_depth(0.0, 0.0, 0.0, 1.0, 1.0));
            scene.render(&target, &cam, &[(FileId(0), style)]);
            let (px, d) = depth_near(&target, vp, (128.0, 128.0)).expect("no point around the center");
            let p = unproject(&cam, px, d).unwrap();
            assert!(p.z.abs() < 0.02 && p.x.abs() < 0.08 && p.y.abs() < 0.08, "ortho {ortho}: {p:?}");
            assert_eq!(depth_near(&target, vp, (1.0, 1.0)), None, "ortho {ortho}: the corner is background");
        }
    }
}

// }}}
