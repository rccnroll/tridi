//! What render's GL tests share: a context on llvmpipe, a mesh from a file,
//! and cameras.

// ========================================== Imports ========================================== {{{

use std::path::Path;
use three_d_asset::{AxisAlignedBoundingBox, Camera, InnerSpace, Model, SquareMatrix, Vec3, Viewport, degrees, io::load, vec3, vec4};

use super::{Offscreen, Scene, pin_llvmpipe, px_f32};

// }}}

// ============================================ GL ============================================= {{{

/// Offscreen GL on llvmpipe, GPU or not.
pub(super) fn on_llvmpipe() -> Offscreen {
    pin_llvmpipe().unwrap();
    Offscreen::new().unwrap()
}

/// The box glb's mesh.
pub(super) fn the_box() -> Model {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/data/open3d_box.glb");
    load(&[path]).unwrap().deserialize("").unwrap()
}

// }}}

// ========================================== Cameras ========================================== {{{

/// vertical field of view, degrees
pub(super) const FOV: f32 = 45.0;

/// Three-quarter view of `bounds` from the front-right, above, `up` its up
/// axis: all eight corners on screen, with a small margin.
pub(super) fn iso(bounds: &AxisAlignedBoundingBox, up: Vec3, vp: Viewport) -> Camera {
    let dir = if up.y > 0.5 { vec3(1.0, 0.8, 1.0) } else { vec3(1.0, -1.0, 0.8) }.normalize();
    let right = up.cross(dir).normalize();
    let above = dir.cross(right);
    let ty = (FOV.to_radians() / 2.0).tan() / 1.08;
    let tx = ty * px_f32(vp.width) / px_f32(vp.height);
    let (lo, hi) = (bounds.min(), bounds.max());
    let center = (lo + hi) * 0.5;
    let radius = ((hi - lo).magnitude() * 0.5).max(1e-3);
    let mut d = radius * 0.1;
    for x in [lo.x, hi.x] {
        for y in [lo.y, hi.y] {
            for z in [lo.z, hi.z] {
                let v = vec3(x, y, z) - center;
                let depth = v.dot(dir);
                d = d.max(depth + v.dot(right).abs() / tx).max(depth + v.dot(above).abs() / ty);
            }
        }
    }
    Camera::new_perspective(vp, center + dir * d, center, up, degrees(FOV), radius * 0.01, d + radius * 20.0)
}

/// `scene` framed as a thumbnail is.
pub(super) fn framed(scene: &Scene) -> impl Fn(Viewport) -> Camera + '_ {
    |vp| iso(&scene.bounds(), scene.up(), vp)
}

/// Orthographic on or off, as high at the target as `fov` degrees show.
pub(super) fn set_ortho(cam: &mut Camera, on: bool, fov: f32) {
    let (near, far) = (cam.z_near(), cam.z_far());
    if on {
        cam.set_orthographic_projection(2.0 * (fov.to_radians() / 2.0).tan(), near, far);
    } else {
        cam.set_perspective_projection(degrees(fov), near, far);
    }
}

/// The scene's point drawn at `px`, from the top left, with depth `depth`.
pub(super) fn unproject(cam: &Camera, px: (f32, f32), depth: f32) -> Option<Vec3> {
    let vp = cam.viewport();
    let ndc = vec4(
        2.0 * px.0 / px_f32(vp.width) - 1.0,
        1.0 - 2.0 * px.1 / px_f32(vp.height),
        2.0 * depth - 1.0,
        1.0,
    );
    let p = (cam.projection() * cam.view()).invert()? * ndc;
    Some(p.truncate() / p.w)
}

// }}}
