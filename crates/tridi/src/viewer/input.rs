//! Keys and mouse turned into actions: the key table, presses, drags,
//! double clicks, wheel notches and the color picker's hold on the mouse.
//! Only input state lives here; what an action does is the app's.

// ========================================== Imports ========================================== {{{

use egui::{Modifiers, PointerButton};
use std::time::Instant;
use tridi_render::UiEvent;
use winit::{
    event::{ElementState, MouseButton as WinitButton, MouseScrollDelta, WindowEvent},
    keyboard::{Key, NamedKey},
    window::CursorIcon,
};

use super::{
    action::{Action, Panels},
    gestures::{WHEEL_NOTCH, WHEEL_PIXEL, is_click, is_double, pans},
    overlay::{Click, click, row},
};
use crate::{
    camera::{ViewAction, navigate::Gesture, views::Preset},
    display::act::{DisplayAction, Switch},
    document::FileAction,
    file_id::FileId,
    pick::PickAction,
};

// }}}

// =========================================== Input =========================================== {{{

/// The keyboard's and the mouse's state, and where the last frame drew
/// what a click can land on.
#[derive(Default)]
pub(crate) struct Input {
    pub(crate) mods: Modifiers,
    /// last cursor position, logical pixels
    pub(crate) cursor: Option<(f32, f32)>,
    /// the button held down on the view: the cursor's motion drags with it
    button: Option<PointerButton>,
    /// the button and where it was pressed with Shift, logical pixels
    press: Option<(PointerButton, (f32, f32))>,
    /// where the left button was pressed without Shift, logical pixels: a
    /// click if released there, else a drag
    left_press: Option<(f32, f32)>,
    /// the last left click, when and where: the next one may make it double
    last_click: Option<(Instant, (f32, f32))>,
    /// the point size's wheel turned short of a notch, in notches, and the
    /// file it was on (None: all files): a touchpad's small turns add up to
    /// a step
    size_wheel: (Option<FileId>, f32),
    /// the field of view's wheel turned short of a notch, in notches
    fov_wheel: f32,
    /// the legend's rows on screen, logical pixels, and their file: a click toggles it
    pub(crate) rows: Vec<(egui::Rect, FileId)>,
    /// the legend's swatches on screen, logical pixels, and their file: a click opens its picker
    pub(crate) swatches: Vec<(egui::Rect, FileId)>,
    /// the picks panel's rows on screen, logical pixels, and their pick: a click copies it
    pub(crate) panel_rows: Vec<(egui::Rect, usize)>,
    /// where the picks panel is, logical pixels, while it shows: Ctrl+C on
    /// it copies the picks, anywhere else the view
    pub(crate) panel_rect: Option<egui::Rect>,
    /// where the picker was last drawn, logical pixels: a click outside closes it
    pub(crate) picker_rect: Option<egui::Rect>,
    /// the mouse's events for egui while the picker is open, until the next frame
    pub(crate) ui_events: Vec<UiEvent>,
}

