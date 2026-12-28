//! What's under the cursor: a cloud's point, or the mesh a surface point is on.

// ========================================== Imports ========================================== {{{

use super::Pick;
use crate::{
    camera::project::{ndc, to_px},
    file_id::FileId,
    math::{InnerSpace, Mat4, Vec3},
};

// }}}

// ========================================= Constants ========================================= {{{

/// How far past a mesh's bounding box (a share of its diagonal) a surface
/// pick still lands on it: the depth buffer's precision.
const BOX_SLACK: f32 = 1e-3;

// }}}

// =========================================== Find ============================================ {{{

/// The point under `cursor` among several files' clouds, each with its
/// pick radius: the closest to the eye wins. Returns the file and the
/// point's place in its cloud.
pub(super) fn under<'a, I: IntoIterator<Item = (FileId, &'a [[f32; 3]], f32)>>(
    clouds: I,
    mvp: Mat4,
    size: (f32, f32),
    cursor: (f32, f32),
) -> Option<(FileId, usize)> {
    clouds
        .into_iter()
        .filter_map(|(file, points, radius)| nearest(points, mvp, size, cursor, radius).map(|(i, z)| (file, i, z)))
        .min_by(|a, b| a.2.total_cmp(&b.2))
        .map(|(file, i, _)| (file, i))
}

/// The point under `cursor`: among those within `radius` of it on screen,
/// the one closest to the eye. Returns its place in `points` and its depth
/// (to compare with other files' picks; smaller is closer).
fn nearest(points: &[[f32; 3]], mvp: Mat4, size: (f32, f32), cursor: (f32, f32), radius: f32) -> Option<(usize, f32)> {
    let r2 = radius * radius;
    points
        .iter()
        .enumerate()
        .filter_map(|(i, p)| {
            let n = ndc(Vec3::from(*p), mvp)?;
            let (x, y) = to_px(n, size);
            let (dx, dy) = (x - cursor.0, y - cursor.1);
            (dx * dx + dy * dy <= r2).then_some((i, n.z))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
}

/// Shift + click on no cloud point, `at` the surface under the cursor: no
/// pick if no shown mesh's box holds it (it's a cloud's, or nothing); else
/// a pick without an index, its file the mesh whose box holds it when only
/// one does. `meshes` are the shown meshes, each file with its box's min
/// and max corners.
pub(super) fn surface<I: IntoIterator<Item = (FileId, Vec3, Vec3)>>(at: Vec3, meshes: I) -> Option<Pick> {
    let mut holding = meshes.into_iter().filter(|(_, lo, hi)| {
        let slack = (hi - lo).magnitude() * BOX_SLACK + f32::EPSILON;
        (0..3).all(|k| at[k] >= lo[k] - slack && at[k] <= hi[k] + slack)
    });
    let (first, ..) = holding.next()?;
    Some(Pick {
        file: holding.next().is_none().then_some(first),
        index: None,
        at,
    })
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        camera::views::FOV,
        math::{Camera, Viewport, Zero, degrees, vec3},
        pick::PICK_RADIUS,
    };

    const SIZE: (f32, f32) = (200.0, 100.0);
    const CENTER: (f32, f32) = (100.0, 50.0);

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
    fn picks_the_point_under_the_cursor() {
        let pts = [[0.0, 0.0, 0.0], [5.0, 0.0, 0.0]];
        assert_eq!(nearest(&pts, mvp(), SIZE, CENTER, PICK_RADIUS).map(|(i, _)| i), Some(0));
    }

    #[test]
    fn front_most_wins_within_the_radius() {
        // both on the line of sight; the second is closer to the eye
        let pts = [[0.0, 0.0, -1.0], [0.0, 0.0, 1.0]];
        assert_eq!(nearest(&pts, mvp(), SIZE, CENTER, PICK_RADIUS).map(|(i, _)| i), Some(1));
    }

    #[test]
    fn nothing_in_range_picks_nothing() {
        assert!(nearest(&[[0.0, 0.0, 0.0]], mvp(), SIZE, (10.0, 10.0), PICK_RADIUS).is_none());
    }

    #[test]
    fn behind_the_camera_is_never_picked() {
        assert!(nearest(&[[0.0, 0.0, 100.0]], mvp(), SIZE, CENTER, PICK_RADIUS).is_none());
    }

    // the surface's mesh: the one box that holds it; two that overlap
    // there, no file; none, no pick
    #[test]
    fn surface_picks_the_mesh_whose_box_holds_it() {
        let a = (FileId(2), vec3(0.0, 0.0, 0.0), vec3(1.0, 1.0, 1.0));
        let b = (FileId(5), vec3(0.5, 0.0, 0.0), vec3(2.0, 1.0, 1.0));
        let file = |at, meshes: &[(FileId, Vec3, Vec3)]| surface(at, meshes.iter().copied()).map(|p| p.file);
        assert_eq!(file(vec3(0.2, 0.5, 1.0), &[a, b]), Some(Some(FileId(2))));
        // just past the top face, within the depth's precision
        assert_eq!(file(vec3(1.8, 0.5, 1.0001), &[a, b]), Some(Some(FileId(5))));
        assert_eq!(file(vec3(0.7, 0.5, 0.5), &[a, b]), Some(None));
        assert_eq!(file(vec3(3.0, 0.5, 0.5), &[a, b]), None);
        assert_eq!(file(vec3(0.2, 0.5, 0.5), &[]), None);
        assert_eq!(
            surface(vec3(0.2, 0.5, 1.0), [a]).map(|p| (p.index, p.at)),
            Some((None, vec3(0.2, 0.5, 1.0)))
        );
    }

    #[test]
    fn across_files_the_front_most_wins() {
        let back = [[0.0, 0.0, -1.0]];
        let front = [[5.0, 0.0, 0.0], [0.0, 0.0, 1.0]];
        let clouds = [(FileId(0), &back[..], PICK_RADIUS), (FileId(3), &front[..], PICK_RADIUS)];
        assert_eq!(under(clouds, mvp(), SIZE, CENTER), Some((FileId(3), 1)));
    }
}

// }}}
