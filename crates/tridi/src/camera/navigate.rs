//! Orbit, pan and zoom around the camera's target: the mouse's, the H J K L
//! steps, and the orbit center a double click sets.

// ========================================== Imports ========================================== {{{

use three_d::{Event, MouseButton};

use crate::{
    math::{Camera, InnerSpace, MetricSpace, ProjectionType, Vec3},
    render::{px_f32, view_height},
    viewer::gestures::pans,
};

// }}}

// ========================================= Constants ========================================= {{{

/// Radians of orbit per logical pixel dragged.
const ORBIT_SPEED: f32 = 0.008;

/// Wheel zoom: the share of the distance one unit of wheel moves.
const ZOOM_SPEED: f32 = 0.01;

/// Degrees of orbit per H J K L press.
const ORBIT_STEP: f32 = 15.0;

/// Shift + H J K L pans this share of the view's height at the target.
const PAN_STEP: f32 = 0.1;

/// Zoom bounds, in scene radii: the closest stays above the near plane
/// (radius * 0.01), or zooming in clips everything.
pub(crate) const ZOOM_MIN: f32 = 0.05;

pub(crate) const ZOOM_MAX: f32 = 15.0;

// }}}

// ======================================== Navigation ========================================= {{{

/// Mouse navigation around the camera's target: left drag orbits, right or
/// middle drag (or shift + left) pans, the wheel zooms; the orbit turns
/// about the scene's `up`. three-d's `OrbitControl` has no pan and a fixed
/// target, so it's done here. In orthographic the wheel zooms as well:
/// three-d scales the height with the distance.
pub(crate) fn navigate(cam: &mut Camera, events: &mut [Event], dpr: f32, min: f32, max: f32, up: Vec3) {
    for e in events.iter_mut() {
        #[expect(clippy::wildcard_enum_match_arm, reason = "only the mouse moves the view")]
        match e {
            Event::MouseMotion {
                button: Some(b),
                delta,
                modifiers,
                handled,
                ..
            } if !*handled => {
                if pans(*b, modifiers.shift) {
                    // world units per logical pixel at the target's depth
                    let k = view_height(cam) * dpr / px_f32(cam.viewport().height);
                    // three-d's right is view x up, short when up isn't square to the view
                    let right = cam.right_direction().normalize();
                    let screen_up = right.cross(cam.view_direction()).normalize();
                    cam.translate((screen_up * delta.1 - right * delta.0) * k);
                } else if *b == MouseButton::Left {
                    orbit(cam, up, ORBIT_SPEED * delta.0, ORBIT_SPEED * delta.1);
                }
                *handled = true;
            }
            Event::MouseWheel { delta, handled, .. } if !*handled => {
                let (t, dist) = (cam.target(), cam.position().distance(cam.target()));
                cam.zoom_towards(t, dist * (1.0 - (-delta.1 * ZOOM_SPEED).exp()), min, max);
                *handled = true;
            }
            _ => {}
        }
    }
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

// ======================================= Orbit center ======================================== {{{

/// Orbits and zooms around `p` from now on: the target there, the camera
/// turned to it from where it stands. In orthographic the distance to the
/// target is the zoom, so the eye slides along the new line of sight to
/// keep it, and the scene keeps its size.
pub(crate) fn orbit_around(cam: &mut Camera, p: Vec3) {
    let (eye, dist) = (cam.position(), cam.position().distance(cam.target()));
    let to = p - eye;
    if to.magnitude2() <= f32::EPSILON * dist * dist {
        return;
    }
    let eye = if matches!(cam.projection_type(), ProjectionType::Orthographic { .. }) {
        p - to.normalize() * dist
    } else {
        eye
    };
    let up = cam.up();
    cam.set_view(eye, p, up);
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        camera::{
            fixtures::{cam, close, shown_height},
            views::{FOV, Preset, iso_dir, set_ortho, view_dir},
        },
        math::{Viewport, Zero, degrees, vec3},
    };
    use three_d::{Modifiers, PhysicalPoint};

    fn motion(button: MouseButton, delta: (f32, f32)) -> Event {
        Event::MouseMotion {
            button: Some(button),
            delta,
            position: PhysicalPoint { x: 0.0, y: 0.0 },
            modifiers: Modifiers::default(),
            handled: false,
        }
    }

    #[test]
    fn pan_orbit_zoom() {
        let vp = Viewport::new_at_origo(800, 600);
        let mut cam = Camera::new_perspective(vp, vec3(0.0, -10.0, 0.0), Vec3::zero(), Vec3::unit_z(), degrees(FOV), 0.1, 100.0);
        // pan: target and camera move together, the distance stays
        navigate(
            &mut cam,
            &mut [motion(MouseButton::Right, (100.0, 0.0))],
            1.0,
            1.0,
            50.0,
            Vec3::unit_z(),
        );
        assert!(cam.target().x < -0.5, "right drag moves the view: target {:?}", cam.target());
        assert!((cam.position().distance(cam.target()) - 10.0).abs() < 1e-3);
        // orbit: around the (new) target, same distance
        let t = cam.target();
        navigate(
            &mut cam,
            &mut [motion(MouseButton::Left, (50.0, 20.0))],
            1.0,
            1.0,
            50.0,
            Vec3::unit_z(),
        );
        assert!((cam.target() - t).magnitude() < 1e-4 && (cam.position().distance(t) - 10.0).abs() < 1e-3);
        // zoom: never closer than min
        for _ in 0..50 {
            let wheel = Event::MouseWheel {
                delta: (0.0, 500.0),
                position: PhysicalPoint { x: 0.0, y: 0.0 },
                modifiers: Modifiers::default(),
                handled: false,
            };
            navigate(&mut cam, &mut [wheel], 1.0, 1.0, 50.0, Vec3::unit_z());
        }
        assert!(cam.position().distance(cam.target()) >= 1.0 - 1e-3);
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
        let (dir, cam_up) = view_dir(Preset::Top, Vec3::unit_z());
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
        assert!(
            (c.target().magnitude() - h * PAN_STEP).abs() < 1e-4,
            "moved {}",
            c.target().magnitude()
        );
        assert!(c.target().x < 0.0, "as a drag right, the view goes left");
        // a camera whose up isn't square to the view (iso, Z up): still a
        // tenth, sideways and up
        let iso = iso_dir(Vec3::unit_z()) * 10.0;
        for (dx, dy) in [(1.0, 0.0), (0.0, 1.0)] {
            c.set_view(iso, Vec3::zero(), Vec3::unit_z());
            let h = view_height(&c);
            pan_step(&mut c, dx, dy);
            let moved = c.target().magnitude();
            assert!(
                (moved - h * PAN_STEP).abs() < 1e-4,
                "({dx}, {dy}) moved {moved}, not {}",
                h * PAN_STEP
            );
        }
    }

    #[test]
    fn orbit_center_keeps_the_eye() {
        let mut c = cam();
        let p = vec3(1.0, -2.0, 0.5);
        orbit_around(&mut c, p);
        assert!(
            close(c.position(), vec3(0.0, -10.0, 0.0)) && close(c.target(), p),
            "{:?}",
            c.position()
        );
        // in ortho the distance is the zoom: kept, the eye on the new line of sight
        let mut c = cam();
        set_ortho(&mut c, true, FOV);
        let h = view_height(&c);
        orbit_around(&mut c, p);
        assert!(
            close(c.target(), p) && (view_height(&c) - h).abs() < 1e-3,
            "height {} from {h}",
            view_height(&c)
        );
    }
}

// }}}