impl Input {
    /// A key pressed: its action, None for a key that does nothing.
    pub(crate) fn key(&mut self, key: &Key, p: &Panels) -> Option<Action> {
        let name = key_name(key)?;
        let name = name.as_str();
        let Modifiers { alt, ctrl, shift, .. } = self.mods;
        // vim's left, down, up, right: as a drag that way, with Shift a pan
        let step = |dx, dy| {
            if shift {
                Action::View(ViewAction::Pan { dx, dy })
            } else {
                Action::View(ViewAction::Orbit { dx, dy })
            }
        };
        // a display key acts on the file under the mouse
        let target = self.target(p);
        let flip = |switch| Action::Display(DisplayAction::Flip { switch, target });
        Some(match name {
            "r" => Action::View(ViewAction::Reset),
            "9" => Action::View(ViewAction::SetView(Preset::Iso)),
            "1" => Action::View(ViewAction::SetView(Preset::Front)),
            "3" => Action::View(ViewAction::SetView(Preset::Right)),
            "7" => Action::View(ViewAction::SetView(Preset::Top)),
            "o" => Action::View(ViewAction::Ortho),
            "h" => step(-1.0, 0.0),
            "j" => step(0.0, 1.0),
            "k" => step(0.0, -1.0),
            "l" => step(1.0, 0.0),
            "[" => Action::View(ViewAction::Fov(-1)),
            "]" => Action::View(ViewAction::Fov(1)),
            "+" | "=" => Action::Display(DisplayAction::Resize { target, by: 1 }),
            "-" => Action::Display(DisplayAction::Resize { target, by: -1 }),
            "escape" => Action::Escape,
            "q" => Action::Quit,
            "?" | "f1" => Action::Help,
            "f11" => Action::Fullscreen,
            "enter" if alt => Action::Fullscreen,
            "f12" => Action::Screenshot,
            "p" => Action::Pick(PickAction::Panel),
            "delete" => Action::Pick(PickAction::Clear),
            // on the picks panel the picks, anywhere else the view
            "c" if ctrl => {
                if (self.panel_rect.zip(self.cursor)).is_some_and(|(r, (x, y))| r.contains(egui::pos2(x, y))) {
                    Action::Pick(PickAction::Copy(None))
                } else {
                    Action::View(ViewAction::CopyView)
                }
            }
            "v" if ctrl => Action::View(ViewAction::Paste),
            "c" => Action::Display(DisplayAction::Cycle(target)),
            // meshes' wireframe, flat or smooth, back faces, the normals
            "w" => flip(Switch::Wire),
            "s" => flip(Switch::Shading),
            "b" => flip(Switch::Cull),
            "n" => flip(Switch::Normals),
            "x" => Action::View(ViewAction::Axes),
            "g" => Action::View(ViewAction::Grid),
            "i" => Action::Legend,
            "a" => Action::File(FileAction::ToggleAll),
            _ => return None,
        })
    }

    /// A button pressed or released, `dpr` the window's scale. On a pick's
    /// row, left copies it, right takes it off; on a legend row, left turns
    /// its file off or on, or on its swatch opens its color picker, right
    /// brings it back to the all-files settings; none moves the view. On the
    /// scene Shift + click picks, Shift + right click takes the last pick
    /// off, and the second click of a double click orbits around the point
    /// under it.
    pub(crate) fn button(&mut self, b: Option<PointerButton>, pressed: bool, dpr: f32) -> Option<Action> {
        if let Some(n) = row(&self.panel_rows, self.cursor).filter(|_| pressed) {
            return match b {
                Some(PointerButton::Primary) => Some(Action::Pick(PickAction::Copy(Some(n)))),
                Some(PointerButton::Secondary) => Some(Action::Pick(PickAction::Unpick(Some(n)))),
                _ => None,
            };
        }
        if let Some(c) = click(&self.rows, &self.swatches, self.cursor).filter(|_| pressed) {
            self.button = None;
            return match (b, c) {
                (Some(PointerButton::Primary), Click::Swatch(id)) => Some(Action::OpenPicker(id)),
                (Some(PointerButton::Primary), Click::Row(id)) => Some(Action::File(FileAction::Toggle(id))),
                (Some(PointerButton::Secondary), Click::Swatch(id) | Click::Row(id)) => Some(Action::Display(DisplayAction::Reset(id))),
                _ => None,
            };
        }
        // a button moves nothing by itself: the cursor's motion does
        self.button = b.filter(|_| pressed);
        let picked = shift_click(&mut self.press, self.cursor, self.mods.shift, b, pressed).map(|(b, at)| {
            if b == PointerButton::Primary {
                Action::Pick(PickAction::At(at))
            } else {
                Action::Pick(PickAction::Unpick(None))
            }
        });
        // a Shift click is no plain one: at most one of the two
        let Some(at) = left_click(&mut self.left_press, self.cursor, self.mods.shift, b, pressed) else {
            return picked;
        };
        let now = Instant::now();
        if is_double(self.last_click, now, at) {
            self.last_click = None;
            Some(Action::View(ViewAction::OrbitAt((at.0 * dpr, at.1 * dpr))))
        } else {
            self.last_click = Some((now, at));
            None
        }
    }

