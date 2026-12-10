//! The camera keys: views along the axes, orthographic on and off, steps
//! of orbit, pan and field of view.

// ========================================== Imports ========================================== {{{

use three_d::{Camera, InnerSpace, MetricSpace, Vec3, degrees};
use three_d_asset::ProjectionType;

use crate::render::iso_dir;

// }}}

// ========================================= Constants ========================================= {{{

/// Field of view bounds and step, degrees.
pub(crate) const FOV_MIN: f32 = 10.0;

pub(crate) const FOV_MAX: f32 = 90.0;

pub(crate) const FOV_STEP: f32 = 5.0;

/// Degrees of orbit per H J K L press.
const ORBIT_STEP: f32 = 15.0;

/// Shift + H J K L pans this share of the view's height at the target.
const PAN_STEP: f32 = 0.1;

// }}}

// =========================================== Views =========================================== {{{

/// The views on 1, 3, 7 and 9, as Blender's numpad has them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum View {
    Front,
    Right,
    Top,
    Iso,
}

/// A view's direction from the target to the eye and the camera's up, for
/// a scene whose up axis is `up` (+Z, or +Y for glTF). Front faces the
/// horizontal axis the iso view faces most; top looks down the up axis
/// with the front's far side at the top of the window.
pub(crate) fn view_dir(v: View, up: Vec3) -> (Vec3, Vec3) {
    let y_up = up.y > 0.5;
    match (v, y_up) {
        (View::Front, false) => (-Vec3::unit_y(), up),
        (View::Front, true) => (Vec3::unit_z(), up),
        (View::Right, _) => (Vec3::unit_x(), up),
        (View::Top, false) => (Vec3::unit_z(), Vec3::unit_y()),
        (View::Top, true) => (Vec3::unit_y(), -Vec3::unit_z()),
        (View::Iso, _) => (iso_dir(up), up),
    }
}

// }}}

// ======================================== Projection ========================================= {{{

/// Orthographic on or off with the field of view `fov` (degrees): the same
/// target, and at the target the same height as the perspective shows.
/// three-d scales an orthographic height by the distance to the target, so
/// the wheel zooms in orthographic as it does in perspective.
pub(crate) fn set_ortho(cam: &mut Camera, on: bool, fov: f32) {
    let (near, far) = (cam.z_near(), cam.z_far());
    if on {
        cam.set_orthographic_projection(2.0 * (fov.to_radians() / 2.0).tan(), near, far);
    } else {
        cam.set_perspective_projection(degrees(fov), near, far);
    }
}

/// The height the camera shows at its target, world units: what a pixel
/// of drag or a pan step moves.
pub(crate) fn view_height(cam: &Camera) -> f32 {
    let dist = cam.position().distance(cam.target());
    match *cam.projection_type() {
        ProjectionType::Orthographic { height } => dist * height,
        ProjectionType::Perspective { field_of_view_y } | ProjectionType::Planar { field_of_view_y } => {
            2.0 * dist * (field_of_view_y.0 / 2.0).tan()
        }
    }
}

/// The field of view `by` degrees wider (narrower if negative), within bounds.
pub(crate) fn step_fov(fov: f32, by: f32) -> f32 {
    (fov + by).clamp(FOV_MIN, FOV_MAX)
}

// }}}

// ======================================= Orbit and pan ======================================= {{{

