//! Camera maths: where a camera goes to show a box, its projection, orbit,
//! pan and zoom around its target, points to screen pixels and back, and the
//! view as text to copy and paste. No GL.

// ======================================== Sub-modules ======================================== {{{

pub(crate) mod copied;
pub(crate) mod navigate;
pub(crate) mod project;
pub(crate) mod views;

// }}}

// ========================================== Fixtures ========================================= {{{

/// What the tests of these modules share.
#[cfg(test)]
mod fixtures {
    use super::views::FOV;
    use crate::math::{Camera, InnerSpace, Vec3, Viewport, Zero, degrees, vec3};

    pub(crate) fn close(a: Vec3, b: Vec3) -> bool {
        (a - b).magnitude() < 1e-5
    }

    pub(crate) fn cam() -> Camera {
        let vp = Viewport::new_at_origo(800, 600);
        Camera::new_perspective(vp, vec3(0.0, -10.0, 0.0), Vec3::zero(), Vec3::unit_z(), degrees(FOV), 0.1, 100.0)
    }

    /// The height at the target as the projection has it.
    pub(crate) fn shown_height(cam: &Camera) -> f32 {
        2.0 / cam.projection().y.y
    }
}

// }}}