    /// The cursor moved to `logical` pixels: a drag if a button is down on
    /// the view, a pan or an orbit by the button and Shift.
    pub(crate) fn cursor(&mut self, logical: (f32, f32)) -> Option<Action> {
        let drag = (self.cursor.zip(self.button)).map(|((x, y), button)| {
            let (dx, dy) = (logical.0 - x, logical.1 - y);
            let g = if pans(button, self.mods.shift) {
                Gesture::Pan { dx, dy }
            } else {
                Gesture::Orbit { dx, dy }
            };
            Action::View(ViewAction::Navigate(g))
        });
        self.cursor = Some(logical);
        drag
    }

    /// The wheel turned `y` wheel units, `either` its larger axis. On the
    /// picks panel it scrolls it, a row a step; with Alt, or on a legend
    /// row, it sizes the points (that file's), not the view; with Shift the
    /// field of view, up narrowing it as a zoom in, by whole notches only;
    /// else it zooms.
    pub(crate) fn wheel(&mut self, y: f32, either: f32, p: &Panels) -> Option<Action> {
        if row(&self.panel_rows, self.cursor).is_some() {
            return Some(Action::Pick(PickAction::Scroll { up: y > 0.0 }));
        }
        if self.mods.alt || (p.legend && row(&self.rows, self.cursor).is_some()) {
            let target = self.target(p);
            // a turn short of a notch is a step of 0: as before, still a resize
            let by = size_notches(&mut self.size_wheel, target, y);
            return Some(Action::Display(DisplayAction::Resize { target, by }));
        }
        if self.mods.shift {
            // short of a notch, nothing: a pasted fov off the 5° grid stays
            return fov_steps(&mut self.fov_wheel, -either).map(|n| Action::View(ViewAction::Fov(n)));
        }
        Some(Action::View(ViewAction::Navigate(Gesture::Zoom { y })))
    }

    /// The mouse while the picker is open: egui's, as events for the
    /// next frame, not the view's nor the legend's. Some if the picker
    /// took the event (None for any other event, or with the picker
    /// closed); `Some(Some(ClosePicker))` on a press outside it, which does
    /// nothing else.
    #[expect(clippy::option_option, reason = "taken or not, and what taking it does")]
    pub(crate) fn picker_event(&mut self, e: &WindowEvent, p: &Panels, dpr: f32) -> Option<Option<Action>> {
        p.picker?;
        let mods = self.mods;
        #[expect(clippy::wildcard_enum_match_arm, reason = "the mouse's events; the others go on as usual")]
        let ui = match e {
            WindowEvent::CursorMoved { position, .. } => {
                let at = position.to_logical::<f32>(f64::from(dpr));
                let at = (at.x, at.y);
                self.cursor = Some(at);
                Some(UiEvent::Moved { at, mods })
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let pressed = *state == ElementState::Pressed;
                let inside = (self.picker_rect.zip(self.cursor)).is_some_and(|(r, (x, y))| r.contains(egui::pos2(x, y)));
                if pressed && !inside {
                    return Some(Some(Action::ClosePicker));
                }
                (mouse_button(*button).zip(self.cursor)).map(|(button, at)| UiEvent::Button { button, pressed, at, mods })
            }
            WindowEvent::MouseWheel { delta, .. } => self.cursor.map(|at| UiEvent::Wheel {
                at,
                dy: wheel(*delta, dpr),
                mods,
            }),
            _ => return None,
        };
        self.ui_events.extend(ui);
        Some(None)
    }

    /// The pointer for where the cursor is: a hand on a legend or pick row.
    pub(crate) fn icon(&self) -> CursorIcon {
        if row(&self.rows, self.cursor).is_some() || row(&self.panel_rows, self.cursor).is_some() {
            CursorIcon::Pointer
        } else {
            CursorIcon::Default
        }
    }

