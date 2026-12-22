//! What's drawn over the scene with egui, a file each: the legend, the keys
//! and the bottom lines, the color picker, the picks panel, the marks. Here,
//! `draw` puts them together and leaves where a click can land (`Hits`);
//! and the legend and the keys turned on or off.

// ======================================== Sub-modules ======================================== {{{

pub(crate) mod help;
mod legend;
mod marks;
pub(crate) mod picker;
mod picks;

// }}}

// ========================================== Imports ========================================== {{{

use crate::{display::styles::Look, document::Entry, file_id::FileId, pick::list::PanelView, viewer::normals::Line};

// }}}

// ========================================= Constants ========================================= {{{

/// The legend's dimming of a file turned off, and the panels' see-through.
const OFF_ALPHA: f32 = 0.35;

const PANEL_ALPHA: f32 = 0.75;

// }}}

// ========================================== Panels =========================================== {{{

/// What shows over the scene.
#[derive(Debug, Default)]
pub(crate) struct Panels {
    /// I: the legend, on from the start with several files
    pub(crate) legend: bool,
    /// ? or F1: the keys
    pub(crate) help: bool,
}

/// One thing a user can do to the panels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PanelAction {
    /// I: the legend
    Legend,
    /// ? or F1: the keys
    Help,
}

/// Does what `a` says on the panels.
pub(crate) fn act(panels: &mut Panels, a: PanelAction) {
    match a {
        PanelAction::Legend => panels.legend = !panels.legend,
        PanelAction::Help => panels.help = !panels.help,
    }
}

// }}}

// ============================================ Hits =========================================== {{{

/// Places on screen, logical pixels, and the file (its id) or pick (its
/// place in the picks) each is of.
type Places<T> = Vec<(egui::Rect, T)>;

/// Where the last frame drew what a click can land on, logical pixels.
#[derive(Default)]
pub(crate) struct Hits {
    /// the legend's rows and their file: a click toggles it
    pub(crate) rows: Vec<(egui::Rect, FileId)>,
    /// the legend's swatches and their file: a click opens its picker
    pub(crate) swatches: Vec<(egui::Rect, FileId)>,
    /// the picks panel's rows and their pick (its place in the picks): a click copies it
    pub(crate) panel_rows: Vec<(egui::Rect, usize)>,
    /// where the picks panel is, while it shows: Ctrl+C on it copies the
    /// picks, anywhere else the view
    pub(crate) panel_rect: Option<egui::Rect>,
    /// where the color picker is, while it shows: a click outside closes it
    pub(crate) picker_rect: Option<egui::Rect>,
}

/// What a click on the legend lands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Click {
    /// the file's swatch: its color picker
    Swatch(FileId),
    /// the rest of the file's row: it turns off or on
    Row(FileId),
}

/// What a click at `cursor` lands on in the legend: a swatch first, then a row.
pub(crate) fn click(rows: &[(egui::Rect, FileId)], swatches: &[(egui::Rect, FileId)], cursor: Option<(f32, f32)>) -> Option<Click> {
    row(swatches, cursor)
        .map(Click::Swatch)
        .or_else(|| row(rows, cursor).map(Click::Row))
}

/// What the row under the cursor is of: a legend row's file, a pick row's pick.
pub(crate) fn row<T: Copy>(rows: &[(egui::Rect, T)], cursor: Option<(f32, f32)>) -> Option<T> {
    let (x, y) = cursor?;
    rows.iter().find(|(r, _)| r.contains(egui::pos2(x, y))).map(|(_, i)| *i)
}

// }}}

// ============================================ Draw =========================================== {{{

/// What a frame's panels are drawn from.
pub(crate) struct UiFrame<'a> {
    pub(crate) entries: &'a [Entry],
    /// what each file's legend row says of how it's drawn
    pub(crate) looks: &'a [Option<Look>],
    /// the file whose legend row is under the cursor
    pub(crate) hover: Option<FileId>,
    /// the pick whose panel row is under the cursor
    pub(crate) over: Option<usize>,
    pub(crate) panels: &'a Panels,
    /// the status line, empty for none
    pub(crate) status: &'a str,
    /// the file whose color picker is open
    pub(crate) picker: Option<FileId>,
    /// the picks panel's rows, none while it's closed
    pub(crate) panel_view: &'a PanelView,
    /// what the last copy, paste or screenshot did
    pub(crate) note: Option<&'a str>,
    /// N's lines, their colors by file, and the one of those facing away
    pub(crate) normal_lines: &'a [Line],
    pub(crate) line_colors: &'a [[f32; 3]],
    pub(crate) away: [f32; 3],
    /// the picks' markers: their number, from 1, and where
    pub(crate) marks: &'a [(usize, (f32, f32))],
}

/// Draws what's over the scene and leaves in `hits` where a click can land.
/// egui gets no input but the color picker's: the window hit-tests the rows
/// and swatches itself. The picker changes `tint`, its file's color; true
/// if it did.
pub(crate) fn draw(ui: &mut egui::Ui, frame: &UiFrame, hits: &mut Hits, tint: &mut Option<[f32; 3]>) -> bool {
    if frame.panels.help {
        help::help(ui);
    }
    (hits.rows, hits.swatches) = if frame.panels.legend {
        legend::legend(ui, frame.entries, frame.looks, frame.hover)
    } else {
        (vec![], vec![])
    };
    help::hint(ui, frame.entries, frame.panels.help, frame.status);
    let shown = (frame.picker.zip(tint.as_mut())).and_then(|(id, c)| picker::picker(ui, &hits.rows, id, c));
    hits.picker_rect = shown.map(|(r, _)| r);
    (hits.panel_rows, hits.panel_rect) = picks::picks_panel(ui, frame.panel_view, frame.over, frame.note);
    if let Some(s) = frame.note.filter(|_| frame.panel_view.rows.is_empty()) {
        help::note(ui, s);
    }
    marks::draw_normals(ui, frame.normal_lines, frame.line_colors, frame.away);
    marks::draw_marks(ui, frame.marks, frame.over);
    shown.is_some_and(|(_, changed)| changed)
}

/// A panel anchored `at` a corner, `off` from it, that takes no input.
fn panel(ui: &egui::Ui, id: &str, at: egui::Align2, off: [f32; 2], add: &mut dyn FnMut(&mut egui::Ui)) {
    egui::Area::new(egui::Id::new(id))
        .anchor(at, off)
        .interactable(false)
        .show(ui.ctx(), |ui| {
            // see-through, so the scene shows under it
            let fill = ui.visuals().window_fill.gamma_multiply(PANEL_ALPHA);
            egui::Frame::popup(ui.style()).fill(fill).show(ui, add)
        });
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swatch_click_is_not_a_toggle() {
        let rect = |x0, y0, x1, y1| egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1));
        let (a, b) = (FileId(0), FileId(1));
        let rows = [(rect(10.0, 10.0, 200.0, 26.0), a), (rect(10.0, 26.0, 200.0, 42.0), b)];
        let swatches = [(rect(10.0, 12.0, 24.0, 24.0), a), (rect(10.0, 28.0, 24.0, 40.0), b)];
        assert_eq!(click(&rows, &swatches, Some((15.0, 30.0))), Some(Click::Swatch(b)));
        assert_eq!(click(&rows, &swatches, Some((100.0, 30.0))), Some(Click::Row(b)));
        assert_eq!(click(&rows, &swatches, Some((100.0, 18.0))), Some(Click::Row(a)));
        assert_eq!(click(&rows, &swatches, Some((300.0, 18.0))), None);
        assert_eq!(click(&rows, &swatches, None), None);
    }
}

// }}}
