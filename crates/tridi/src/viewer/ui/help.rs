//! The keys, and the lines at the bottom: the hint that ? shows them, the
//! status line, the note.

// ========================================== Imports ========================================== {{{

use super::{
    PANEL_ALPHA,
    legend::{mode_label, points_text, switch_label},
    panel,
};
use crate::{
    camera::views::FOV,
    color::ColorMode,
    display::{Switch, point_size},
    document::{Entry, State},
    viewer::KEYS,
};

// }}}

// ========================================= Constants ========================================= {{{

/// The gap between the keys' hint and the status line, logical pixels.
const STATUS_GAP: f32 = 24.0;

// }}}

// ============================================ Keys =========================================== {{{

/// The keys, top right.
pub(super) fn help(ui: &egui::Ui) {
    panel(ui, "help", egui::Align2::RIGHT_TOP, [-12.0, 12.0], &mut |ui| {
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

// }}}

// ======================================== Bottom lines ======================================= {{{

/// Bottom left, dim, on rows that never wrap: the `status` lines, the last
/// one beside the hint that ? shows the keys (not with `help` on).
pub(super) fn hint(ui: &egui::Ui, files: &[Entry], help: bool, status: &[String]) {
    let loading = files
        .iter()
        .any(|f| matches!(f.state, State::Loading | State::Shown { loading: true, .. }));
    let dim = |ui: &mut egui::Ui, t: &str| ui.add(egui::Label::new(egui::RichText::new(t).weak()).extend());
    egui::Area::new(egui::Id::new("hint"))
        .anchor(egui::Align2::LEFT_BOTTOM, [12.0, -12.0])
        .interactable(false)
        .show(ui.ctx(), |ui| {
            let (last, above) = status.split_last().map_or((None, status), |(l, a)| (Some(l), a));
            for line in above {
                dim(ui, line);
            }
            ui.horizontal(|ui| {
                if !help {
                    dim(ui, if loading { "loading…   ?  keys" } else { "?  keys" });
                    ui.add_space(STATUS_GAP);
                }
                if let Some(line) = last {
                    dim(ui, line);
                }
            });
        });
}

/// What the bottom lines say: every setting that isn't at its start and
/// that nothing else in the window names.
#[derive(Default)]
pub(crate) struct Status<'a> {
    pub(crate) ortho: bool,
    /// degrees
    pub(crate) fov: f32,
    /// an orbit around a double-clicked point
    pub(crate) orbit_point: bool,
    /// the grid's step, while it's shown
    pub(crate) grid: Option<f32>,
    /// all files' point size
    pub(crate) size_step: i32,
    /// all files' color mode and how many files are off: None and 0 while
    /// the legend is there to say them
    pub(crate) color: Option<&'a ColorMode>,
    pub(crate) files_off: usize,
    /// W S B N: the ones on for all files
    pub(crate) switches: Vec<Switch>,
}

impl Status<'_> {
    /// How the files are drawn, then the view, each joined by " · " and
    /// left out when it's all at the start.
    pub(crate) fn lines(&self) -> Vec<String> {
        [self.drawing(), self.view()].into_iter().filter(|l| !l.is_empty()).collect()
    }

    fn drawing(&self) -> String {
        let mut parts = vec![];
        if self.size_step != 0 {
            parts.push(points_text(point_size(self.size_step)));
        }
        if let Some(m) = self.color.filter(|m| **m != ColorMode::Auto) {
            parts.push(format!("color {}", mode_label(m)));
        }
        parts.extend(self.switches.iter().map(|&s| switch_label(s, true).to_owned()));
        match self.files_off {
            0 => {}
            1 => parts.push("1 file off".to_owned()),
            n => parts.push(format!("{n} files off")),
        }
        parts.join(" · ")
    }

    fn view(&self) -> String {
        let mut parts = vec![];
        if self.ortho {
            parts.push("orthographic".to_owned());
        }
        // as shown: a field of view a touchpad left at 45.2° is the start's
        let degrees = format!("{:.0}", self.fov);
        if degrees != format!("{FOV:.0}") {
            parts.push(format!("fov {degrees}°"));
        }
        if self.orbit_point {
            parts.push("orbit around a point".to_owned());
        }
        if let Some(step) = self.grid {
            parts.push(format!("grid {}", compact(step)));
        }
        parts.join(" · ")
    }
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

/// A short note bottom center: what Ctrl+C or Ctrl+V did, while the picks
/// panel isn't there to say it.
pub(super) fn note(ui: &egui::Ui, text: &str) {
    egui::Area::new(egui::Id::new("note"))
        .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -12.0])
        .interactable(false)
        .show(ui.ctx(), |ui| {
            let fill = ui.visuals().window_fill.gamma_multiply(PANEL_ALPHA);
            egui::Frame::popup(ui.style()).fill(fill).show(ui, |ui| ui.label(text));
        });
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

    const START: Status = Status {
        ortho: false,
        fov: FOV,
        orbit_point: false,
        grid: None,
        size_step: 0,
        color: None,
        files_off: 0,
        switches: vec![],
    };

    /// Every part on, each at its longest.
    fn full() -> Status<'static> {
        Status {
            ortho: true,
            fov: 60.0,
            orbit_point: true,
            grid: Some(20.0),
            size_step: STEP_MAX,
            color: Some(&ColorMode::Normals),
            files_off: 12,
            switches: Switch::ALL.into(),
        }
    }

    #[test]
    fn status_says_only_what_changed() {
        let none: [&str; 0] = [];
        assert_eq!(START.lines(), none, "the start: no line");
        assert_eq!(Status { ortho: true, ..START }.lines(), ["orthographic"]);
        assert_eq!(Status { fov: 30.0, ..START }.lines(), ["fov 30°"]);
        assert_eq!(Status { fov: 45.2, ..START }.lines(), none, "45.2° shows as the start's");
        assert_eq!(Status { size_step: 1, ..START }.lines(), ["points 2.5 px"]);
        assert_eq!(Status { size_step: -1, ..START }.lines(), ["points 1.6 px"]);
        let auto = Some(&ColorMode::Auto);
        assert_eq!(Status { color: auto, ..START }.lines(), none);
        assert_eq!(Status { files_off: 1, ..START }.lines(), ["1 file off"]);
        assert_eq!(
            full().lines(),
            [
                "points 18.6 px · color normals · wireframe · shading flipped · back faces hidden · normal lines · 12 files off",
                "orthographic · fov 60° · orbit around a point · grid 20"
            ]
        );
    }

    // every part, on an 800 px window: two rows with the hint, never wrapped
    #[test]
    fn status_is_two_rows_with_the_hint() {
        let ctx = egui::Context::default();
        let status = full().lines();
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
        assert!(r.height() < 2.8 * row, "wrapped: {} px high, a row is {row}", r.height());
        assert!(r.width() > 400.0 && r.max.x <= 800.0, "{r:?}");
    }

    #[test]
    fn grid_steps_compact() {
        let shown: Vec<String> = [0.001, 0.0002, 0.5, 1.0, 20.0, 500_000.0, 1e6, 2e-5].map(compact).into();
        assert_eq!(shown, ["0.001", "0.0002", "0.5", "1", "20", "500000", "1e+06", "2e-05"]);
    }
}

// }}}
