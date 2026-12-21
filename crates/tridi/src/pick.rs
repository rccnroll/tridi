//! Picking a cloud's point, or a mesh's surface, with the mouse: which point
//! is under the cursor, which mesh a surface point is on, where a pick lands
//! on screen, the line it prints on stdout, and what the picks panel shows
//! and copies.

// ========================================== Imports ========================================== {{{

use crate::{
    file_id::FileId,
    math::{InnerSpace, Mat4, Vec3},
};
use std::ops::Range;

// }}}

// ========================================= Constants ========================================= {{{

/// A press and release closer than this (logical px) is a click, not a drag.
pub const CLICK_SLOP: f32 = 4.0;

/// How far from the cursor (logical px) a point can be and still be picked;
/// the viewer widens it to half the drawn point size.
pub const PICK_RADIUS: f32 = 6.0;

// }}}

// =========================================== Pick ============================================ {{{

/// How far past a mesh's bounding box (a share of its diagonal) a surface
/// pick still lands on it: the depth buffer's precision.
const BOX_SLACK: f32 = 1e-3;

/// A picked point: its file, its record in that file, and where it is. A
/// mesh's surface has no record, and its file is None when the meshes' boxes
/// there overlap.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pick {
    pub file: Option<FileId>,
    pub index: Option<usize>,
    pub at: Vec3,
}

/// What a pick or a removal prints: `picked #48213 1.234 -0.45 2.1 path`,
/// the path last so spaces in it don't split it. A point with no record in
/// a file (a mesh's surface, a point of a sample) is `#-`; no path, no
/// trailing space.
pub fn line(event: &str, p: &Pick, path: &str) -> String {
    let index = p.index.map_or_else(|| "-".to_owned(), |i| i.to_string());
    let l = format!("{event} #{index} {} {} {}", p.at.x, p.at.y, p.at.z);
    if path.is_empty() { l } else { format!("{l} {path}") }
}

/// The path a pick's line names: its file's, as `given` says (the path as
/// given on the command line); empty without a file, or one `given` doesn't know.
pub fn path_of<'a, F: Fn(FileId) -> Option<&'a str>>(p: &Pick, given: F) -> &'a str {
    p.file.and_then(given).unwrap_or("")
}

/// What the clipboard gets: each pick's stdout line, in pick order, `given`
/// each file's path as given on the command line.
pub fn copy<'a, F: Fn(FileId) -> Option<&'a str>>(picks: &[Pick], given: F) -> String {
    picks.iter().map(|p| line("picked", p, path_of(p, &given)) + "\n").collect()
}

