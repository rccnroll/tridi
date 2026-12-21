//! Input rules: what makes a click and a double click, which drag pans, and
//! the wheel's units.

// ========================================== Imports ========================================== {{{

use egui::PointerButton;
use std::time::{Duration, Instant};

// }}}

// ========================================= Constants ========================================= {{{

/// A press and release closer than this (logical px) is a click, not a drag.
const CLICK_SLOP: f32 = 4.0;

/// Two clicks this close in time and space (logical pixels) are a double click.
const DOUBLE_TIME: Duration = Duration::from_millis(400);

const DOUBLE_SLACK: f32 = 4.0;

/// Wheel units per notch, and per logical pixel of a touchpad: the scale
/// three-d's own window gave.
pub(crate) const WHEEL_NOTCH: f32 = 24.0;

pub(crate) const WHEEL_PIXEL: f32 = 0.24;

// }}}

// ========================================== Gestures ========================================= {{{

/// A press at `from` released at `to` (logical px) is a click, not a drag.
pub(crate) fn is_click(from: (f32, f32), to: (f32, f32)) -> bool {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    dx * dx + dy * dy < CLICK_SLOP * CLICK_SLOP
}

/// Whether a click at `at` now, after the click `prev` (when and where),
/// makes a double click: within 400 ms and 4 pixels.
pub(crate) fn is_double(prev: Option<(Instant, (f32, f32))>, now: Instant, at: (f32, f32)) -> bool {
    prev.is_some_and(|(t, (x, y))| now.saturating_duration_since(t) <= DOUBLE_TIME && (at.0 - x).hypot(at.1 - y) <= DOUBLE_SLACK)
}

/// Whether a drag with button `b` pans: right or middle, or any with Shift.
pub(crate) fn pans(b: PointerButton, shift: bool) -> bool {
    matches!(b, PointerButton::Secondary | PointerButton::Middle) || shift
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;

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
    fn a_click_moves_less_than_the_slop() {
        assert!(is_click((10.0, 10.0), (12.0, 13.0)));
        assert!(!is_click((10.0, 10.0), (10.0, 20.0)));
    }
}

// }}}
