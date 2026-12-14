//! Text clouds: xyz, xyzrgb and pts, one point per line.

// ========================================== Imports ========================================== {{{

use std::io::BufRead;

use crate::{
    Cloud, Lines, ReadError, color_byte,
    sample::{Reservoir, Slot},
};

// }}}

// ======================================== Text clouds ======================================== {{{

/// xyz: x y z; xyzrgb: x y z r g b (0..1); pts: an optional count line, then
/// x y z [intensity] [r g b] (0..255). Spaces or commas; a line that doesn't
/// start with three numbers is skipped. With a `budget`, about that many
/// lines are parsed, a uniform sample (`sample.rs`).
#[expect(clippy::many_single_char_names, reason = "x y z and r g b, as the formats name them")]
pub(crate) fn read(r: &mut dyn BufRead, ext: &str, budget: Option<usize>) -> Result<Cloud, ReadError> {
    let reservoir = Reservoir::new(budget);
    let mut points = vec![];
    let mut colors = vec![];
    let mut all_colored = true;
    let mut lines = Lines::new(r, 0);
    let mut i = 0;
    // a point came once the sample was full: one was left out (the lines
    // aren't all points, so more lines than the budget doesn't say it)
    let mut left_out = false;
    while let Some(line) = lines.next_line()? {
        i += 1;
        let Some(slot) = reservoir.slot(i - 1, points.len()) else {
            // only the first skipped line that is a point needs parsing
            left_out = left_out || xyz(&mut words(&line)).is_some();
            continue;
        };
        let mut words = words(&line);
        let Some([x, y, z]) = xyz(&mut words) else {
            continue;
        };
        left_out |= slot != Slot::Push;
        let rest: Vec<f32> = words.map_while(|w| w.parse().ok()).collect();
        let c = match (ext, rest.as_slice()) {
            ("xyzrgb", &[r, g, b, ..]) => Some([r, g, b].map(color_byte)),
            // x y z intensity r g b, or x y z r g b
            ("pts", &([_, r, g, b, ..] | [r, g, b])) => Some([r, g, b].map(|v| color_byte(v / 255.0))),
            _ => None,
        };
        all_colored &= c.is_some();
        match slot {
            Slot::Push => {
                points.push([x, y, z]);
                colors.extend(c.filter(|_| all_colored));
            }
            Slot::Replace(j) => {
                if let Some(p) = points.get_mut(j) {
                    *p = [x, y, z];
                }
                if let (Some(col), Some(c)) = (colors.get_mut(j), c) {
                    *col = c;
                }
            }
        }
    }
    let colors = (all_colored && !points.is_empty()).then_some(colors);
    let sampled_from = reservoir.of(i).filter(|_| left_out);
    Ok(Cloud {
        points,
        colors,
        faces: None,
        index: None,
        sampled_from,
    })
}

/// A line's words: split at spaces or commas.
fn words(line: &str) -> impl Iterator<Item = &str> {
    line.split(|c: char| c.is_whitespace() || c == ',').filter(|s| !s.is_empty())
}

/// A point is a line that starts with three numbers, as `Open3D` reads them;
/// the numbers after them, up to anything else, are its color.
fn xyz<'a>(words: &mut impl Iterator<Item = &'a str>) -> Option<[f32; 3]> {
    let mut num = || words.next()?.parse::<f32>().ok();
    Some([num()?, num()?, num()?])
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use crate::{ReadOptions, load_cloud, parse_cloud, parse_cloud_with_fields, test_support::tmp};

    #[test]
    fn text_formats() {
        let c = load_cloud(&tmp("a.xyz", b"1 2 3\n4,5,6\n")).unwrap();
        assert_eq!(c.points.len(), 2);
        assert!(c.colors.is_none());
        let c = load_cloud(&tmp("a.xyzrgb", b"1 2 3 1 0 0\n")).unwrap();
        assert_eq!(c.colors.unwrap()[0], [255, 0, 0]);
        let c = load_cloud(&tmp("a.pts", b"2\n1 2 3 -500 255 0 0\n4 5 6 -500 0 255 0\n")).unwrap();
        assert_eq!(c.points.len(), 2);
        assert_eq!(c.colors.unwrap()[1], [0, 255, 0]);
    }

    #[test]
    fn first_three_numbers_make_a_point() {
        let c = parse_cloud(b"# comment\n0 0 0\n1 2 3 abc\n4 5 6\n", "xyz").unwrap();
        assert_eq!(c.points.len(), 3);
        assert_eq!(c.points[1], [1.0, 2.0, 3.0]);
    }

    // a sample is a sample when a point was left out, not when the file
    // has more lines than the budget: a count line or comments aren't points
    #[test]
    fn a_full_read_is_not_a_sample() {
        let opts = ReadOptions {
            points: Some(3),
            bytes: None,
            fields: false,
            triangles: None,
        };
        let read = |file: &[u8], ext| parse_cloud_with_fields(file, ext, opts).unwrap().0;
        for (ext, file) in [
            ("pts", &b"3\n0 0 0\n1 0 0\n2 0 0\n"[..]),
            ("xyz", b"X Y Z\n# c\n0 0 0\n1 0 0\n2 0 0\n# end\n"),
        ] {
            let c = read(file, ext);
            assert_eq!((c.points.len(), c.sampled_from, c.file_index(2)), (3, None, Some(2)), "{ext}");
        }
        // one point more is a sample, of the lines read
        let c = read(b"3\n0 0 0\n1 0 0\n2 0 0\n3 0 0\n", "pts");
        assert_eq!((c.points.len(), c.sampled_from), (3, Some(5)));
    }

    #[test]
    fn a_junk_tail_keeps_the_colors() {
        let c = parse_cloud(b"0 0 0 1 0 0\n1 2 3 0 1 0 abc\n", "xyzrgb").unwrap();
        assert!(c.colors.is_some());
    }
}

// }}}