    /// The file a display key acts on: the one whose legend row is under
    /// the mouse; None, all files, anywhere else or with the legend hidden.
    fn target(&self, p: &Panels) -> Option<FileId> {
        row(&self.rows, self.cursor).filter(|_| p.legend)
    }
}

// }}}

// =========================================== Mouse =========================================== {{{

/// The field of view's whole steps for a wheel turn of `delta`, `pending`
/// the turn left short of a notch; None short of one, so a pasted view
/// off the 5° grid isn't snapped to it.
fn fov_steps(pending: &mut f32, delta: f32) -> Option<i32> {
    match notches(pending, delta) {
        0 => None,
        steps => Some(steps),
    }
}

/// The point size's whole steps for a wheel turn of `delta` on `target`
/// (a legend row's file, or None for all files), `pending` the turn left
/// short of a notch and the target it was on: another target starts over.
fn size_notches(pending: &mut (Option<FileId>, f32), target: Option<FileId>, delta: f32) -> i32 {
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
fn shift_click(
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
fn left_click(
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

/// A key as `Input::key` matches it: a character in lower case, a named key
/// we use by its name; None for any other.
fn key_name(key: &Key) -> Option<String> {
    #[expect(clippy::wildcard_enum_match_arm, reason = "the keys we use; every other one does nothing")]
    let name = match key {
        Key::Character(c) => return Some(c.to_lowercase()),
        Key::Named(NamedKey::Escape) => "escape",
        Key::Named(NamedKey::Delete) => "delete",
        Key::Named(NamedKey::Enter) => "enter",
        Key::Named(NamedKey::F1) => "f1",
        Key::Named(NamedKey::F11) => "f11",
        Key::Named(NamedKey::F12) => "f12",
        _ => return None,
    };
    Some(name.to_owned())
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
    use crate::{
        camera::views::{FOV, FOV_STEP, step_fov},
        viewer::KEYS,
    };
    use std::iter;
    use winit::{
        event::{DeviceId, TouchPhase},
        keyboard::SmolStr,
    };

    /// Every key the window answers, by `key_name`, and its label in `KEYS`;
    /// a test checks that `Input::key` answers no other.
    const BINDINGS: &[(&str, &str)] = &[
        ("1", "1 3 7 9"),
        ("3", "1 3 7 9"),
        ("7", "1 3 7 9"),
        ("9", "1 3 7 9"),
        ("h", "H J K L"),
        ("j", "H J K L"),
        ("k", "H J K L"),
        ("l", "H J K L"),
        ("o", "O"),
        ("r", "R"),
        ("c", "Ctrl+C, Ctrl+V"),
        ("v", "Ctrl+C, Ctrl+V"),
        ("x", "X, G"),
        ("g", "X, G"),
        ("[", "shift + wheel, [ ]"),
        ("]", "shift + wheel, [ ]"),
        ("+", "+ - or alt + wheel"),
        ("=", "+ - or alt + wheel"),
        ("-", "+ - or alt + wheel"),
        ("c", "C"),
        ("w", "W S B"),
        ("s", "W S B"),
        ("b", "W S B"),
        ("n", "N"),
        ("a", "A"),
        ("i", "I"),
        ("p", "P"),
        ("delete", "Delete"),
        ("f12", "F12"),
        ("f11", "F11 or alt + Enter"),
        ("enter", "F11 or alt + Enter"),
        ("?", "? or F1"),
        ("f1", "? or F1"),
        ("q", "Q or Esc"),
        ("escape", "Q or Esc"),
    ];

    fn ch(c: &str) -> Key {
        Key::Character(SmolStr::new(c))
    }

    fn named(k: NamedKey) -> Key {
        Key::Named(k)
    }

    fn rect(x: f32, y: f32, w: f32, h: f32) -> egui::Rect {
        egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h))
    }

    /// Input with a legend of two files: rows at y 0..10 (a) and 10..20
    /// (b), swatches at x 0..10; a picks panel at y 100..120, two rows.
    fn laid_out() -> (Input, FileId, FileId) {
        let (a, b) = (FileId(0), FileId(1));
        let input = Input {
            rows: vec![(rect(0.0, 0.0, 100.0, 10.0), a), (rect(0.0, 10.0, 100.0, 10.0), b)],
            swatches: vec![(rect(0.0, 0.0, 10.0, 10.0), a), (rect(0.0, 10.0, 10.0, 10.0), b)],
            panel_rows: vec![(rect(0.0, 100.0, 100.0, 10.0), 0), (rect(0.0, 110.0, 100.0, 10.0), 1)],
            panel_rect: Some(rect(0.0, 100.0, 100.0, 20.0)),
            ..Input::default()
        };
        (input, a, b)
    }

    fn legend() -> Panels {
        Panels {
            legend: true,
            ..Panels::default()
        }
    }

    #[test]
    fn keys_map_to_actions() {
        let p = Panels::default();
        let mut i = Input::default();
        let mut key = |k: Key, mods: Modifiers| {
            i.mods = mods;
            i.key(&k, &p)
        };
        let none = Modifiers::default();
        let shift = Modifiers { shift: true, ..none };
        let ctrl = Modifiers { ctrl: true, ..none };
        let alt = Modifiers { alt: true, ..none };
        let cases = [
            (ch("r"), none, Some(Action::View(ViewAction::Reset))),
            (ch("9"), none, Some(Action::View(ViewAction::SetView(Preset::Iso)))),
            (ch("1"), none, Some(Action::View(ViewAction::SetView(Preset::Front)))),
            (ch("3"), none, Some(Action::View(ViewAction::SetView(Preset::Right)))),
            (ch("7"), none, Some(Action::View(ViewAction::SetView(Preset::Top)))),
            (ch("o"), none, Some(Action::View(ViewAction::Ortho))),
            (ch("h"), none, Some(Action::View(ViewAction::Orbit { dx: -1.0, dy: 0.0 }))),
            (ch("L"), shift, Some(Action::View(ViewAction::Pan { dx: 1.0, dy: 0.0 }))),
            (ch("j"), none, Some(Action::View(ViewAction::Orbit { dx: 0.0, dy: 1.0 }))),
            (ch("k"), none, Some(Action::View(ViewAction::Orbit { dx: 0.0, dy: -1.0 }))),
            (ch("["), none, Some(Action::View(ViewAction::Fov(-1)))),
            (ch("]"), none, Some(Action::View(ViewAction::Fov(1)))),
            (ch("+"), none, Some(Action::Display(DisplayAction::Resize { target: None, by: 1 }))),
            (ch("="), none, Some(Action::Display(DisplayAction::Resize { target: None, by: 1 }))),
            (ch("-"), none, Some(Action::Display(DisplayAction::Resize { target: None, by: -1 }))),
            (named(NamedKey::Escape), none, Some(Action::Escape)),
            (ch("q"), none, Some(Action::Quit)),
            (ch("?"), none, Some(Action::Help)),
            (named(NamedKey::F1), none, Some(Action::Help)),
            (named(NamedKey::F11), none, Some(Action::Fullscreen)),
            (named(NamedKey::Enter), alt, Some(Action::Fullscreen)),
            (named(NamedKey::Enter), none, None),
            (named(NamedKey::F12), none, Some(Action::Screenshot)),
            (ch("p"), none, Some(Action::Pick(PickAction::Panel))),
            (named(NamedKey::Delete), none, Some(Action::Pick(PickAction::Clear))),
            (ch("c"), ctrl, Some(Action::View(ViewAction::CopyView))),
            (ch("v"), ctrl, Some(Action::View(ViewAction::Paste))),
            (ch("v"), none, None),
            (ch("c"), none, Some(Action::Display(DisplayAction::Cycle(None)))),
            (
                ch("w"),
                none,
                Some(Action::Display(DisplayAction::Flip {
                    switch: Switch::Wire,
                    target: None,
                })),
            ),
            (
                ch("s"),
                none,
                Some(Action::Display(DisplayAction::Flip {
                    switch: Switch::Shading,
                    target: None,
                })),
            ),
            (
                ch("b"),
                none,
                Some(Action::Display(DisplayAction::Flip {
                    switch: Switch::Cull,
                    target: None,
                })),
            ),
            (
                ch("n"),
                none,
                Some(Action::Display(DisplayAction::Flip {
                    switch: Switch::Normals,
                    target: None,
                })),
            ),
            (ch("x"), none, Some(Action::View(ViewAction::Axes))),
            (ch("g"), none, Some(Action::View(ViewAction::Grid))),
            (ch("i"), none, Some(Action::Legend)),
            (ch("a"), none, Some(Action::File(FileAction::ToggleAll))),
            (ch("z"), none, None),
            (named(NamedKey::Tab), none, None),
        ];
        for (k, mods, want) in cases {
            assert_eq!(key(k.clone(), mods), want, "{k:?} {mods:?}");
        }
        // Ctrl+C on the picks panel: the picks
        let (mut i, ..) = laid_out();
        i.mods = ctrl;
        i.cursor = Some((50.0, 105.0));
        assert_eq!(i.key(&ch("c"), &p), Some(Action::Pick(PickAction::Copy(None))));
        i.cursor = Some((50.0, 300.0));
        assert_eq!(i.key(&ch("c"), &p), Some(Action::View(ViewAction::CopyView)));
    }

    #[test]
    fn a_key_on_a_legend_row_targets_its_file() {
        let (mut i, _, b) = laid_out();
        i.cursor = Some((50.0, 15.0));
        assert_eq!(i.key(&ch("c"), &legend()), Some(Action::Display(DisplayAction::Cycle(Some(b)))));
        assert_eq!(
            i.key(&ch("+"), &legend()),
            Some(Action::Display(DisplayAction::Resize { target: Some(b), by: 1 }))
        );
        assert_eq!(
            i.key(&ch("w"), &legend()),
            Some(Action::Display(DisplayAction::Flip {
                switch: Switch::Wire,
                target: Some(b)
            }))
        );
        // the legend hidden: all files
        let hidden = Panels::default();
        assert_eq!(i.key(&ch("c"), &hidden), Some(Action::Display(DisplayAction::Cycle(None))));
        assert_eq!(
            i.key(&ch("+"), &hidden),
            Some(Action::Display(DisplayAction::Resize { target: None, by: 1 }))
        );
    }

    #[test]
    fn every_binding_is_in_the_help() {
        for (key, label) in BINDINGS {
            // a key's own line: indented under its group, its help after it
            assert!(KEYS.contains(&format!("\n    {label}  ")), "{key}: {label}");
        }
    }

    #[test]
    fn every_key_that_acts_is_a_binding() {
        let named = [
            NamedKey::Escape,
            NamedKey::Delete,
            NamedKey::Enter,
            NamedKey::F1,
            NamedKey::F11,
            NamedKey::F12,
        ];
        let keys = (' '..='~').map(|c| ch(&c.to_string())).chain(named.map(Key::Named));
        for k in keys {
            for (alt, ctrl, shift) in [
                (false, false, false),
                (true, false, false),
                (false, true, false),
                (false, false, true),
            ] {
                let mut i = Input {
                    mods: Modifiers {
                        alt,
                        ctrl,
                        shift,
                        ..Modifiers::default()
                    },
                    ..Input::default()
                };
                if i.key(&k, &legend()).is_some() {
                    let name = key_name(&k).unwrap();
                    assert!(BINDINGS.iter().any(|&(b, _)| b == name), "{name} acts but is not in BINDINGS");
                }
            }
        }
    }

    #[test]
    fn mouse_maps_to_actions() {
        let (left, right) = (Some(PointerButton::Primary), Some(PointerButton::Secondary));
        let (mut i, a, b) = laid_out();
        let dpr = 2.0;
        // legend: the row toggles, the swatch picks a color, right resets
        i.cursor = Some((50.0, 5.0));
        assert_eq!(i.button(left, true, dpr), Some(Action::File(FileAction::Toggle(a))));
        assert_eq!(i.button(left, false, dpr), None);
        i.cursor = Some((5.0, 15.0));
        assert_eq!(i.button(left, true, dpr), Some(Action::OpenPicker(b)));
        assert_eq!(i.button(right, true, dpr), Some(Action::Display(DisplayAction::Reset(b))));
        i.cursor = Some((50.0, 15.0));
        assert_eq!(i.button(right, true, dpr), Some(Action::Display(DisplayAction::Reset(b))));
        // picks panel: left copies the row's pick, right takes it off
        i.cursor = Some((50.0, 115.0));
        assert_eq!(i.button(left, true, dpr), Some(Action::Pick(PickAction::Copy(Some(1)))));
        assert_eq!(i.button(right, true, dpr), Some(Action::Pick(PickAction::Unpick(Some(1)))));
        // on the scene: Shift + click picks, Shift + right click unpicks
        i.cursor = Some((300.0, 300.0));
        i.mods.shift = true;
        assert_eq!(i.button(left, true, dpr), None);
        assert_eq!(i.button(left, false, dpr), Some(Action::Pick(PickAction::At((300.0, 300.0)))));
        assert_eq!(i.button(right, true, dpr), None);
        assert_eq!(i.button(right, false, dpr), Some(Action::Pick(PickAction::Unpick(None))));
        // a double click: the second one orbits there, in physical pixels
        let mut i = Input {
            cursor: Some((300.0, 300.0)),
            ..Input::default()
        };
        i.button(left, true, dpr);
        assert_eq!(i.button(left, false, dpr), None, "one click");
        i.button(left, true, dpr);
        assert_eq!(i.button(left, false, dpr), Some(Action::View(ViewAction::OrbitAt((600.0, 600.0)))));
        // a drag with a button down on the view
        assert_eq!(i.cursor((310.0, 300.0)), None, "no button down");
        i.button(right, true, dpr);
        assert_eq!(
            i.cursor((320.0, 305.0)),
            Some(Action::View(ViewAction::Navigate(Gesture::Pan { dx: 10.0, dy: 5.0 })))
        );
        // the wheel: the picks panel scrolls, Alt sizes all, a legend row its file's,
        // Shift the field of view, anywhere else a zoom
        let (mut i, a, _) = laid_out();
        let notch = WHEEL_NOTCH;
        i.cursor = Some((50.0, 105.0));
        assert_eq!(
            i.wheel(notch, notch, &legend()),
            Some(Action::Pick(PickAction::Scroll { up: true }))
        );
        assert_eq!(
            i.wheel(-notch, -notch, &legend()),
            Some(Action::Pick(PickAction::Scroll { up: false }))
        );
        i.cursor = Some((300.0, 300.0));
        i.mods.alt = true;
        assert_eq!(
            i.wheel(2.0 * notch, 2.0 * notch, &legend()),
            Some(Action::Display(DisplayAction::Resize { target: None, by: 2 }))
        );
        i.mods.alt = false;
        i.cursor = Some((50.0, 5.0));
        assert_eq!(
            i.wheel(-notch, -notch, &legend()),
            Some(Action::Display(DisplayAction::Resize { target: Some(a), by: -1 }))
        );
        // the legend hidden: its rows are no target, the wheel zooms
        assert_eq!(
            i.wheel(notch, notch, &Panels::default()),
            Some(Action::View(ViewAction::Navigate(Gesture::Zoom { y: notch })))
        );
        i.cursor = Some((300.0, 300.0));
        i.mods.shift = true;
        assert_eq!(i.wheel(0.0, notch, &legend()), Some(Action::View(ViewAction::Fov(-1))));
        i.mods.shift = false;
        assert_eq!(
            i.wheel(notch, notch, &legend()),
            Some(Action::View(ViewAction::Navigate(Gesture::Zoom { y: notch })))
        );
    }

    // Review Focus 4: a pasted fov off the 5° grid stays until a whole notch
    #[test]
    fn a_short_fov_turn_is_no_action() {
        let mut i = Input {
            cursor: Some((300.0, 300.0)),
            mods: Modifiers {
                shift: true,
                ..Modifiers::default()
            },
            ..Input::default()
        };
        let p = Panels::default();
        assert_eq!(i.wheel(0.0, -WHEEL_NOTCH / 3.0, &p), None);
        assert_eq!(i.wheel(0.0, -WHEEL_NOTCH / 3.0, &p), None);
        assert_eq!(i.wheel(0.0, -WHEEL_NOTCH / 2.0, &p), Some(Action::View(ViewAction::Fov(1))));
        assert_eq!(i.wheel(0.0, WHEEL_NOTCH, &p), Some(Action::View(ViewAction::Fov(-1))));
    }

    #[test]
    fn the_open_picker_takes_the_mouse() {
        let (mut i, a, _) = laid_out();
        i.picker_rect = Some(rect(200.0, 0.0, 100.0, 100.0));
        let open = Panels {
            picker: Some(a),
            ..legend()
        };
        let dpr = 2.0;
        let moved = WindowEvent::CursorMoved {
            device_id: DeviceId::dummy(),
            position: (500.0, 100.0).into(),
        };
        assert_eq!(i.picker_event(&moved, &Panels::default(), dpr), None, "closed");
        assert_eq!(i.picker_event(&moved, &open, dpr), Some(None));
        assert_eq!(i.cursor, Some((250.0, 50.0)));
        let press = WindowEvent::MouseInput {
            device_id: DeviceId::dummy(),
            state: ElementState::Pressed,
            button: WinitButton::Left,
        };
        assert_eq!(i.picker_event(&press, &open, dpr), Some(None), "inside");
        assert_eq!(i.ui_events.len(), 2);
        i.cursor = Some((50.0, 5.0));
        assert_eq!(i.picker_event(&press, &open, dpr), Some(Some(Action::ClosePicker)), "outside");
        assert_eq!(i.picker_event(&WindowEvent::Focused(true), &open, dpr), None);
    }

    #[test]
    fn the_pickers_events_are_eguis() {
        let (mut i, a, _) = laid_out();
        i.picker_rect = Some(rect(200.0, 0.0, 100.0, 100.0));
        i.mods = Modifiers {
            alt: true,
            shift: true,
            ..Modifiers::default()
        };
        let open = Panels {
            picker: Some(a),
            ..legend()
        };
        let dpr = 2.0;
        let device_id = DeviceId::dummy();
        let button = |state, button| WindowEvent::MouseInput { device_id, state, button };
        let wheel = |delta| WindowEvent::MouseWheel {
            device_id,
            delta,
            phase: TouchPhase::Moved,
        };
        let (down, up) = (ElementState::Pressed, ElementState::Released);
        let events = [
            WindowEvent::CursorMoved {
                device_id,
                position: (500.0, 120.0).into(),
            },
            button(down, WinitButton::Left),
            button(up, WinitButton::Left),
            button(down, WinitButton::Right),
            button(up, WinitButton::Right),
            button(down, WinitButton::Middle),
            button(up, WinitButton::Middle),
            // egui has no use for it: taken, and nothing kept
            button(down, WinitButton::Back),
            wheel(MouseScrollDelta::LineDelta(1.0, -2.0)),
            wheel(MouseScrollDelta::PixelDelta((3.0, 20.0).into())),
        ];
        for e in &events {
            assert_eq!(i.picker_event(e, &open, dpr), Some(None), "{e:?}");
        }
        // surface.rs pins what each becomes for three-d's egui
        let (at, mods) = ((250.0, 60.0), i.mods);
        let button = |button, pressed| UiEvent::Button { button, pressed, at, mods };
        let want = [
            UiEvent::Moved { at, mods },
            button(PointerButton::Primary, true),
            button(PointerButton::Primary, false),
            button(PointerButton::Secondary, true),
            button(PointerButton::Secondary, false),
            button(PointerButton::Middle, true),
            button(PointerButton::Middle, false),
            UiEvent::Wheel { at, dy: -48.0, mods },
            UiEvent::Wheel { at, dy: 2.399_999_9, mods },
        ];
        assert_eq!(i.ui_events, want);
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
