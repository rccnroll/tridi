//! The color picker of a file's tint: its state, what a user can do to it,
//! how it's drawn, and its hold on the mouse while it's open.

// ========================================== Imports ========================================== {{{

use egui::{
    Modifiers,
    color_picker::{Alpha, color_picker_color32},
};
use tridi_render::UiEvent;
use winit::event::{ElementState, WindowEvent};

use crate::{
    display::act::pick_tint,
    document::Document,
    file_id::FileId,
    viewer::gestures::{mouse_button, wheel},
};

// }}}

// ========================================= Constants ========================================= {{{

/// The color picker's gap from the legend's rows, past the legend's frame.
const PICKER_GAP: f32 = 20.0;

// }}}

// =========================================== Picker ========================================== {{{

/// The color picker: whose it is, and what it takes of the mouse.
#[derive(Debug, Default)]
pub(crate) struct Picker {
    /// the file whose picker is open: the mouse goes to egui, not to the view
    pub(crate) file: Option<FileId>,
    /// where it was last drawn, logical pixels: a click outside closes it
    pub(crate) rect: Option<egui::Rect>,
    /// the mouse's events for egui while it's open, until the next frame
    pub(crate) events: Vec<UiEvent>,
}

impl Picker {
    /// Esc: closes it if it's open (true); else it quits.
    pub(crate) fn close(&mut self) -> bool {
        self.file.take().is_some()
    }
}

/// One thing a user can do with the color picker.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum PickerAction {
    /// a click on a legend swatch: its file's picker
    Open(FileId),
    /// a press outside it
    Close,
    /// a color it gave the file
    Picked(FileId, [f32; 3]),
}

/// Does what `a` says on the picker, or on the file whose color it picked.
pub(crate) fn act(picker: &mut Picker, doc: &mut Document, a: PickerAction) {
    match a {
        PickerAction::Open(id) => picker.file = Some(id),
        PickerAction::Close => picker.file = None,
        PickerAction::Picked(id, tint) => pick_tint(doc, id, tint),
    }
}

// }}}

// =========================================== Mouse =========================================== {{{

/// The mouse while the picker is open: egui's, as events for the next frame
/// with `mods` down, not the view's nor the legend's; `cursor` follows it.
/// Some if the picker took the event (None for any other event, or with the
/// picker closed); `Some(Some(Close))` on a press outside it, which does
/// nothing else.
#[expect(clippy::option_option, reason = "taken or not, and what taking it does")]
pub(crate) fn capture(
    picker: &mut Picker,
    e: &WindowEvent,
    cursor: &mut Option<(f32, f32)>,
    mods: Modifiers,
    dpr: f32,
) -> Option<Option<PickerAction>> {
    picker.file?;
    #[expect(clippy::wildcard_enum_match_arm, reason = "the mouse's events; the others go on as usual")]
    let ui = match e {
        WindowEvent::CursorMoved { position, .. } => {
            let at = position.to_logical::<f32>(f64::from(dpr));
            let at = (at.x, at.y);
            *cursor = Some(at);
            Some(UiEvent::Moved { at, mods })
        }
        WindowEvent::MouseInput { state, button, .. } => {
            let pressed = *state == ElementState::Pressed;
            let inside = (picker.rect.zip(*cursor)).is_some_and(|(r, (x, y))| r.contains(egui::pos2(x, y)));
            if pressed && !inside {
                return Some(Some(PickerAction::Close));
            }
            (mouse_button(*button).zip(*cursor)).map(|(button, at)| UiEvent::Button { button, pressed, at, mods })
        }
        WindowEvent::MouseWheel { delta, .. } => cursor.map(|at| UiEvent::Wheel {
            at,
            dy: wheel(*delta, dpr),
            mods,
        }),
        _ => return None,
    };
    picker.events.extend(ui);
    Some(None)
}

// }}}

// =========================================== Widget ========================================== {{{

