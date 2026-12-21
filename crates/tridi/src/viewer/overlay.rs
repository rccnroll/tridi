//! What's drawn over the scene with egui: the legend, the keys, the hint,
//! the picks panel and the picks' markers.

// ========================================== Imports ========================================== {{{

use egui::{
    self,
    color_picker::{Alpha, color_picker_color32},
};

use super::{KEYS, document::Entry, load::State, normals::Line};
use crate::{
    camera::views::FOV,
    count,
    display::{ColorMode, point_size},
    file_id::FileId,
};

// }}}

// ========================================= Constants ========================================= {{{

/// The legend's dimming of a file turned off, and the panels' see-through.
const OFF_ALPHA: f32 = 0.35;

const PANEL_ALPHA: f32 = 0.75;

/// How much a swatch's click area outgrows it on each side, logical pixels.
const SWATCH_SLACK: f32 = 2.0;

/// The gap between the keys' hint and the status line, logical pixels.
const STATUS_GAP: f32 = 24.0;

/// The color picker's gap from the legend's rows, past the legend's frame.
const PICKER_GAP: f32 = 20.0;

/// N's lines see-through, so the cloud shows between and under them; the
/// ones facing away are opaque.
const NORMAL_ALPHA: f32 = 0.6;

/// A normal line shorter than this (logical px, it points at the eye or
/// away from it) is drawn as a dot, so a wrong one still shows.
const NORMAL_DOT: f32 = 1.5;

// }}}

// ========================================== Overlay ========================================== {{{

/// Places on screen, logical pixels, and the file (its id) or pick (its
/// place in the picks) each is of.
pub(crate) type Hits<T> = Vec<(egui::Rect, T)>;

/// What a file's legend row says of how it's drawn, beyond its name.
pub(crate) struct Look {
    /// the swatch: the tint while the points (or the mesh) show it
    pub(crate) swatch: Option<[f32; 3]>,
    /// its point size as drawn, logical px, when it isn't all files'
    pub(crate) size: Option<f32>,
    /// its color mode, when it isn't auto; auto, when it keeps that against all files' mode
    pub(crate) mode: Option<ColorMode>,
}

