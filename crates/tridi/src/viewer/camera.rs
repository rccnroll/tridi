//! The camera keys: views along the axes, orthographic on and off, steps
//! of orbit, pan and field of view; the orbit center a double click sets,
//! and the view as text to copy and paste.

// ========================================== Imports ========================================== {{{

use std::time::{Duration, Instant};
use three_d::{RenderTarget, ScissorBox};

use crate::{
    math::{Camera, InnerSpace, MetricSpace, ProjectionType, SquareMatrix, Vec3, Viewport, degrees, vec3, vec4},
    render::{
        framing::{iso_dir, view_height},
        px_f32,
    },
};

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

/// The field of view `steps` of `FOV_STEP` wider (narrower if negative),
/// from the step nearest `fov`: on the 5° grid, within bounds, so it always
/// comes back to 45.
pub(crate) fn step_fov(fov: f32, steps: i32) -> f32 {
    // the whole range is 16 steps: more is as many
    let steps = i16::try_from(steps.clamp(-100, 100)).unwrap_or(0);
    (((fov / FOV_STEP).round() + f32::from(steps)) * FOV_STEP).clamp(FOV_MIN, FOV_MAX)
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

/// Two clicks this close in time and space (logical pixels) are a double click.
const DOUBLE_TIME: Duration = Duration::from_millis(400);

const DOUBLE_SLACK: f32 = 4.0;

/// The depth read around a double click: this many pixels each way, a box
/// 5 pixels a side, so a click between a sparse cloud's points still lands
/// on one.
const DEPTH_REACH: i32 = 2;

/// Whether a click at `at` now, after the click `prev` (when and where),
/// makes a double click: within 400 ms and 4 pixels.
pub(crate) fn is_double(prev: Option<(Instant, (f32, f32))>, now: Instant, at: (f32, f32)) -> bool {
    prev.is_some_and(|(t, (x, y))| now.saturating_duration_since(t) <= DOUBLE_TIME && (at.0 - x).hypot(at.1 - y) <= DOUBLE_SLACK)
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

/// The depth of the scene around `px` (physical pixels from the top left)
/// in `target`, `vp` big: the sample closest to `px` within `DEPTH_REACH`
/// that isn't background, with its pixel's center. None if the whole box
/// is background.
pub(crate) fn depth_at(target: &RenderTarget, vp: Viewport, px: (f32, f32)) -> Option<((f32, f32), f32)> {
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

// ======================================== Copied view ======================================== {{{

/// A view: eye, target, up, field of view (degrees) and orthographic.
pub(crate) type ViewSpec = (Vec3, Vec3, Vec3, f32, bool);

/// The view as one line a person can read and paste back, e.g.
/// `tridi view eye=1.000,2.000,3.000 target=0.000,0.000,0.000 up=0.000,0.000,1.000 fov=45.0 ortho=false`.
pub(crate) fn view_text(cam: &Camera, fov: f32, ortho: bool) -> String {
    let v = |p: Vec3| format!("{:.3},{:.3},{:.3}", p.x, p.y, p.z);
    format!(
        "tridi view eye={} target={} up={} fov={fov:.1} ortho={ortho}",
        v(cam.position()),
        v(cam.target()),
        v(cam.up())
    )
}

/// A view from `view_text`'s line (spaces around it allowed); None for
/// anything else, or a view the camera can't take: the eye on the target,
/// the up along the line of sight.
pub(crate) fn parse_view(s: &str) -> Option<ViewSpec> {
    let mut words = s.split_whitespace();
    if words.next()? != "tridi" || words.next()? != "view" {
        return None;
    }
    let mut field = |key: &str| words.next()?.strip_prefix(key)?.strip_prefix('=');
    let num = |t: &str| t.parse::<f32>().ok().filter(|v| v.is_finite());
    let vector = |t: &str| {
        let mut xyz = t.split(',');
        let v = vec3(num(xyz.next()?)?, num(xyz.next()?)?, num(xyz.next()?)?);
        xyz.next().is_none().then_some(v)
    };
    let (eye, target, up) = (vector(field("eye")?)?, vector(field("target")?)?, vector(field("up")?)?);
    let fov = num(field("fov")?)?;
    let ortho = field("ortho")?.parse::<bool>().ok()?;
    if words.next().is_some() {
        return None;
    }
    let dir = target - eye;
    let square = up.cross(dir).magnitude2() > 1e-12 * up.magnitude2() * dir.magnitude2();
    (dir.magnitude2() > 0.0 && square).then_some((eye, target, up, fov, ortho))
}

/// Puts `cam` on `view`, its field of view kept within bounds (returned);
/// the far plane pushed out, if need be, to see a scene `radius` big from
/// the new eye, as the framing does.
pub(crate) fn apply_view(cam: &mut Camera, view: ViewSpec, radius: f32) -> f32 {
    let (eye, target, up, fov, ortho) = view;
    let fov = fov.clamp(FOV_MIN, FOV_MAX);
    let (near, far) = (cam.z_near(), cam.z_far().max(eye.distance(target) + radius * 20.0));
    cam.set_perspective_projection(degrees(fov), near, far);
    cam.set_view(eye, target, up);
    set_ortho(cam, ortho, fov);
    fov
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{math::Zero, render::FOV, viewer::navigate::navigate};
    use three_d::{Event, Modifiers, PhysicalPoint};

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

    #[test]
    fn view_text_round_trips() {
        for ortho in [false, true] {
            let mut c = cam();
            c.set_view(vec3(1.0, -2.0, 3.0), vec3(0.5, 0.25, -1.0), Vec3::unit_z());
            set_ortho(&mut c, ortho, 37.5);
            let text = view_text(&c, 37.5, ortho);
            assert!(!text.contains('\n'), "{text}");
            let (eye, target, up, fov, back) = parse_view(&format!("{text}\n")).unwrap();
            assert!((eye - c.position()).magnitude() < 1e-3, "{text}");
            assert!((target - c.target()).magnitude() < 1e-3, "{text}");
            assert!((up - c.up()).magnitude() < 1e-3, "{text}");
            assert!((fov - 37.5).abs() < 1e-3 && back == ortho, "{text}");
            // on another camera, the same view: ortho's height too
            let mut pasted = cam();
            apply_view(&mut pasted, (eye, target, up, fov, back), 1.0);
            let (want, got) = (c.projection() * c.view(), pasted.projection() * pasted.view());
            assert!((0..4).all(|i| (want[i] - got[i]).magnitude() < 1e-3), "{want:?}\n{got:?}");
        }
        let line = "tridi view eye=1.000,2.000,3.000 target=0.000,0.000,0.000 up=0.000,0.000,1.000 fov=45.0 ortho=false";
        let mut c = cam();
        c.set_view(vec3(1.0, 2.0, 3.0), Vec3::zero(), Vec3::unit_z());
        assert_eq!(view_text(&c, 45.0, false), line);
    }

    #[test]
    fn view_text_rejects_garbage() {
        for s in [
            "",
            "hello",
            "tridi view eye=1,2",
            "tridi view eye=a,b,c target=0,0,0 up=0,0,1 fov=45 ortho=false",
            "tridi view eye=1,2,3 target=0,0,0 up=0,0,1 fov=45 ortho=maybe",
            "tridi view eye=1,2,3 target=0,0,0 up=0,0,1 fov=NaN ortho=false",
            "tridi view eye=1,2,3,4 target=0,0,0 up=0,0,1 fov=45 ortho=false",
            "tridi view eye=1,2,3 target=0,0,0 up=0,0,1 fov=45 ortho=false more",
            // no direction to look, no up to keep
            "tridi view eye=0,0,0 target=0,0,0 up=0,0,1 fov=45 ortho=false",
            "tridi view eye=0,0,3 target=0,0,0 up=0,0,1 fov=45 ortho=false",
        ] {
            assert!(parse_view(s).is_none(), "{s}");
        }
    }

    #[test]
    fn double_click_window() {
        let t = Instant::now();
        let ms = Duration::from_millis;
        assert!(is_double(Some((t, (10.0, 10.0))), t + ms(300), (12.0, 10.0)));
        assert!(!is_double(Some((t, (10.0, 10.0))), t + ms(500), (10.0, 10.0)));
        assert!(!is_double(Some((t, (10.0, 10.0))), t + ms(300), (20.0, 10.0)));
        assert!(!is_double(None, t, (10.0, 10.0)));
    }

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
    // the depth a double click reads, on llvmpipe: a sparse grid of points
    // on z = 0, the view's center on its middle; the point read back lies on
    // the grid, near the middle, in perspective and in orthographic
    #[cfg(feature = "thumbnail")]
    #[test]
    fn depth_read_unprojects_on_llvmpipe() {
        use crate::{
            file_id::FileId,
            render::{Input, PointsIn, Scene, Shade, Style, framing::iso, headless},
            test_support::llvmpipe,
        };
        use three_d::{ClearState, DepthTexture2D, Interpolation, Texture2D, Wrapping};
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
            let (px, d) = depth_at(&target, vp, (128.0, 128.0)).expect("no point around the center");
            let p = unproject(&cam, px, d).unwrap();
            assert!(p.z.abs() < 0.02 && p.x.abs() < 0.08 && p.y.abs() < 0.08, "ortho {ortho}: {p:?}");
            assert_eq!(depth_at(&target, vp, (1.0, 1.0)), None, "ortho {ortho}: the corner is background");
        }
    }
}

// }}}