/// The color picker of file `id`'s tint, `color` as on screen (sRGB, as the
/// swatch draws it): egui's, without alpha, right of the legend at the
/// height of the file's row. Returns where it is, so a click outside closes
/// it, and whether the color changed; None if the file has no row (the
/// legend hidden).
pub(crate) fn picker(ui: &egui::Ui, rows: &[(egui::Rect, FileId)], id: FileId, color: &mut [f32; 3]) -> Option<(egui::Rect, bool)> {
    let (row, _) = rows.iter().find(|(_, f)| *f == id)?;
    // past the legend's widest row and its frame
    let right = rows.iter().map(|(r, _)| r.max.x).fold(row.max.x, f32::max);
    let [r8, g8, b8] = color.map(byte);
    let mut c = egui::Color32::from_rgb(r8, g8, b8);
    let shown = egui::Area::new(egui::Id::new("picker"))
        .fixed_pos(egui::pos2(right + PICKER_GAP, row.min.y))
        .order(egui::Order::Foreground)
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style())
                .show(ui, |ui| color_picker_color32(ui, &mut c, Alpha::Opaque))
                .inner
        });
    if shown.inner {
        *color = [c.r(), c.g(), c.b()].map(unbyte);
    }
    Some((shown.response.rect, shown.inner))
}

/// A 0..1 channel as a byte.
pub(crate) fn byte(v: f32) -> u8 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to 0..255 first"
    )]
    let b = (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    b
}

/// A byte as a 0..1 channel: `byte`'s inverse.
fn unbyte(b: u8) -> f32 {
    f32::from(b) / 255.0
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use egui::PointerButton;
    use winit::event::{DeviceId, MouseButton as WinitButton, MouseScrollDelta, TouchPhase};

    /// A file's picker, open and drawn at x 200..300, y 0..100.
    fn opened() -> Picker {
        Picker {
            file: Some(FileId(0)),
            rect: Some(egui::Rect::from_min_size(egui::pos2(200.0, 0.0), egui::vec2(100.0, 100.0))),
            ..Picker::default()
        }
    }

    #[test]
    fn esc_closes_the_picker_before_it_quits() {
        let mut picker = Picker {
            file: Some(FileId(1)),
            ..Picker::default()
        };
        assert!(picker.close(), "the first Esc closes the picker");
        assert_eq!(picker.file, None);
        assert!(!picker.close(), "the next one quits");
    }

    #[test]
    fn the_open_picker_takes_the_mouse() {
        let (mut open, mut cursor, mods) = (opened(), None, Modifiers::default());
        let dpr = 2.0;
        let moved = WindowEvent::CursorMoved {
            device_id: DeviceId::dummy(),
            position: (500.0, 100.0).into(),
        };
        assert_eq!(capture(&mut Picker::default(), &moved, &mut cursor, mods, dpr), None, "closed");
        assert_eq!(capture(&mut open, &moved, &mut cursor, mods, dpr), Some(None));
        assert_eq!(cursor, Some((250.0, 50.0)));
        let press = WindowEvent::MouseInput {
            device_id: DeviceId::dummy(),
            state: ElementState::Pressed,
            button: WinitButton::Left,
        };
        assert_eq!(capture(&mut open, &press, &mut cursor, mods, dpr), Some(None), "inside");
        assert_eq!(open.events.len(), 2);
        cursor = Some((50.0, 5.0));
        assert_eq!(
            capture(&mut open, &press, &mut cursor, mods, dpr),
            Some(Some(PickerAction::Close)),
            "outside"
        );
        assert_eq!(capture(&mut open, &WindowEvent::Focused(true), &mut cursor, mods, dpr), None);
    }

    #[test]
    fn the_pickers_events_are_eguis() {
        let (mut open, mut cursor) = (opened(), None);
        let mods = Modifiers {
            alt: true,
            shift: true,
            ..Modifiers::default()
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
            assert_eq!(capture(&mut open, e, &mut cursor, mods, dpr), Some(None), "{e:?}");
        }
        // surface.rs pins what each becomes for three-d's egui
        let at = (250.0, 60.0);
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
        assert_eq!(open.events, want);
    }

    // a color picked shows on the cloud as in the picker: the byte it picked
    // is the byte the swatch and the shader write
    #[test]
    fn picked_bytes_come_back() {
        for b in 0..=u8::MAX {
            assert_eq!(byte(unbyte(b)), b);
        }
        assert_eq!(unbyte(255), 1.0);
    }
}

// }}}
