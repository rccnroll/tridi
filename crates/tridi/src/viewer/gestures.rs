//! The mouse's gestures: what makes a click, a Shift click and a double
//! click, which drag pans, and the wheel's units and whole steps.

// ========================================== Imports ========================================== {{{

use egui::PointerButton;
use std::time::{Duration, Instant};
use winit::event::{MouseButton as WinitButton, MouseScrollDelta};

use crate::file_id::FileId;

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

const WHEEL_PIXEL: f32 = 0.24;

// }}}

// ========================================== Gestures ========================================= {{{

/// A press at `from` released at `to` (logical px) is a click, not a drag.
fn is_click(from: (f32, f32), to: (f32, f32)) -> bool {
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

/// The field of view's whole steps for a wheel turn of `delta`, `pending`
/// the turn left short of a notch; None short of one, so a pasted view
/// off the 5° grid isn't snapped to it.
pub(crate) fn fov_steps(pending: &mut f32, delta: f32) -> Option<i32> {
    match notches(pending, delta) {
        0 => None,
        steps => Some(steps),
    }
}

/// The point size's whole steps for a wheel turn of `delta` on `target`
/// (a legend row's file, or None for all files), `pending` the turn left
/// short of a notch and the target it was on: another target starts over.
pub(crate) fn size_notches(pending: &mut (Option<FileId>, f32), target: Option<FileId>, delta: f32) -> i32 {
    if pending.0 != target {
        *pending = (target, 0.0);
    }
    notches(&mut pending.1, delta)
}

/// The whole notches in `pending` and a turn of `delta` wheel units, the
/// rest kept in `pending` for the next turn; a turn the other way starts
/// over, so a touchpad never stalls nor jumps. A turn that isn't a number
/// is no turn, and leaves nothing behind.
fn notches(pending: &mut f32, delta: f32) -> i32 {
    if !pending.is_finite() {
        *pending = 0.0;
    }
    let turn = delta / WHEEL_NOTCH;
    if !turn.is_finite() {
        return 0;
    }
    if *pending * turn < 0.0 {
        *pending = 0.0;
    }
    *pending += turn;
    let whole = pending.trunc();
    *pending -= whole;
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "a finite wheel turn's notches, far below i32's range"
    )]
    let whole = whole as i32;
    whole
}

/// A Shift click from the mouse buttons' events: the button and where it
/// was kept in `press` when pressed; on release, where it ended, if Shift is
/// still down, it's the same button and it moved too little to be a drag (a
/// Shift drag pans). Only left and right count.
pub(crate) fn shift_click(
    press: &mut Option<(PointerButton, (f32, f32))>,
    cursor: Option<(f32, f32)>,
    shift: bool,
    b: Option<PointerButton>,
    pressed: bool,
) -> Option<(PointerButton, (f32, f32))> {
    if pressed {
        // every press starts over: one without Shift leaves nothing behind
        *press = b
            .zip(cursor)
            .filter(|(b, _)| shift && matches!(b, PointerButton::Primary | PointerButton::Secondary));
        return None;
    }
    let (down, from) = press.take()?;
    let to = cursor?;
    (shift && b == Some(down) && is_click(from, to)).then_some((down, to))
}

/// A plain left click from the buttons' events, as `shift_click` without
/// Shift: where it ended, if it moved too little to be a drag (a drag
/// orbits).
pub(crate) fn left_click(
    press: &mut Option<(f32, f32)>,
    cursor: Option<(f32, f32)>,
    shift: bool,
    b: Option<PointerButton>,
    pressed: bool,
) -> Option<(f32, f32)> {
    let left = !shift && b == Some(PointerButton::Primary);
    if pressed {
        *press = cursor.filter(|_| left);
        return None;
    }
    let from = press.take()?;
    let to = cursor?;
    (left && is_click(from, to)).then_some(to)
}

/// A wheel turn in three-d's wheel units, up positive.
pub(crate) fn wheel(delta: MouseScrollDelta, dpr: f32) -> f32 {
    wheel_xy(delta, dpr).1
}

