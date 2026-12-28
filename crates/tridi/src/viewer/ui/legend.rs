//! The legend: a row a file, its swatch, its size and how it's drawn.

// ========================================== Imports ========================================== {{{

use tridi_formats::color_byte;

use super::{OFF_ALPHA, Places, panel};
use crate::{
    color::ColorMode,
    count,
    display::{Switch, styles::Look},
    document::{Entry, State},
    file_id::FileId,
};

// }}}

// ========================================= Constants ========================================= {{{

/// How much a swatch's click area outgrows it on each side, logical pixels.
const SWATCH_SLACK: f32 = 2.0;

// }}}

// =========================================== Legend ========================================== {{{

/// The legend, top left: each file with its tint, its size, and from `looks`
/// (one per file) its points' size in px if not the others', its color mode
/// if not auto and its own switches (W S B N) if not the others'; the ones turned off, still loading or failed dimmed, the
/// one under the cursor (`hover`) in bold. Returns the rows and their file,
/// and the swatches of the files shown and their file.
pub(super) fn legend(ui: &egui::Ui, files: &[Entry], looks: &[Option<Look>], hover: Option<FileId>) -> (Places<FileId>, Places<FileId>) {
    let (mut rows, mut swatches) = (vec![], vec![]);
    panel(ui, "legend", egui::Align2::LEFT_TOP, [12.0, 12.0], &mut |ui| {
        egui::Grid::new("files").min_col_width(0.0).spacing([10.0, 4.0]).show(ui, |ui| {
            for (i, f) in files.iter().enumerate() {
                let look = looks.get(i).and_then(Option::as_ref);
                let (on, tint, count) = match &f.state {
                    State::Shown {
                        caps,
                        count,
                        loading,
                        skipped,
                        ..
                    } => {
                        let more = match (loading, skipped) {
                            (true, _) => ", loading…".to_owned(),
                            (false, 0) => String::new(),
                            (false, n) => format!(", {} solids skipped", count::short(*n)),
                        };
                        let size = (look.and_then(|l| l.size)).map_or_else(String::new, |px| format!(", {}", points_text(px)));
                        let colors = look
                            .and_then(|l| l.mode.as_ref())
                            .map_or_else(String::new, |m| format!(", {}", mode_label(m)));
                        let own: Vec<&str> = (look.iter().flat_map(|l| &l.switches))
                            .flat_map(|&(s, on)| [", ", switch_label(s, on)])
                            .collect();
                        let own = own.concat();
                        (
                            f.visible,
                            look.and_then(|l| l.swatch),
                            format!("{}{size}{colors}{own}{more}", f.counted(*count, caps.unit(), count::short)),
                        )
                    }
                    State::Loading => (false, None, "loading…".to_owned()),
                    State::Failed => (false, None, "failed".to_owned()),
                };
                let alpha = if on { 1.0 } else { OFF_ALPHA };
                let fg = ui.visuals().text_color().gamma_multiply(alpha);
                let text = |t: String| egui::RichText::new(t).color(fg);
                let (r, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
                if let Some(c) = tint {
                    // the palette is written to the screen as is: sRGB
                    let [r8, g8, b8] = c.map(color_byte);
                    let c = egui::Color32::from_rgb(r8, g8, b8).gamma_multiply(alpha);
                    ui.painter().rect_filled(r, 2.0, c);
                } else {
                    // any other color: an empty square
                    ui.painter()
                        .rect_stroke(r, 2.0, egui::Stroke::new(1.0_f32, fg), egui::StrokeKind::Inside);
                }
                if matches!(f.state, State::Shown { .. }) {
                    // a little bigger than drawn, to be easy to hit
                    swatches.push((r.expand(SWATCH_SLACK), f.id));
                }
                let name = text(f.name.clone());
                ui.label(if hover == Some(f.id) { name.strong().underline() } else { name });
                let last = ui.label(text(count));
                // half the grid's spacing above and below: no gap between rows
                rows.push((r.union(last.rect).expand2(egui::vec2(0.0, 2.0)), f.id));
                ui.end_row();
            }
        });
    });
    (rows, swatches)
}

/// A switch (W S B N) turned on or off, as the legend and the status line say it.
pub(super) fn switch_label(s: Switch, on: bool) -> &'static str {
    match (s, on) {
        (Switch::Wire, true) => "wireframe",
        (Switch::Wire, false) => "no wireframe",
        (Switch::Shading, true) => "shading flipped",
        (Switch::Shading, false) => "shading as read",
        (Switch::Cull, true) => "back faces hidden",
        (Switch::Cull, false) => "back faces shown",
        // "normals" alone is the color mode
        (Switch::Normals, true) => "normal lines",
        (Switch::Normals, false) => "no normal lines",
    }
}

/// A color mode as the legend and the status line name it.
pub(super) fn mode_label(m: &ColorMode) -> &str {
    match m {
        ColorMode::Auto => "auto",
        ColorMode::Rgb => "RGB",
        ColorMode::Tint => "tint",
        ColorMode::Normals => "normals",
        ColorMode::Axis(0) => "X ramp",
        ColorMode::Axis(1) => "Y ramp",
        ColorMode::Axis(_) => "Z ramp",
        ColorMode::Field(name) => name,
        ColorMode::Height => "height",
    }
}

/// A point size, `px` logical pixels, as the legend and the status line say it.
pub(super) fn points_text(px: f32) -> String {
    format!("points {px:.1} px")
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;

    // the legend and the status line say a size the same way
    #[test]
    fn point_sizes_in_px() {
        assert_eq!(points_text(1.024), "points 1.0 px");
        assert_eq!(points_text(18.626_45), "points 18.6 px");
    }

    #[test]
    fn mode_labels() {
        let modes = [
            ColorMode::Rgb,
            ColorMode::Tint,
            ColorMode::Normals,
            ColorMode::Axis(0),
            ColorMode::Axis(1),
            ColorMode::Axis(2),
        ];
        let labels: Vec<&str> = modes.iter().map(mode_label).collect();
        assert_eq!(labels, ["RGB", "tint", "normals", "X ramp", "Y ramp", "Z ramp"]);
        assert_eq!(mode_label(&ColorMode::Field("intensity".into())), "intensity");
    }
}

// }}}
