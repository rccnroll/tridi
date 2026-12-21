//! Where a camera goes to show a box: the views along the axes and iso, how
//! big a box is, orthographic on and off, and the field of view's steps.

// ========================================== Imports ========================================== {{{

use crate::{
    math::{AxisAlignedBoundingBox, Camera, InnerSpace, Vec3, Viewport, degrees, vec3},
    render::px_f32,
};

// }}}

// ========================================= Constants ========================================= {{{

/// vertical field of view, degrees
pub const FOV: f32 = 45.0;

/// Field of view bounds and step, degrees.
pub(crate) const FOV_MIN: f32 = 10.0;

pub(crate) const FOV_MAX: f32 = 90.0;

pub(crate) const FOV_STEP: f32 = 5.0;

// }}}

// =========================================== Views =========================================== {{{

/// The views on 1, 3, 7 and 9, as Blender's numpad has them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Preset {
    Front,
    Right,
    Top,
    Iso,
}

/// A view's direction from the target to the eye and the camera's up, for
/// a scene whose up axis is `up` (+Z, or +Y for glTF). Front faces the
/// horizontal axis the iso view faces most; top looks down the up axis
/// with the front's far side at the top of the window.
pub(crate) fn view_dir(v: Preset, up: Vec3) -> (Vec3, Vec3) {
    let y_up = up.y > 0.5;
    match (v, y_up) {
        (Preset::Front, false) => (-Vec3::unit_y(), up),
        (Preset::Front, true) => (Vec3::unit_z(), up),
        (Preset::Right, _) => (Vec3::unit_x(), up),
        (Preset::Top, false) => (Vec3::unit_z(), Vec3::unit_y()),
        (Preset::Top, true) => (Vec3::unit_y(), -Vec3::unit_z()),
        (Preset::Iso, _) => (iso_dir(up), up),
    }
}

/// Half the diagonal of `bounds`: the scene's size.
pub(crate) fn radius(bounds: &AxisAlignedBoundingBox) -> f32 {
    ((bounds.max() - bounds.min()).magnitude() * 0.5).max(1e-3)
}

/// The default camera's side, from the scene's center: three-quarter from
/// the front-right, above, for a scene whose up axis is `up`.
pub(crate) fn iso_dir(up: Vec3) -> Vec3 {
    if up.y > 0.5 { vec3(1.0, 0.8, 1.0) } else { vec3(1.0, -1.0, 0.8) }.normalize()
}

/// Three-quarter view of `bounds` from the front-right, above, `up` its up
/// axis, as close as it can be with all eight corners on screen (and a
/// small margin).
#[cfg_attr(
    not(any(test, feature = "thumbnail")),
    expect(dead_code, reason = "a thumbnail frames its scene with it")
)]
pub(crate) fn iso(bounds: &AxisAlignedBoundingBox, up: Vec3, vp: Viewport) -> Camera {
    fit(bounds, vp, iso_dir(up), up, FOV)
}