/// Shift + click on no cloud point, `at` the surface under the cursor: no
/// pick if no shown mesh's box holds it (it's a cloud's, or nothing); else
/// a pick without an index, its file the mesh whose box holds it when only
/// one does. `meshes` are the shown meshes, each file with its box's min
/// and max corners.
pub fn surface<I: IntoIterator<Item = (FileId, Vec3, Vec3)>>(at: Vec3, meshes: I) -> Option<Pick> {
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

/// A pick as the picks panel shows it, numbered `n` like its marker: the
/// number, the index in the file, x, y and z, and how far it is from the
/// pick before it (`prev`), in the file's units, a column each.
pub fn row(n: usize, p: &Pick, prev: Option<&Pick>) -> [String; 6] {
    let delta = prev.map_or_else(String::new, |q| format!("Δ {:.3}", (p.at - q.at).magnitude()));
    [
        n.to_string(),
        p.index.map_or_else(|| "–".to_owned(), |i| format!("#{i}")),
        p.at.x.to_string(),
        p.at.y.to_string(),
        p.at.z.to_string(),
        delta,
    ]
}

/// The picks the panel shows out of `len`, at most `max` from `top`, or the
/// last `max` when `top` is None (it follows the newest).
pub fn shown(len: usize, top: Option<usize>, max: usize) -> Range<usize> {
    let last = len.saturating_sub(max);
    let start = top.map_or(last, |t| t.min(last));
    start..len.min(start + max)
}

/// `top` moved a row `up` (to older picks) or down; None once it's back at
/// the end, so the next pick shows.
pub fn scroll(len: usize, top: Option<usize>, max: usize, up: bool) -> Option<usize> {
    let last = len.saturating_sub(max);
    let start = shown(len, top, max).start;
    let start = if up { start.saturating_sub(1) } else { (start + 1).min(last) };
    (start < last).then_some(start)
}

/// `name` cut to `max` characters by taking out its middle, where a file's
/// name is least telling (its start and its extension stay).
pub fn short_name(name: &str, max: usize) -> String {
    let n = name.chars().count();
    if n <= max {
        return name.to_owned();
    }
    let tail = (max - 1).div_euclid(3);
    let head = max - 1 - tail;
    let start: String = name.chars().take(head).collect();
    let end: String = name.chars().skip(n - tail).collect();
    format!("{start}…{end}")
}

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

/// The point under `cursor`: among those within `radius` of it on screen,
/// the one closest to the eye. Returns its place in `points` and its depth
/// (to compare with other files' picks; smaller is closer).
pub fn nearest(points: &[[f32; 3]], mvp: Mat4, size: (f32, f32), cursor: (f32, f32), radius: f32) -> Option<(usize, f32)> {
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

/// The point under `cursor` among several files' clouds, each with its
/// pick radius: the closest to the eye wins. Returns the file and the
/// point's place in its cloud.
pub fn under<'a, I: IntoIterator<Item = (FileId, &'a [[f32; 3]], f32)>>(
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

/// A press at `from` released at `to` (logical px) is a click, not a drag.
pub fn is_click(from: (f32, f32), to: (f32, f32)) -> bool {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    dx * dx + dy * dy < CLICK_SLOP * CLICK_SLOP
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        math::{Viewport, Zero, degrees, vec3},
        render::FOV,
    };
    use three_d::Camera;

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

    #[test]
    fn screen_is_top_left_logical_pixels() {
        let (x, y) = screen(vec3(0.0, 1.0, 0.0), mvp(), SIZE).unwrap();
        assert!((x - 100.0).abs() < 1e-3 && y < 50.0, "up in the world is up on screen: {x} {y}");
        assert!(screen(vec3(0.0, 0.0, 100.0), mvp(), SIZE).is_none());
    }

    /// What `path_of` and `copy` are given: each file's path, by id.
    fn named<'a>(paths: &'a [(FileId, &'a str)]) -> impl Fn(FileId) -> Option<&'a str> {
        |id| paths.iter().find(|(f, _)| *f == id).map(|(_, p)| *p)
    }

    #[test]
    fn the_line_ends_with_the_whole_path() {
        let p = Pick {
            file: Some(FileId(0)),
            index: Some(48213),
            at: vec3(1.234, -0.45, 2.1),
        };
        assert_eq!(
            line("picked", &p, "scans/scan 01.pcd"),
            "picked #48213 1.234 -0.45 2.1 scans/scan 01.pcd"
        );
    }

    // a mesh's surface: no record, maybe no file; the line stays five
    // fields and a path
    #[test]
    fn a_surface_pick_has_no_index() {
        let p = Pick {
            file: Some(FileId(1)),
            index: None,
            at: vec3(1.5, 0.0, -2.0),
        };
        assert_eq!(line("picked", &p, "part.stl"), "picked #- 1.5 0 -2 part.stl");
        assert_eq!(row(1, &p, None)[1], "–");
        let paths = [(FileId(0), "a.pcd"), (FileId(1), "part.stl")];
        let lost = Pick { file: None, ..p };
        assert_eq!(copy(&[p, lost], named(&paths)), "picked #- 1.5 0 -2 part.stl\npicked #- 1.5 0 -2\n");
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

    #[test]
    fn a_click_moves_less_than_the_slop() {
        assert!(is_click((10.0, 10.0), (12.0, 13.0)));
        assert!(!is_click((10.0, 10.0), (10.0, 20.0)));
    }

    #[test]
    fn copy_is_the_stdout_lines_in_pick_order() {
        let a = Pick {
            file: Some(FileId(1)),
            index: Some(7),
            at: vec3(1.0, 2.0, 3.0),
        };
        let b = Pick {
            file: Some(FileId(0)),
            index: Some(0),
            at: vec3(0.5, 0.0, -1.0),
        };
        let paths = [(FileId(0), "a.pcd"), (FileId(1), "dir/b c.pcd")];
        assert_eq!(
            copy(&[a, b], named(&paths)),
            "picked #7 1 2 3 dir/b c.pcd\npicked #0 0.5 0 -1 a.pcd\n"
        );
        assert_eq!(copy(&[], named(&paths)), "");
    }

    // a pick names its file by id, not by place: a file taken out before it
    // leaves its line alone
    #[test]
    fn the_line_names_its_file_by_id() {
        let p = Pick {
            file: Some(FileId(1)),
            index: Some(4),
            at: vec3(1.0, 0.0, 0.0),
        };
        let all = [(FileId(0), "a.pcd"), (FileId(1), "b.pcd")];
        assert_eq!(path_of(&p, named(&all)), "b.pcd");
        // a taken out: b is first now, and still b
        let without_a = [(FileId(1), "b.pcd")];
        assert_eq!(path_of(&p, named(&without_a)), "b.pcd");
        assert_eq!(line("picked", &p, path_of(&p, named(&without_a))), "picked #4 1 0 0 b.pcd");
        // b taken out: no path
        assert_eq!(path_of(&p, named(&all[..1])), "");
    }

    #[test]
    fn a_row_shows_number_index_coordinates_and_name() {
        let p = Pick {
            file: Some(FileId(0)),
            index: Some(52313),
            at: vec3(1024.087, 3681.835, 1257.451),
        };
        assert_eq!(row(2, &p, None), ["2", "#52313", "1024.087", "3681.835", "1257.451", ""]);
    }

    #[test]
    fn a_row_says_how_far_its_pick_is_from_the_one_before() {
        let a = Pick {
            file: Some(FileId(0)),
            index: Some(1),
            at: vec3(0.0, 0.0, 0.0),
        };
        let b = Pick {
            file: Some(FileId(1)),
            index: Some(2),
            at: vec3(3.0, 4.0, 0.0),
        };
        assert_eq!(row(2, &b, Some(&a))[5], "Δ 5.000");
    }

    #[test]
    fn the_panel_shows_the_newest_until_scrolled() {
        assert_eq!(shown(27, None, 8), 19..27);
        assert_eq!(shown(27, Some(3), 8), 3..11);
        // a top past the end is the end
        assert_eq!(shown(27, Some(25), 8), 19..27);
        assert_eq!(shown(5, None, 8), 0..5);
    }

    #[test]
    fn scrolling_up_leaves_the_end_and_down_comes_back() {
        assert_eq!(scroll(27, None, 8, true), Some(18));
        assert_eq!(scroll(27, Some(18), 8, false), None);
        assert_eq!(scroll(27, Some(0), 8, true), Some(0));
        assert_eq!(scroll(5, None, 8, true), None);
    }

    #[test]
    fn long_names_lose_their_middle() {
        assert_eq!(short_name("scan.pcd", 24), "scan.pcd");
        let long = "Cappellotto_eye_in_hand_robot_World_mm_2026-11-04T16-27-17-126.pcd";
        let s = short_name(long, 24);
        assert_eq!(s.chars().count(), 24);
        assert!(s.starts_with("Cappellotto") && s.ends_with("126.pcd") && s.contains('…'), "{s}");
    }
}

// }}}