/// Orbits around the target, `x` radians about the scene's `up` axis and
/// `y` about the camera's right, as three-d's `rotate_around_with_fixed_up`
/// but with the scene's up rather than the camera's: after the top view
/// the camera's up is a horizontal axis, and a drag would tumble the scene.
/// The camera's up turns with it, so the up axis itself is no dead end; a
/// tilt that would cross it is refused, as three-d's is.
pub(crate) fn orbit(cam: &mut Camera, up: Vec3, x: f32, y: f32) {
    let t = cam.target();
    let (pos, cam_up) = (cam.position() - t, cam.up());
    let rodrigues = |v: Vec3, k: Vec3, a: f32| v * a.cos() + k.cross(v) * a.sin() + k * k.dot(v) * (1.0 - a.cos());
    let k = up.normalize();
    let (pos, cam_up) = (rodrigues(pos, k, -x), rodrigues(cam_up, k, -x));
    let right = (-pos).cross(cam_up).normalize();
    let (tilted, tilted_up) = (rodrigues(pos, right, -y), rodrigues(cam_up, right, -y));
    // over the top the eye's side flips: upside down, refused (landing on
    // the top, give or take rounding, is not over it)
    let side = |p: Vec3| p - k * k.dot(p);
    let (pos, cam_up) = if side(tilted).dot(side(pos)) >= -1e-6 * pos.magnitude2() {
        (tilted, tilted_up)
    } else {
        (pos, cam_up)
    };
    cam.set_view(t + pos, t, cam_up);
}

/// An H J K L step of orbit: `dx`, `dy` steps as a drag right and down.
pub(crate) fn orbit_step(cam: &mut Camera, up: Vec3, dx: f32, dy: f32) {
    let a = ORBIT_STEP.to_radians();
    orbit(cam, up, a * dx, a * dy);
}

