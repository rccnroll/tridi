//! The key table: every key the window answers and the action it is, one
//! row each. A new key is a new row, and its line in `KEYS`; a named key (F5,
//! Home) also needs its name in `key_name`.

// ========================================== Imports ========================================== {{{

use egui::Modifiers;
use winit::keyboard::{Key, NamedKey};

use super::{action::Action, ui::PanelAction};
use crate::{
    camera::{ViewAction, views::Preset},
    display::act::{DisplayAction, Switch},
    document::FileAction,
    file_id::FileId,
    pick::PickAction,
};

// }}}

// ========================================== Binding ========================================== {{{

/// The modifiers a binding asks for; the ones it doesn't name are let through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum When {
    Any,
    Ctrl,
    NoCtrl,
    Alt,
}

impl When {
    fn matches(self, mods: Modifiers) -> bool {
        match self {
            Self::Any => true,
            Self::Ctrl => mods.ctrl,
            Self::NoCtrl => !mods.ctrl,
            Self::Alt => mods.alt,
        }
    }
}

/// What a key's action depends on, beyond the key.
pub(crate) struct KeyContext {
    /// the file whose legend row is under the mouse: a display key acts on
    /// it; None, on all files
    pub(crate) target: Option<FileId>,
    pub(crate) mods: Modifiers,
    /// the mouse is on the picks panel: Ctrl+C copies the picks, not the view
    pub(crate) on_picks_panel: bool,
}

/// A key and what it does.
struct Binding {
    /// the key as `key_name` names it
    key: &'static str,
    when: When,
    /// its label in `KEYS`: a test checks that the help has it
    #[cfg_attr(not(test), expect(dead_code, reason = "only a test reads it, against KEYS"))]
    help: &'static str,
    action: fn(&KeyContext) -> Action,
}

/// A row of the table, on one line.
const fn bind(key: &'static str, when: When, help: &'static str, action: fn(&KeyContext) -> Action) -> Binding {
    Binding { key, when, help, action }
}

// }}}

// =========================================== Table =========================================== {{{

/// Every key the window answers. No key and modifiers match two rows (a
/// test checks it), so their order doesn't matter.
const BINDINGS: &[Binding] = &[
    // the view
    bind("1", When::Any, "1 3 7 9", |_| Action::View(ViewAction::SetView(Preset::Front))),
    bind("3", When::Any, "1 3 7 9", |_| Action::View(ViewAction::SetView(Preset::Right))),
    bind("7", When::Any, "1 3 7 9", |_| Action::View(ViewAction::SetView(Preset::Top))),
    bind("9", When::Any, "1 3 7 9", |_| Action::View(ViewAction::SetView(Preset::Iso))),
    bind("h", When::Any, "H J K L", |cx| step(cx, -1.0, 0.0)),
    bind("j", When::Any, "H J K L", |cx| step(cx, 0.0, 1.0)),
    bind("k", When::Any, "H J K L", |cx| step(cx, 0.0, -1.0)),
    bind("l", When::Any, "H J K L", |cx| step(cx, 1.0, 0.0)),
    bind("[", When::Any, "shift + wheel, [ ]", |_| Action::View(ViewAction::Fov(-1))),
    bind("]", When::Any, "shift + wheel, [ ]", |_| Action::View(ViewAction::Fov(1))),
    bind("o", When::Any, "O", |_| Action::View(ViewAction::Ortho)),
    bind("r", When::Any, "R", |_| Action::View(ViewAction::Reset)),
    bind("c", When::Ctrl, "Ctrl+C, Ctrl+V", copy),
    bind("v", When::Ctrl, "Ctrl+C, Ctrl+V", |_| Action::View(ViewAction::Paste)),
    bind("x", When::Any, "X, G", |_| Action::View(ViewAction::Axes)),
    bind("g", When::Any, "X, G", |_| Action::View(ViewAction::Grid)),
    // how the files are drawn
    bind("+", When::Any, "+ - or alt + wheel", |cx| resize(cx, 1)),
    bind("=", When::Any, "+ - or alt + wheel", |cx| resize(cx, 1)),
    bind("-", When::Any, "+ - or alt + wheel", |cx| resize(cx, -1)),
    bind("c", When::NoCtrl, "C", |cx| Action::Display(DisplayAction::Cycle(cx.target))),
    bind("w", When::Any, "W S B", |cx| flip(cx, Switch::Wire)),
    bind("s", When::Any, "W S B", |cx| flip(cx, Switch::Shading)),
    bind("b", When::Any, "W S B", |cx| flip(cx, Switch::Cull)),
    bind("n", When::Any, "N", |cx| flip(cx, Switch::Normals)),
    // the files and the legend
    bind("a", When::Any, "A", |_| Action::File(FileAction::ToggleAll)),
    bind("i", When::Any, "I", |_| Action::Panel(PanelAction::Legend)),
    // the picks
    bind("p", When::Any, "P", |_| Action::Pick(PickAction::Panel)),
    bind("delete", When::Any, "Delete", |_| Action::Pick(PickAction::Clear)),
    // the window
    bind("f12", When::Any, "F12", |_| Action::Screenshot),
    bind("f11", When::Any, "F11 or alt + Enter", |_| Action::Fullscreen),
    bind("enter", When::Alt, "F11 or alt + Enter", |_| Action::Fullscreen),
    bind("?", When::Any, "? or F1", |_| Action::Panel(PanelAction::Help)),
    bind("f1", When::Any, "? or F1", |_| Action::Panel(PanelAction::Help)),
    bind("q", When::Any, "Q or Esc", |_| Action::Quit),
    bind("escape", When::Any, "Q or Esc", |_| Action::Escape),
];