/// The camera on the side `dir` points to from the center of `bounds` (a
/// unit vector), `cam_up` up and `fov` degrees of field of view, as close
/// as it can be with all eight corners on screen (and a small margin).
pub(crate) fn fit(bounds: &AxisAlignedBoundingBox, vp: Viewport, dir: Vec3, cam_up: Vec3, fov: f32) -> Camera {
    let right = cam_up.cross(dir).normalize();
    let up = dir.cross(right);
    let ty = (fov.to_radians() / 2.0).tan() / 1.08;
    let tx = ty * px_f32(vp.width) / px_f32(vp.height.max(1));
    let (lo, hi, radius) = (bounds.min(), bounds.max(), radius(bounds));
    let center = (lo + hi) * 0.5;
    let mut d = radius * 0.1;
    for i in 0..8 {
        let pick = |bit: usize, lo: f32, hi: f32| if i & bit == 0 { lo } else { hi };
        let v = vec3(pick(1, lo.x, hi.x), pick(2, lo.y, hi.y), pick(4, lo.z, hi.z)) - center;
        // the corner is at depth d - v·dir from the camera
        let z = v.dot(dir);
        d = d.max(z + v.dot(right).abs() / tx).max(z + v.dot(up).abs() / ty);
    }
    Camera::new_perspective(vp, center + dir * d, center, cam_up, degrees(fov), radius * 0.01, d + radius * 20.0)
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

/// The field of view `steps` of `FOV_STEP` wider (narrower if negative),
/// from the step nearest `fov`: on the 5° grid, within bounds, so it always
/// comes back to 45.
pub(crate) fn step_fov(fov: f32, steps: i32) -> f32 {
    // the whole range is 16 steps: more is as many
    let steps = i16::try_from(steps.clamp(-100, 100)).unwrap_or(0);
    (((fov / FOV_STEP).round() + f32::from(steps)) * FOV_STEP).clamp(FOV_MIN, FOV_MAX)
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        camera::fixtures::{cam, close, shown_height},
        math::{ProjectionType, Zero},
        render::view_height,
    };

    #[test]
    fn views_look_where_they_say() {
        let (z, y) = (Vec3::unit_z(), Vec3::unit_y());
        assert!(close(view_dir(Preset::Front, z).0, vec3(0.0, -1.0, 0.0)), "Z up: front from -Y");
        assert!(close(view_dir(Preset::Right, z).0, vec3(1.0, 0.0, 0.0)), "Z up: right from +X");
        let (dir, cam_up) = view_dir(Preset::Top, z);
        assert!(close(dir, z) && close(cam_up, y), "Z up: top from +Z, +Y up");
        assert!(close(view_dir(Preset::Front, y).0, z), "Y up: front from +Z");
        let (dir, cam_up) = view_dir(Preset::Top, y);
        assert!(close(dir, y) && close(cam_up, -z), "Y up: top from +Y, -Z up");
        assert!(close(view_dir(Preset::Iso, z).0, iso_dir(z)), "iso is the default camera");
    }

    #[test]
    fn ortho_keeps_framing() {
        let mut c = cam();
        let before = shown_height(&c) * 10.0;
        set_ortho(&mut c, true, FOV);
        let want = 2.0 * 10.0 * (FOV.to_radians() / 2.0).tan();
        assert!(
            (shown_height(&c) - want).abs() < 1e-3,
            "ortho height {} not {want}",
            shown_height(&c)
        );
        assert!((before - want).abs() < 1e-3, "perspective showed {before} at the target");
        assert!((view_height(&c) - want).abs() < 1e-3, "view_height {}", view_height(&c));
        assert!(close(c.target(), Vec3::zero()), "target moved");
        set_ortho(&mut c, false, FOV);
        assert!(
            matches!(c.projection_type(), ProjectionType::Perspective { .. }),
            "back to perspective"
        );
    }

    // the start's view is the fit along the iso side at the default fov
    #[test]
    fn iso_is_the_default_fit() {
        let bb = AxisAlignedBoundingBox::new_with_positions(&[vec3(0.0, 0.0, 0.0), vec3(1.0, 2.0, 3.0)]);
        let vp = Viewport::new_at_origo(800, 600);
        let (a, b) = (
            iso(&bb, Vec3::unit_z(), vp),
            fit(&bb, vp, iso_dir(Vec3::unit_z()), Vec3::unit_z(), FOV),
        );
        assert_eq!((a.position(), a.target(), a.z_far()), (b.position(), b.target(), b.z_far()));
        assert!((radius(&bb) - 14.0_f32.sqrt() / 2.0).abs() < 1e-6, "{}", radius(&bb));
    }

    // whole steps on the 5° grid, within bounds: back to 45 exactly
    #[test]
    fn fov_bounded() {
        assert_eq!(step_fov(88.0, 1), 90.0);
        assert_eq!(step_fov(12.0, -1), 10.0);
        assert_eq!(step_fov(45.0, 1), 50.0);
        assert_eq!(step_fov(step_fov(45.0, 1), -1), 45.0);
        // off the grid (a pasted view): the next step lands back on it
        assert_eq!(step_fov(46.3, -1), 40.0);
        assert_eq!(step_fov(46.3, 0), 45.0);
        assert_eq!((step_fov(45.0, 40), step_fov(45.0, -40)), (FOV_MAX, FOV_MIN));
    }
}

// }}}
