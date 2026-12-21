//! From a point in the scene to a pixel on screen, and back from a pixel and
//! its depth.

// ========================================== Imports ========================================== {{{

use crate::{
    math::{Camera, Mat4, SquareMatrix, Vec3, vec4},
    render::px_f32,
};

// }}}

// ======================================== Projection ========================================= {{{

/// `at` in normalized device coordinates, None if behind the eye or out of view.
pub fn ndc(at: Vec3, mvp: Mat4) -> Option<Vec3> {
    let c = mvp * at.extend(1.0);
    if c.w <= 0.0 {
        return None;
    }
    let n = c.truncate() / c.w;
    (n.x.abs() <= 1.0 && n.y.abs() <= 1.0 && n.z.abs() <= 1.0).then_some(n)
}

/// From normalized device coordinates to logical px, origin top left.
pub fn to_px(n: Vec3, size: (f32, f32)) -> (f32, f32) {
    (f32::midpoint(n.x, 1.0) * size.0, f32::midpoint(1.0, -n.y) * size.1)
}

/// Where `at` is on screen (logical px, origin top left), None if it isn't.
pub fn screen(at: Vec3, mvp: Mat4, size: (f32, f32)) -> Option<(f32, f32)> {
    ndc(at, mvp).map(|n| to_px(n, size))
}

/// The scene's point drawn at `px` (physical pixels from the viewport's
/// top left) with depth `depth` (0..1, as the depth buffer holds it):
/// through the inverse of the camera's projection and view, so it holds in
/// orthographic as in perspective. None on the background (depth 1).
pub(crate) fn unproject(cam: &Camera, px: (f32, f32), depth: f32) -> Option<Vec3> {
    if !(0.0..1.0).contains(&depth) {
        return None;
    }
    let vp = cam.viewport();
    let ndc = vec4(
        2.0 * px.0 / px_f32(vp.width) - 1.0,
        1.0 - 2.0 * px.1 / px_f32(vp.height),
        2.0 * depth - 1.0,
        1.0,
    );
    let p = (cam.projection() * cam.view()).invert()? * ndc;
    (p.w.abs() > f32::EPSILON).then(|| p.truncate() / p.w)
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        camera::{
            fixtures::cam,
            views::{FOV, set_ortho},
        },
        math::{InnerSpace, Viewport, Zero, degrees, vec3},
    };

    const SIZE: (f32, f32) = (200.0, 100.0);

    /// Looking down -Z at the origin from z = 10.
    fn mvp() -> Mat4 {
        let cam = Camera::new_perspective(
            Viewport::new_at_origo(200, 100),
            vec3(0.0, 0.0, 10.0),
            Vec3::zero(),
            Vec3::unit_y(),
            degrees(FOV),
            0.1,
            100.0,
        );
        cam.projection() * cam.view()
    }

    #[test]
    fn screen_is_top_left_logical_pixels() {
        let (x, y) = screen(vec3(0.0, 1.0, 0.0), mvp(), SIZE).unwrap();
        assert!((x - 100.0).abs() < 1e-3 && y < 50.0, "up in the world is up on screen: {x} {y}");
        assert!(screen(vec3(0.0, 0.0, 100.0), mvp(), SIZE).is_none());
    }

    #[test]
    fn unproject_center_hits_target() {
        // the origin's depth at the center pixel, as GL writes it: z of
        // the projected point mapped from -1..1 to 0..1
        for ortho in [false, true] {
            let mut c = cam();
            set_ortho(&mut c, ortho, FOV);
            let clip = c.projection() * c.view() * vec4(0.0, 0.0, 0.0, 1.0);
            let depth = f32::midpoint(clip.z / clip.w, 1.0);
            let p = unproject(&c, (400.0, 300.0), depth).unwrap();
            assert!(p.magnitude() < 1e-3, "ortho {ortho}: {p:?}");
            assert_eq!(unproject(&c, (400.0, 300.0), 1.0), None, "the background");
        }
        // off center and in front: a point back where it was
        let c = cam();
        let q = vec3(1.0, -3.0, 0.5);
        let clip = c.projection() * c.view() * q.extend(1.0);
        let ndc = clip.truncate() / clip.w;
        let px = (f32::midpoint(ndc.x, 1.0) * 800.0, f32::midpoint(1.0, -ndc.y) * 600.0);
        let p = unproject(&c, px, f32::midpoint(ndc.z, 1.0)).unwrap();
        assert!((p - q).magnitude() < 1e-3, "{p:?} not {q:?}");
    }
}

// }}}
