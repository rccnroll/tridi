//! The picks panel: a row a pick.

// ========================================== Imports ========================================== {{{

use super::{OFF_ALPHA, PANEL_ALPHA, Places};
use crate::{count, pick::list::PanelView};

// }}}

// ======================================== Picks panel ======================================== {{{

/// The picks panel, bottom right, while there are picks and it's open
/// (`view` empty otherwise): each pick in view with its number, index, x y z
/// (right-aligned) and file, those of hidden files dimmed, the one under the
/// cursor (`over`) in bold, and how many are scrolled out; below, what the
/// last copy did (`status`), or how to copy. Returns the rows and their
/// pick, and where the panel is: Ctrl+C on it copies the picks.
pub(super) fn picks_panel(
    ui: &egui::Ui,
    view: &PanelView,
    over: Option<usize>,
    status: Option<&str>,
) -> (Places<usize>, Option<egui::Rect>) {
    let mut rows = vec![];
    if view.rows.is_empty() {
        return (rows, None);
    }
    let shown = egui::Area::new(egui::Id::new("picks panel"))
        .anchor(egui::Align2::RIGHT_BOTTOM, [-12.0, -12.0])
        .interactable(false)
        .show(ui.ctx(), |ui| {
            let fill = ui.visuals().window_fill.gamma_multiply(PANEL_ALPHA);
            egui::Frame::popup(ui.style()).fill(fill).show(ui, |ui| {
                if view.above > 0 {
                    ui.weak(format!("↑ {} more", count::short(view.above)));
                }
                egui::Grid::new("picks").min_col_width(0.0).spacing([10.0, 4.0]).show(ui, |ui| {
                    for (n, cells, name, on) in &view.rows {
                        let fg = ui.visuals().text_color().gamma_multiply(if *on { 1.0 } else { OFF_ALPHA });
                        let text = |t: &str| {
                            let t = egui::RichText::new(t).color(fg);
                            if over == Some(*n) { t.strong().underline() } else { t }
                        };
                        let mut last = ui.label(text(&cells[0]).strong());
                        let first = last.rect;
                        last = ui.label(text(&cells[1]));
                        for c in &cells[2..] {
                            // coordinates and distance right-aligned, so their digits line up
                            last = ui
                                .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.label(text(c).monospace()))
                                .inner;
                        }
                        if let Some(name) = name {
                            last = ui.label(text(name));
                        }
                        rows.push((first.union(last.rect).expand2(egui::vec2(0.0, 2.0)), *n));
                        ui.end_row();
                    }
                });
                if view.below > 0 {
                    ui.weak(format!("↓ {} more", count::short(view.below)));
                }
                ui.weak(status.unwrap_or("click a row or Ctrl+C to copy"));
            });
        });
    (rows, Some(shown.response.rect))
}

// }}}