/// A Shift + H J K L step of pan: `dx`, `dy` steps as a drag right and
/// down, each a tenth of the view's height.
pub(crate) fn pan_step(cam: &mut Camera, dx: f32, dy: f32) {
    let k = PAN_STEP * view_height(cam);
    let right = cam.right_direction().normalize();
    let up = right.cross(cam.view_direction()).normalize();
    cam.translate((up * dy - right * dx) * k);
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FOV;
    use crate::viewer::navigate::navigate;
    use three_d::{Event, Modifiers, PhysicalPoint, Viewport, Zero, vec3};

    fn close(a: Vec3, b: Vec3) -> bool {
        (a - b).magnitude() < 1e-5
    }

    fn cam() -> Camera {
        let vp = Viewport::new_at_origo(800, 600);
        Camera::new_perspective(vp, vec3(0.0, -10.0, 0.0), Vec3::zero(), Vec3::unit_z(), degrees(FOV), 0.1, 100.0)
    }

    /// The height at the target as the projection has it.
    fn shown_height(cam: &Camera) -> f32 {
        2.0 / cam.projection().y.y
    }

    #[test]
    fn views_look_where_they_say() {
        let (z, y) = (Vec3::unit_z(), Vec3::unit_y());
        assert!(close(view_dir(View::Front, z).0, vec3(0.0, -1.0, 0.0)), "Z up: front from -Y");
        assert!(close(view_dir(View::Right, z).0, vec3(1.0, 0.0, 0.0)), "Z up: right from +X");
        let (dir, cam_up) = view_dir(View::Top, z);
        assert!(close(dir, z) && close(cam_up, y), "Z up: top from +Z, +Y up");
        assert!(close(view_dir(View::Front, y).0, z), "Y up: front from +Z");
        let (dir, cam_up) = view_dir(View::Top, y);
        assert!(close(dir, y) && close(cam_up, -z), "Y up: top from +Y, -Z up");
        assert!(close(view_dir(View::Iso, z).0, iso_dir(z)), "iso is the default camera");
    }

    #[test]
    fn ortho_keeps_framing() {
        let mut c = cam();
        let before = shown_height(&c) * 10.0;
        set_ortho(&mut c, true, FOV);
        let want = 2.0 * 10.0 * (FOV.to_radians() / 2.0).tan();
        assert!((shown_height(&c) - want).abs() < 1e-3, "ortho height {} not {want}", shown_height(&c));
        assert!((before - want).abs() < 1e-3, "perspective showed {before} at the target");
        assert!((view_height(&c) - want).abs() < 1e-3, "view_height {}", view_height(&c));
        assert!(close(c.target(), Vec3::zero()), "target moved");
        set_ortho(&mut c, false, FOV);
        assert!(matches!(c.projection_type(), ProjectionType::Perspective { .. }), "back to perspective");
    }

    #[test]
    fn zoom_in_ortho_shrinks_height() {
        let mut c = cam();
        set_ortho(&mut c, true, FOV);
        let before = shown_height(&c);
        let wheel = Event::MouseWheel {
            delta: (0.0, 100.0),
            position: PhysicalPoint { x: 0.0, y: 0.0 },
            modifiers: Modifiers::default(),
            handled: false,
        };
        navigate(&mut c, &mut [wheel], 1.0, 1.0, 50.0, Vec3::unit_z());
        assert!(shown_height(&c) < before * 0.9, "height {} from {before}", shown_height(&c));
        assert!(matches!(c.projection_type(), ProjectionType::Orthographic { .. }), "still ortho");
    }

    #[test]
    fn fov_bounded() {
        assert!((step_fov(88.0, 5.0) - 90.0).abs() < f32::EPSILON, "{}", step_fov(88.0, 5.0));
        assert!((step_fov(12.0, -5.0) - 10.0).abs() < f32::EPSILON, "{}", step_fov(12.0, -5.0));
        assert!((step_fov(45.0, FOV_STEP) - 50.0).abs() < f32::EPSILON, "{}", step_fov(45.0, FOV_STEP));
    }

    #[test]
    fn orbit_step_keeps_distance() {
        let mut c = cam();
        let eye = c.position();
        orbit_step(&mut c, Vec3::unit_z(), 1.0, 0.0);
        assert!((c.position().distance(Vec3::zero()) - 10.0).abs() < 1e-3, "distance changed");
        assert!(!close(c.position(), eye), "eye didn't move");
        assert!(close(c.target(), Vec3::zero()), "target moved");
        // about the up axis: the height stays
        assert!(c.position().z.abs() < 1e-4, "a sideways step rose to {}", c.position().z);
    }

    #[test]
    fn orbit_after_top_turns_about_up() {
        // from the top view, a sideways step spins about Z: the eye stays on top
        let mut c = cam();
        let (dir, cam_up) = view_dir(View::Top, Vec3::unit_z());
        c.set_view(dir * 10.0, Vec3::zero(), cam_up);
        orbit_step(&mut c, Vec3::unit_z(), 1.0, 0.0);
        assert!(close(c.position(), vec3(0.0, 0.0, 10.0)), "tumbled to {:?}", c.position());
        // a tilt leaves the top, the opposite one comes back, over it is refused
        orbit_step(&mut c, Vec3::unit_z(), 0.0, 1.0);
        let (off, off_up) = (c.position(), c.up());
        assert!((off.z - 10.0 * ORBIT_STEP.to_radians().cos()).abs() < 1e-3, "tilted to {off:?}");
        orbit_step(&mut c, Vec3::unit_z(), 0.0, -1.0);
        assert!(close(c.position(), vec3(0.0, 0.0, 10.0)), "not back on top: {:?}", c.position());
        c.set_view(off, Vec3::zero(), off_up);
        orbit_step(&mut c, Vec3::unit_z(), 0.0, -2.0);
        assert!(close(c.position(), off), "crossed the top: {:?}", c.position());
    }

    #[test]
    fn pan_step_is_a_tenth() {
        let mut c = cam();
        let h = view_height(&c);
        pan_step(&mut c, 1.0, 0.0);
        assert!((c.target().magnitude() - h * PAN_STEP).abs() < 1e-4, "moved {}", c.target().magnitude());
        assert!(c.target().x < 0.0, "as a drag right, the view goes left");
        // a camera whose up isn't square to the view (iso, Z up): still a
        // tenth, sideways and up
        let iso = iso_dir(Vec3::unit_z()) * 10.0;
        for (dx, dy) in [(1.0, 0.0), (0.0, 1.0)] {
            c.set_view(iso, Vec3::zero(), Vec3::unit_z());
            let h = view_height(&c);
            pan_step(&mut c, dx, dy);
            let moved = c.target().magnitude();
            assert!((moved - h * PAN_STEP).abs() < 1e-4, "({dx}, {dy}) moved {moved}, not {}", h * PAN_STEP);
        }
    }
}

// }}}
