//! The picks as text and on screen: their lines on stdout and the clipboard,
//! their markers, and the rows the picks panel shows.

// ========================================== Imports ========================================== {{{

use super::{Aim, Pick, Pickable, Picks};
use crate::{camera::project, file_id::FileId, math::InnerSpace};
use std::ops::Range;

// }}}

// ========================================= Constants ========================================= {{{

/// The picks panel's rows at most: the wheel scrolls the rest.
pub(crate) const PANEL_ROWS: usize = 8;

/// A file's name in the picks panel, characters at most.
pub(crate) const NAME_MAX: usize = 28;

// }}}

// =========================================== Lines =========================================== {{{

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

// }}}

// =========================================== Marks =========================================== {{{

/// Where the picks are on screen, numbered from 1: those of shown files,
/// in view.
pub(crate) fn marks(picks: &Picks, files: &[Pickable], aim: &Aim) -> Vec<(usize, (f32, f32))> {
    (picks.list().iter().enumerate())
        .filter(|(_, p)| is_on(p.file, files))
        .filter_map(|(n, p)| Some((n + 1, project::screen(p.at, aim.mvp, aim.logical)?)))
        .collect()
}

/// Whether a pick's file is shown and turned on; a surface pick of no one
/// file always is.
fn is_on(file: Option<FileId>, files: &[Pickable]) -> bool {
    file.is_none_or(|id| files.iter().any(|f| f.id == id && f.on))
}

// }}}

// =========================================== Panel =========================================== {{{

/// What the picks panel shows: its rows in view (place in the picks, the
/// row's cells, the file's name if several, whether its file is shown) and
/// how many picks are out of view above and below.
#[derive(Default)]
pub(crate) struct PanelView {
    pub(crate) rows: Vec<(usize, [String; 6], Option<String>, bool)>,
    pub(crate) above: usize,
    pub(crate) below: usize,
}

/// What the picks panel shows, if it's open: the picks in view, each
/// with its place in `picks`, its row, its file's name when there are
/// several files, and whether that file is shown.
pub(crate) fn panel_view(picks: &Picks, files: &[Pickable]) -> PanelView {
    let mut view = PanelView::default();
    if !picks.panel_open() {
        return view;
    }
    let list = picks.list();
    let range = shown(list.len(), picks.top(), PANEL_ROWS);
    (view.above, view.below) = (range.start, list.len() - range.end);
    for (n, p) in list.iter().enumerate().take(range.end).skip(range.start) {
        let name = (files.len() > 1).then(|| {
            p.file
                .and_then(|id| files.iter().find(|f| f.id == id))
                .map_or_else(String::new, |f| short_name(f.name, NAME_MAX))
        });
        let prev = n.checked_sub(1).and_then(|k| list.get(k));
        view.rows.push((n, row(n + 1, p, prev), name, is_on(p.file, files)));
    }
    view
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

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::vec3;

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