/// A color mode as the legend names it.
pub(crate) fn mode_label(m: &ColorMode) -> &str {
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

/// What's drawn over the scene; egui gets no input but the color picker's,
/// the window hit-tests the legend's rows and swatches itself. Top left,
/// with `legend`: each file with its tint, its size, and from `looks` (one
/// per file) its points' size in px if not the others' and its color mode if not
/// auto; the ones turned off, still loading or failed dimmed, the one under
/// the cursor (`hover`) in bold. Top right, with `help`, the keys. Returns
/// the legend's rows and their file, and the swatches of the files shown and
/// their file: both empty without it.
pub(crate) fn overlay(
    ui: &egui::Ui,
    files: &[Entry],
    looks: &[Option<Look>],
    hover: Option<FileId>,
    legend: bool,
    help: bool,
) -> (Hits<FileId>, Hits<FileId>) {
    let panel = |id: &str, at: egui::Align2, off: [f32; 2], add: &mut dyn FnMut(&mut egui::Ui)| {
        egui::Area::new(egui::Id::new(id))
            .anchor(at, off)
            .interactable(false)
            .show(ui.ctx(), |ui| {
                // see-through, so the scene shows under it
                let fill = ui.visuals().window_fill.gamma_multiply(PANEL_ALPHA);
                egui::Frame::popup(ui.style()).fill(fill).show(ui, add)
            });
    };
    if help {
        panel("help", egui::Align2::RIGHT_TOP, [-12.0, 12.0], &mut |ui| {
            // the groups side by side in two columns, so the help fits a small window
            let lines: Vec<&str> = KEYS.lines().skip(1).map(str::trim).collect();
            let (left, right) = lines.split_at_checked(help_split(&lines)).unwrap_or((&lines, &[]));
            ui.with_layout(egui::Layout::left_to_right(egui::Align::TOP), |ui| {
                keys_grid(ui, "keys left", left);
                ui.add_space(24.0);
                keys_grid(ui, "keys right", right);
            });
        });
    }
    let (mut rows, mut swatches) = (vec![], vec![]);
    if !legend {
        return (rows, swatches);
    }
    panel("legend", egui::Align2::LEFT_TOP, [12.0, 12.0], &mut |ui| {
        egui::Grid::new("files").min_col_width(0.0).spacing([10.0, 4.0]).show(ui, |ui| {
            for (i, f) in files.iter().enumerate() {
                let look = looks.get(i).and_then(Option::as_ref);
                let (on, tint, count) = match &f.state {
                    State::Shown {
                        count,
                        unit,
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
                        (
                            f.visible,
                            look.and_then(|l| l.swatch),
                            format!("{}{size}{colors}{more}", f.counted(*count, unit, count::short)),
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
                    let [r8, g8, b8] = c.map(byte);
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

/// Bottom left, dim, on one row that never wraps: without `help`, a hint
/// that ? shows the keys; then the status line (`status`, when there's one).
pub(crate) fn hint(ui: &egui::Ui, files: &[Entry], help: bool, status: &str) {
    let loading = files
        .iter()
        .any(|f| matches!(f.state, State::Loading | State::Shown { loading: true, .. }));
    let dim = |ui: &mut egui::Ui, t: &str| ui.add(egui::Label::new(egui::RichText::new(t).weak()).extend());
    egui::Area::new(egui::Id::new("hint"))
        .anchor(egui::Align2::LEFT_BOTTOM, [12.0, -12.0])
        .interactable(false)
        .show(ui.ctx(), |ui| {
            ui.horizontal(|ui| {
                if !help {
                    dim(ui, if loading { "loading…   ?  keys" } else { "?  keys" });
                    ui.add_space(STATUS_GAP);
                }
                if !status.is_empty() {
                    dim(ui, status);
                }
            });
        });
}

/// The status line: what differs from the start, in this order,
/// orthographic, the field of view (`fov`, degrees), all files' point size
/// (`size_step`), an orbit around a double-clicked point (`orbit_point`) and
/// the grid's step (`grid`, while it's shown), joined by " · "; empty when
/// nothing does.
pub(crate) fn status_line(ortho: bool, fov: f32, size_step: i32, orbit_point: bool, grid: Option<f32>) -> String {
    let mut parts = vec![];
    if ortho {
        parts.push("orthographic".to_owned());
    }
    // as shown: a field of view a touchpad left at 45.2° is the start's
    let degrees = format!("{fov:.0}");
    if degrees != format!("{FOV:.0}") {
        parts.push(format!("fov {degrees}°"));
    }
    if size_step != 0 {
        parts.push(points_text(point_size(size_step)));
    }
    if orbit_point {
        parts.push("orbit around a point".to_owned());
    }
    if let Some(step) = grid {
        parts.push(format!("grid {}", compact(step)));
    }
    parts.join(" · ")
}

/// A point size, `px` logical pixels, as the legend and the status line say it.
pub(crate) fn points_text(px: f32) -> String {
    format!("points {px:.1} px")
}

/// A number in six significant digits at most, as C's `%g`: no trailing
/// zeros, an exponent below 1e-4 and from 1e+06 on (0.001, 0.5, 20, 1e+06).
fn compact(v: f32) -> String {
    let v = f64::from(v);
    if v == 0.0 || !v.is_finite() {
        return v.to_string();
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "the log10 of a finite f32, within ±46"
    )]
    let exp = v.abs().log10().floor() as i32;
    let trim = |s: String| {
        if s.contains('.') {
            s.trim_end_matches('0').trim_end_matches('.').to_owned()
        } else {
            s
        }
    };
    if (-4..6).contains(&exp) {
        let decimals = usize::try_from(5 - exp).unwrap_or(0);
        return trim(format!("{v:.decimals$}"));
    }
    let mantissa = trim(format!("{:.5}", v / 10_f64.powi(exp)));
    let sign = if exp < 0 { '-' } else { '+' };
    format!("{mantissa}e{sign}{:02}", exp.abs())
}

/// Where the help's lines split in two columns: at the group's name that
/// leaves the taller column the shortest.
fn help_split(lines: &[&str]) -> usize {
    let n = lines.len();
    (lines.iter().enumerate())
        .filter(|(_, l)| !l.contains("  "))
        .map(|(i, _)| i)
        .min_by_key(|&i| i.max(n - i))
        .unwrap_or(n)
}

/// A column of the help: a group's name alone, then its keys, two spaces
/// or more between a key and what it does.
fn keys_grid(ui: &mut egui::Ui, id: &str, lines: &[&str]) {
    egui::Grid::new(id).spacing([16.0, 4.0]).show(ui, |ui| {
        for (i, l) in lines.iter().enumerate() {
            if let Some((k, d)) = l.split_once("  ") {
                ui.strong(k);
                ui.label(d.trim());
            } else {
                let top = if i == 0 { 0.0 } else { 8.0 };
                ui.vertical(|ui| {
                    ui.add_space(top);
                    ui.label(egui::RichText::new(*l).small().weak());
                });
            }
            ui.end_row();
        }
    });
}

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

/// What the picks panel shows: its rows in view (place in the picks, the
/// row's cells, the file's name if several, whether its file is shown) and
/// how many picks are out of view above and below.
#[derive(Default)]
pub(crate) struct PanelView {
    pub(crate) rows: Vec<(usize, [String; 6], Option<String>, bool)>,
    pub(crate) above: usize,
    pub(crate) below: usize,
}

/// The picks panel, bottom right, while there are picks and it's open
/// (`view` empty otherwise): each pick in view with its number, index, x y z
/// (right-aligned) and file, those of hidden files dimmed, the one under the
/// cursor (`over`) in bold, and how many are scrolled out; below, what the
/// last copy did (`status`), or how to copy. Returns the rows and their
/// pick, and where the panel is: Ctrl+C on it copies the picks.
pub(crate) fn picks_panel(ui: &egui::Ui, view: &PanelView, over: Option<usize>, status: Option<&str>) -> (Hits<usize>, Option<egui::Rect>) {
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

/// A short note bottom center: what Ctrl+C or Ctrl+V did, while the picks
/// panel isn't there to say it.
pub(crate) fn note(ui: &egui::Ui, text: &str) {
    egui::Area::new(egui::Id::new("note"))
        .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -12.0])
        .interactable(false)
        .show(ui.ctx(), |ui| {
            let fill = ui.visuals().window_fill.gamma_multiply(PANEL_ALPHA);
            egui::Frame::popup(ui.style()).fill(fill).show(ui, |ui| ui.label(text));
        });
}

/// The picks' markers, over the scene and under the panels: a ring and a dot, outlined so they
/// read on any color, and the pick's number; the one whose panel row is
/// under the cursor (`over`, 0-based) bigger, in the accent color.
pub(crate) fn draw_marks(ui: &egui::Ui, marks: &[(usize, (f32, f32))], over: Option<usize>) {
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
pub(crate) fn draw_normals(ui: &egui::Ui, lines: &[Line], colors: &[[f32; 3]], away: [f32; 3]) {
    if lines.is_empty() {
        return;
    }
    let painter = scene_painter(ui);
    let rgba = |[r, g, b]: [f32; 3], a: f32| egui::Color32::from_rgba_unmultiplied(byte(r), byte(g), byte(b), byte(a));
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

/// What the row under the cursor is of: a legend row's file, a pick row's pick.
pub(crate) fn row<T: Copy>(rows: &[(egui::Rect, T)], cursor: Option<(f32, f32)>) -> Option<T> {
    let (x, y) = cursor?;
    rows.iter().find(|(r, _)| r.contains(egui::pos2(x, y))).map(|(_, i)| *i)
}

/// A 0..1 channel as a byte.
fn byte(v: f32) -> u8 {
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
    use crate::display::STEP_MAX;

    // the help in two columns, split at a group's name, neither much taller
    #[test]
    fn help_splits_at_a_group() {
        let lines: Vec<&str> = KEYS.lines().skip(1).map(str::trim).collect();
        let at = help_split(&lines);
        assert_eq!(lines.get(at), Some(&"Files"), "{lines:?}");
        assert_eq!(help_split(&["A", "a  1", "a  2", "B", "b  1", "b  2"]), 3);
        assert_eq!(help_split(&["A", "a  1"]), 0, "one group: all in the right column");
    }

    #[test]
    fn status_line_says_only_what_changed() {
        assert_eq!(status_line(false, FOV, 0, false, None), "", "the start: no line");
        assert_eq!(status_line(true, FOV, 0, false, None), "orthographic");
        assert_eq!(status_line(false, 30.0, 0, false, None), "fov 30°");
        assert_eq!(status_line(false, 45.2, 0, false, None), "", "45.2° shows as the start's");
        assert_eq!(status_line(false, FOV, 1, false, None), "points 2.5 px");
        assert_eq!(status_line(false, FOV, -1, false, None), "points 1.6 px");
        assert_eq!(status_line(false, FOV, 0, true, None), "orbit around a point");
        assert_eq!(status_line(false, FOV, 0, false, Some(0.5)), "grid 0.5");
        assert_eq!(
            status_line(true, 50.0, 2, true, Some(20.0)),
            "orthographic · fov 50° · points 3.1 px · orbit around a point · grid 20"
        );
    }

    // all five parts, on an 800 px window: one row with the hint, never wrapped
    #[test]
    fn status_line_is_one_row_with_the_hint() {
        let ctx = egui::Context::default();
        let status = status_line(true, 60.0, STEP_MAX, true, Some(20.0));
        let mut row = 0.0;
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
                ..egui::RawInput::default()
            };
            // the frame's output, the shapes to draw, is no matter here
            drop(ctx.run_ui(input, |ui| {
                let font = egui::TextStyle::Body.resolve(ui.style());
                row = ui.fonts_mut(|f| f.row_height(&font));
                hint(ui, &[], false, &status);
            }));
        }
        let r = ctx.memory(|m| m.area_rect(egui::Id::new("hint"))).unwrap();
        assert!(r.height() < 1.5 * row, "wrapped: {} px high, a row is {row}", r.height());
        assert!(r.width() > 400.0 && r.max.x <= 800.0, "{r:?}");
    }

    // the legend and the status line say a size the same way
    #[test]
    fn point_sizes_in_px() {
        assert_eq!(points_text(1.024), "points 1.0 px");
        assert_eq!(points_text(18.626_45), "points 18.6 px");
    }

    #[test]
    fn grid_steps_compact() {
        let shown: Vec<String> = [0.001, 0.0002, 0.5, 1.0, 20.0, 500_000.0, 1e6, 2e-5].map(compact).into();
        assert_eq!(shown, ["0.001", "0.0002", "0.5", "1", "20", "500000", "1e+06", "2e-05"]);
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
