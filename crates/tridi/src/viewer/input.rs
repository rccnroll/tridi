//! Keys and mouse turned into actions, by what the last frame drew under the
//! cursor. Only input state lives here: which key is which action is in
//! `keymap`, what makes a click or a wheel step in `gestures`, the color
//! picker's hold on the mouse in `ui::picker`.

// ========================================== Imports ========================================== {{{

use egui::{Modifiers, PointerButton};
use std::time::Instant;
use winit::{keyboard::Key, window::CursorIcon};

use super::{
    action::Action,
    gestures::{fov_steps, is_double, left_click, pans, shift_click, size_notches},
    keymap::{self, KeyContext},
    overlay::{Click, click, row},
    ui::{Panels, picker::PickerAction},
};
use crate::{
    camera::{ViewAction, navigate::Gesture},
    display::act::DisplayAction,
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
}

impl Input {
    /// A key pressed: its action, None for a key that does nothing.
    pub(crate) fn key(&mut self, key: &Key, p: &Panels) -> Option<Action> {
        let cx = KeyContext {
            target: self.target(p),
            shift: self.mods.shift,
            on_picks_panel: (self.panel_rect.zip(self.cursor)).is_some_and(|(r, (x, y))| r.contains(egui::pos2(x, y))),
        };
        keymap::action(key, self.mods, &cx)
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
                (Some(PointerButton::Primary), Click::Swatch(id)) => Some(Action::Picker(PickerAction::Open(id))),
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

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        camera::views::Preset,
        display::act::Switch,
        viewer::{gestures::WHEEL_NOTCH, ui::PanelAction},
    };
    use winit::keyboard::{NamedKey, SmolStr};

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
            (ch("?"), none, Some(Action::Panel(PanelAction::Help))),
            (named(NamedKey::F1), none, Some(Action::Panel(PanelAction::Help))),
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
            (ch("i"), none, Some(Action::Panel(PanelAction::Legend))),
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
    fn mouse_maps_to_actions() {
        let (left, right) = (Some(PointerButton::Primary), Some(PointerButton::Secondary));
        let (mut i, a, b) = laid_out();
        let dpr = 2.0;
        // legend: the row toggles, the swatch picks a color, right resets
        i.cursor = Some((50.0, 5.0));
        assert_eq!(i.button(left, true, dpr), Some(Action::File(FileAction::Toggle(a))));
        assert_eq!(i.button(left, false, dpr), None);
        i.cursor = Some((5.0, 15.0));
        assert_eq!(i.button(left, true, dpr), Some(Action::Picker(PickerAction::Open(b))));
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
}

// }}}
