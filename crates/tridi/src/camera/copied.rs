//! The view as text to copy and paste.

// ========================================== Imports ========================================== {{{

use super::views::{FOV_MAX, FOV_MIN, set_ortho};
use crate::math::{Camera, InnerSpace, MetricSpace, Vec3, degrees, vec3};

// }}}

// ======================================== Copied view ======================================== {{{

/// A view: eye, target, up, field of view (degrees) and orthographic.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ViewSpec {
    pub(crate) eye: Vec3,
    pub(crate) target: Vec3,
    pub(crate) up: Vec3,
    pub(crate) fov: f32,
    pub(crate) ortho: bool,
}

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
    (dir.magnitude2() > 0.0 && square).then_some(ViewSpec {
        eye,
        target,
        up,
        fov,
        ortho,
    })
}

/// Puts `cam` on `view`, its field of view kept within bounds (returned);
/// the far plane pushed out, if need be, to see a scene `radius` big from
/// the new eye, as the framing does.
pub(crate) fn apply_view(cam: &mut Camera, view: ViewSpec, radius: f32) -> f32 {
    let ViewSpec {
        eye,
        target,
        up,
        fov,
        ortho,
    } = view;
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
    use crate::{camera::fixtures::cam, math::Zero};

    #[test]
    fn view_text_round_trips() {
        for ortho in [false, true] {
            let mut c = cam();
            c.set_view(vec3(1.0, -2.0, 3.0), vec3(0.5, 0.25, -1.0), Vec3::unit_z());
            set_ortho(&mut c, ortho, 37.5);
            let text = view_text(&c, 37.5, ortho);
            assert!(!text.contains('\n'), "{text}");
            let ViewSpec {
                eye,
                target,
                up,
                fov,
                ortho: back,
            } = parse_view(&format!("{text}\n")).unwrap();
            assert!((eye - c.position()).magnitude() < 1e-3, "{text}");
            assert!((target - c.target()).magnitude() < 1e-3, "{text}");
            assert!((up - c.up()).magnitude() < 1e-3, "{text}");
            assert!((fov - 37.5).abs() < 1e-3 && back == ortho, "{text}");
            // on another camera, the same view: ortho's height too
            let mut pasted = cam();
            apply_view(
                &mut pasted,
                ViewSpec {
                    eye,
                    target,
                    up,
                    fov,
                    ortho: back,
                },
                1.0,
            );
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
}

// }}}
