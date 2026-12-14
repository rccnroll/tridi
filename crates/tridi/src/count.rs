//! How tridi writes a count (points, triangles, solids, picks): short in the
//! window, where it's read at a glance (`40M`, `12.3M`, `850k`), whole on
//! stdout and in messages, where it may be copied (`40,000,000`). Every count
//! shown goes through one of the two, so the window and stdout never disagree
//! on how a number looks.

// ========================================= Constants ========================================= {{{

/// Under this a short count is the count itself: four digits read at a glance.
const EXACT_UNDER: usize = 10_000;

/// The suffix of each power of 1000, from none up: SI's, as far as a usize goes.
const SUFFIXES: [&str; 7] = ["", "k", "M", "G", "T", "P", "E"];

// }}}

// =========================================== Count =========================================== {{{

/// `n` for the window: exact under 10,000, else three significant digits
/// and a suffix per power of 1000, trailing zeros dropped: 9999, 12.3k,
/// 850k, 1M (for 999,999 too: rounded), 40M, 12.3M.
pub(crate) fn short(n: usize) -> String {
    if n < EXACT_UNDER {
        return n.to_string();
    }
    let mut digits = n.ilog10() + 1;
    // three significant digits, rounded half up: 100..=1000
    let scale = 10_usize.pow(digits - 3);
    let mut kept = n.div_euclid(scale) + usize::from(n.rem_euclid(scale) >= scale.div_ceil(2));
    if kept == 1000 {
        (kept, digits) = (100, digits + 1);
    }
    let power = (digits - 1).div_euclid(3);
    let whole = usize::try_from(digits - 3 * power).unwrap_or(3);
    let text = kept.to_string();
    let (int, frac) = text.split_at(whole.min(text.len()));
    let frac = frac.trim_end_matches('0');
    let suffix = SUFFIXES.get(usize::try_from(power).unwrap_or(0)).copied().unwrap_or("");
    if frac.is_empty() {
        format!("{int}{suffix}")
    } else {
        format!("{int}.{frac}{suffix}")
    }
}

/// `n` whole, its thousands apart by ',': 40,000,000.
pub(crate) fn full(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len().div_euclid(3));
    for (k, d) in digits.chars().enumerate() {
        if k > 0 && (digits.len() - k).is_multiple_of(3) {
            out.push(',');
        }
        out.push(d);
    }
    out
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_counts() {
        for (n, want) in [
            (0, "0"),
            (12, "12"),
            (9_999, "9999"),
            (10_000, "10k"),
            (12_345, "12.3k"),
            (12_350, "12.4k"),
            (99_949, "99.9k"),
            (99_950, "100k"),
            (850_000, "850k"),
            (999_499, "999k"),
            (999_500, "1M"),
            (1_000_000, "1M"),
            (1_250_000, "1.25M"),
            (12_345_678, "12.3M"),
            (40_000_000, "40M"),
            (120_000_000, "120M"),
            (2_500_000_000, "2.5G"),
            (usize::MAX, "18.4E"),
        ] {
            assert_eq!(short(n), want, "{n}");
        }
    }

    #[test]
    fn full_counts() {
        for (n, want) in [
            (0, "0"),
            (999, "999"),
            (1_000, "1,000"),
            (12_345, "12,345"),
            (40_000_000, "40,000,000"),
            (120_000_000, "120,000,000"),
        ] {
            assert_eq!(full(n), want, "{n}");
        }
    }
}

// }}}