/// H J K L, vim's left, down, up, right: as a drag that way, with Shift a pan.
fn step(cx: &KeyContext, dx: f32, dy: f32) -> Action {
    if cx.mods.shift {
        Action::View(ViewAction::Pan { dx, dy })
    } else {
        Action::View(ViewAction::Orbit { dx, dy })
    }
}

/// Ctrl+C: on the picks panel the picks, anywhere else the view.
fn copy(cx: &KeyContext) -> Action {
    if cx.on_picks_panel {
        Action::Pick(PickAction::Copy(None))
    } else {
        Action::View(ViewAction::CopyView)
    }
}

/// + and -: the point size `by` steps bigger.
fn resize(cx: &KeyContext, by: i32) -> Action {
    Action::Display(DisplayAction::Resize { target: cx.target, by })
}

/// W S B N: meshes' wireframe, flat or smooth, back faces, the normals.
fn flip(cx: &KeyContext, switch: Switch) -> Action {
    Action::Display(DisplayAction::Flip { switch, target: cx.target })
}

// }}}

// =========================================== Lookup ========================================== {{{

/// What `key` does in `cx`, None for a key that does nothing.
pub(crate) fn action(key: &Key, cx: &KeyContext) -> Option<Action> {
    let name = key_name(key)?;
    let b = BINDINGS.iter().find(|b| b.key == name && b.when.matches(cx.mods))?;
    Some((b.action)(cx))
}

/// A key as the table names it: a character in lower case, a named key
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

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::viewer::KEYS;
    use winit::keyboard::SmolStr;

    #[test]
    fn no_input_has_two_bindings() {
        for b in BINDINGS {
            for mix in 0..8 {
                let mods = Modifiers {
                    alt: mix & 1 != 0,
                    ctrl: mix & 2 != 0,
                    shift: mix & 4 != 0,
                    ..Modifiers::default()
                };
                let n = BINDINGS.iter().filter(|o| o.key == b.key && o.when.matches(mods)).count();
                assert!(n <= 1, "{} {mods:?}: {n} bindings", b.key);
            }
        }
    }

    #[test]
    fn every_binding_is_in_the_help() {
        for Binding { key, help, .. } in BINDINGS {
            // a key's own line: indented under its group, its help after it
            assert!(KEYS.contains(&format!("\n    {help}  ")), "{key}: {help}");
        }
    }

    // a row whose key `key_name` never returns would answer nothing
    #[test]
    fn every_binding_names_a_key_tridi_reads() {
        let named = [
            NamedKey::Escape,
            NamedKey::Delete,
            NamedKey::Enter,
            NamedKey::F1,
            NamedKey::F11,
            NamedKey::F12,
        ];
        // winit sends Space as a named key
        let typed = ('!'..='~').map(|c| Key::Character(SmolStr::new(c.to_string())));
        let read: Vec<String> = typed.chain(named.map(Key::Named)).filter_map(|k| key_name(&k)).collect();
        for b in BINDINGS {
            assert!(read.iter().any(|name| name == b.key), "{}", b.key);
        }
    }
}

// }}}
