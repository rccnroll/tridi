//! What's drawn over the scene and under the panels: the picks' markers and
//! N's lines.

// ========================================== Imports ========================================== {{{

use tridi_formats::color_byte;

use crate::viewer::normals::Line;

// }}}

// ========================================= Constants ========================================= {{{

/// N's lines see-through, so the cloud shows between and under them; the
/// ones facing away are opaque.
const NORMAL_ALPHA: f32 = 0.6;

/// A normal line shorter than this (logical px, it points at the eye or
/// away from it) is drawn as a dot, so a wrong one still shows.
const NORMAL_DOT: f32 = 1.5;

// }}}

// =========================================== Marks =========================================== {{{

/// The picks' markers, over the scene and under the panels: a ring and a dot, outlined so they
/// read on any color, and the pick's number; the one whose panel row is
/// under the cursor (`over`, 0-based) bigger, in the accent color.
pub(super) fn draw_marks(ui: &egui::Ui, marks: &[(usize, (f32, f32))], over: Option<usize>) {
    let painter = scene_painter(ui);
    let (text, halo, accent) = (
        ui.visuals().strong_text_color(),
        ui.visuals().window_fill,
        ui.visuals().selection.bg_fill,
    );
    for &(n, (x, y)) in marks {
        let c = egui::pos2(x, y);
        let lit = over == n.checked_sub(1);
        let (fg, r, w) = if lit { (accent, 10.0, 2.5_f32) } else { (text, 6.0, 1.5_f32) };
        painter.circle_stroke(c, r, egui::Stroke::new(w + 2.0, halo));
        painter.circle_stroke(c, r, egui::Stroke::new(w, fg));
        painter.circle_filled(c, 1.5, fg);
        let at = c + egui::vec2(r + 2.0, -r);
        let font = egui::FontId::proportional(13.0);
        // the number outlined too: drawn in the halo color around, then on top
        for (dx, dy) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0)] {
            painter.text(
                at + egui::vec2(dx, dy),
                egui::Align2::LEFT_BOTTOM,
                n.to_string(),
                font.clone(),
                halo,
            );
        }
        painter.text(at, egui::Align2::LEFT_BOTTOM, n.to_string(), font, fg);
    }
}

/// N's lines, over the scene and under the picks' markers and the panels,
/// 1 px: each in its file's color (`colors`, by file), see-through so the
/// cloud shows, or opaque in `away` when its normal faces away from the eye,
/// so a flipped patch stands out. A line too short to see (a normal along
/// the line of sight) is a dot, 2 px, 3 px if it faces away.
pub(super) fn draw_normals(ui: &egui::Ui, lines: &[Line], colors: &[[f32; 3]], away: [f32; 3]) {
    if lines.is_empty() {
        return;
    }
    let painter = scene_painter(ui);
    let rgba =
        |[r, g, b]: [f32; 3], a: f32| egui::Color32::from_rgba_unmultiplied(color_byte(r), color_byte(g), color_byte(b), color_byte(a));
    let warning = rgba(away, 1.0);
    for l in lines {
        let (color, dot) = if l.away {
            (warning, 1.5_f32)
        } else {
            (colors.get(l.file).map_or(warning, |c| rgba(*c, NORMAL_ALPHA)), 1.0_f32)
        };
        let (from, to) = (egui::pos2(l.from.0, l.from.1), egui::pos2(l.to.0, l.to.1));
        if from.distance(to) < NORMAL_DOT {
            painter.circle_filled(from, dot, color);
        } else {
            painter.line_segment([from, to], egui::Stroke::new(1.0_f32, color));
        }
    }
}

/// What's drawn over the scene and under the panels: the picks' markers and
/// N's lines, one layer, in the order they're drawn.
fn scene_painter(ui: &egui::Ui) -> egui::Painter {
    ui.ctx()
        .layer_painter(egui::LayerId::new(egui::Order::Background, egui::Id::new("picks")))
}

// }}}