/// The wheel's larger axis, in the same units: with Shift held macOS and
/// some mice send the vertical wheel as horizontal.
pub(crate) fn wheel_either(delta: MouseScrollDelta, dpr: f32) -> f32 {
    let (x, y) = wheel_xy(delta, dpr);
    if x.abs() > y.abs() { x } else { y }
}

fn wheel_xy(delta: MouseScrollDelta, dpr: f32) -> (f32, f32) {
    match delta {
        MouseScrollDelta::LineDelta(x, y) => (x * WHEEL_NOTCH, y * WHEEL_NOTCH),
        MouseScrollDelta::PixelDelta(d) => {
            let d = d.to_logical::<f32>(f64::from(dpr));
            (d.x * WHEEL_PIXEL, d.y * WHEEL_PIXEL)
        }
    }
}

/// The buttons that move the view, click legend rows and pick.
pub(crate) fn mouse_button(b: WinitButton) -> Option<PointerButton> {
    #[expect(clippy::wildcard_enum_match_arm, reason = "the three buttons that move the view")]
    match b {
        WinitButton::Left => Some(PointerButton::Primary),
        WinitButton::Right => Some(PointerButton::Secondary),
        WinitButton::Middle => Some(PointerButton::Middle),
        _ => None,
    }
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::views::{FOV, FOV_STEP, step_fov};
    use std::iter;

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

    #[test]
    fn shift_click_not_drag() {
        let (mut press, l) = (None, Some(PointerButton::Primary));
        assert_eq!(shift_click(&mut press, Some((10.0, 10.0)), true, l, true), None);
        assert_eq!(
            shift_click(&mut press, Some((11.0, 12.0)), true, l, false),
            Some((PointerButton::Primary, (11.0, 12.0)))
        );
        // a drag pans, and without Shift (or with the middle button) nothing picks
        shift_click(&mut press, Some((10.0, 10.0)), true, l, true);
        assert_eq!(shift_click(&mut press, Some((40.0, 10.0)), true, l, false), None);
        shift_click(&mut press, Some((10.0, 10.0)), false, l, true);
        assert_eq!(shift_click(&mut press, Some((10.0, 10.0)), false, l, false), None);
        let m = Some(PointerButton::Middle);
        shift_click(&mut press, Some((10.0, 10.0)), true, m, true);
        assert_eq!(shift_click(&mut press, Some((10.0, 10.0)), true, m, false), None);
    }

    #[test]
    fn left_click_not_drag() {
        let (mut press, l, r) = (None, Some(PointerButton::Primary), Some(PointerButton::Secondary));
        assert_eq!(left_click(&mut press, Some((10.0, 10.0)), false, l, true), None);
        assert_eq!(left_click(&mut press, Some((11.0, 10.0)), false, l, false), Some((11.0, 10.0)));
        // a drag orbits; Shift picks; the right button pans
        left_click(&mut press, Some((10.0, 10.0)), false, l, true);
        assert_eq!(left_click(&mut press, Some((40.0, 10.0)), false, l, false), None);
        left_click(&mut press, Some((10.0, 10.0)), true, l, true);
        assert_eq!(left_click(&mut press, Some((10.0, 10.0)), true, l, false), None);
        left_click(&mut press, Some((10.0, 10.0)), false, r, true);
        assert_eq!(left_click(&mut press, Some((10.0, 10.0)), false, r, false), None);
    }

    #[test]
    fn shift_click_needs_shift_on_the_same_button_throughout() {
        let (mut press, l, r) = (None, Some(PointerButton::Primary), Some(PointerButton::Secondary));
        // pressed without Shift, released with it: no pick
        shift_click(&mut press, Some((10.0, 10.0)), true, l, true);
        shift_click(&mut press, Some((10.0, 10.0)), false, l, false);
        shift_click(&mut press, Some((50.0, 50.0)), false, l, true);
        assert_eq!(shift_click(&mut press, Some((10.0, 10.0)), true, l, false), None);
        // Shift + left pressed, right released: neither picks nor removes
        shift_click(&mut press, Some((10.0, 10.0)), true, l, true);
        assert_eq!(shift_click(&mut press, Some((10.0, 10.0)), true, r, false), None);
    }

    // a touchpad's small turns add up to whole steps, a notch at a time
    #[test]
    fn wheel_steps_on_whole_notches() {
        let mut pending = 0.0;
        let steps: Vec<i32> = iter::repeat_n(WHEEL_NOTCH / 4.0, 8).map(|d| notches(&mut pending, d)).collect();
        assert_eq!(steps, [0, 0, 0, 1, 0, 0, 0, 1]);
        assert_eq!(notches(&mut pending, WHEEL_NOTCH * 3.0), 3);
        // a turn back starts from nothing: no step owed either way
        notches(&mut pending, WHEEL_NOTCH * 0.75);
        assert_eq!(notches(&mut pending, -WHEEL_NOTCH * 0.5), 0);
        assert_eq!(notches(&mut pending, -WHEEL_NOTCH * 0.5), -1);
        // a turn that isn't a number counts for nothing, and spoils nothing
        notches(&mut pending, WHEEL_NOTCH * 0.5);
        for odd in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(notches(&mut pending, odd), 0);
        }
        assert_eq!(notches(&mut pending, WHEEL_NOTCH * 0.5), 1);
        let mut spoilt = f32::NAN;
        assert_eq!(notches(&mut spoilt, WHEEL_NOTCH), 1);
        assert_eq!(spoilt, 0.0);
    }

    /// The field of view after a wheel turn of `delta`, as the app applies
    /// `fov_steps`: a whole step a notch; short of one, `fov` as it is.
    fn wheel_fov(fov: f32, pending: &mut f32, delta: f32) -> f32 {
        fov_steps(pending, delta).map_or(fov, |steps| step_fov(fov, steps))
    }

    // Shift + wheel: a notch is a whole step of the field of view, a
    // touchpad's small turns adding up to one
    #[test]
    #[expect(clippy::float_cmp_const, reason = "a step must land on the grid exactly")]
    fn fov_wheel_in_whole_steps() {
        let (mut fov, mut pending) = (FOV, 0.0);
        let mut turn = |fov: f32, d: f32| wheel_fov(fov, &mut pending, d);
        fov = turn(fov, WHEEL_NOTCH);
        fov = turn(fov, -WHEEL_NOTCH);
        assert_eq!(fov, FOV);
        for _ in 0..3 {
            fov = turn(fov, WHEEL_NOTCH / 3.0 + 0.01);
        }
        assert_eq!(fov, FOV + FOV_STEP);
        fov = turn(fov, f32::NAN);
        assert_eq!(fov, FOV + FOV_STEP);
        // a pasted view off the grid stays as it is until a whole notch
        let mut pending = 0.0;
        assert_eq!(wheel_fov(46.3, &mut pending, WHEEL_NOTCH / 3.0), 46.3);
        assert_eq!(wheel_fov(46.3, &mut pending, f32::NAN), 46.3);
        assert_eq!(wheel_fov(46.3, &mut pending, WHEEL_NOTCH), 50.0);
    }

    // a turn short of a notch on one row isn't owed to another, nor to all files
    #[test]
    fn wheel_leftover_stays_with_its_target() {
        let mut pending = (None, 0.0);
        assert_eq!(size_notches(&mut pending, Some(FileId(1)), WHEEL_NOTCH * 0.75), 0);
        assert_eq!(size_notches(&mut pending, Some(FileId(2)), WHEEL_NOTCH * 0.5), 0);
        assert_eq!(size_notches(&mut pending, None, WHEEL_NOTCH * 0.5), 0);
        assert_eq!(size_notches(&mut pending, None, WHEEL_NOTCH * 0.5), 1);
    }
}

// }}}
