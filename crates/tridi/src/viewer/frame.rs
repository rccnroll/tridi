//! One frame: the scene and the panels drawn from the model, and what the
//! frame read back for the window to act on.

// ========================================== Imports ========================================== {{{

use std::mem;
use tridi_render::{Frame, LayerId, Style, Surface};
use winit::window::Window;

use super::{
    ViewResult,
    action::{Model, aim, base_style, file_styles, file_tint, layer_styles, legend_mode, legend_size, pickables},
    input::Input,
    normals::{self, DepthBuffer, FileNormals, Line, NormalLines, Sight},
    overlay::{Look, draw_marks, draw_normals, hint, note as draw_note, overlay, picker, picks_panel, row, status_line},
    window::{scale, viewport},
};
use crate::{
    Theme,
    camera::{Framing, Guides, View, WindowMetrics, project::unproject},
    color::ColorMode,
    display::settings,
    document::{Entry, Geometry},
    file_id::FileId,
    math::{SquareMatrix, Vec3},
    pick::list::{marks, panel_view},
};

// }}}

// ========================================= Constants ========================================= {{{

/// The theme's palette color normals facing away from the eye are drawn in: its orange.
const WARNING: usize = 4;

// }}}

// =========================================== Frame =========================================== {{{

/// What the frame reads back from the scene it drew, before the panels.
#[derive(Clone, Copy, Default)]
pub(crate) struct Reads {
    /// a double click's pixel, physical, from the top left: what it hits
    /// is orbited around
    pub(crate) orbit_at: Option<(f32, f32)>,
    /// a Shift click's pixel that found no cloud point, physical, from the
    /// top left: the mesh's surface it hits is picked
    pub(crate) pick_at: Option<(f32, f32)>,
    /// F12: the scene's pixels
    pub(crate) shot: bool,
}

/// What a frame leaves for the window to do.
pub(crate) struct Drawn {
    /// the point a double click hit, `Some(None)` on the background
    #[expect(clippy::option_option, reason = "a double click or none, and what it hit or the background")]
    pub(crate) orbit: Option<Option<Vec3>>,
    /// the point of a mesh's surface a Shift click hit
    pub(crate) picked: Option<Vec3>,
    /// F12's picture, top row first, and its width and height
    pub(crate) shot: Option<(Vec<[u8; 4]>, u32, u32)>,
    /// the picker's new color for its file: the scene is drawn again with it
    pub(crate) color: Option<(FileId, [f32; 3])>,
    /// something isn't all drawn yet: another frame
    pub(crate) again: bool,
}

/// The guides and the theme the scene and egui were last set to: the
/// frame sets them again where the model differs.
pub(crate) struct Mirror {
    axes: bool,
    grid: bool,
    theme: &'static Theme,
}

impl Mirror {
    /// What a window opens with: the triad on, no grid, `theme`'s ramp and panels.
    pub(crate) fn opened(theme: &'static Theme) -> Self {
        Self {
            axes: true,
            grid: false,
            theme,
        }
    }

    /// The scene's guides and ramp and egui's look set to the model's, where they differ.
    pub(crate) fn mirror(&mut self, surface: &mut Surface, m: &Model) {
        let Guides { axes, grid } = m.view.guides();
        if self.axes != axes {
            surface.scene_mut().set_axes(axes);
            self.axes = axes;
        }
        if self.grid != grid {
            surface.scene_mut().set_grid(grid);
            self.grid = grid;
        }
        if self.theme.name != m.theme.name {
            surface.scene_mut().set_ramp(m.theme.ramp, m.theme.scale());
            surface.set_dark(m.theme.is_dark());
            self.theme = m.theme;
        }
    }
}

/// Draws the scene and the panels and shows the frame; `note` is the
/// status note, if one is up. The panels' hit areas go back into `input`,
/// the picker closes if its row is gone.
pub(crate) fn redraw(
    surface: &mut Surface,
    m: &mut Model,
    input: &mut Input,
    lines: &mut NormalLines,
    note: Option<&str>,
    reads: Reads,
) -> ViewResult<Drawn> {
    fit_window(&mut m.view, surface.window());
    let files = pickables(&m.doc, &m.display);
    let (marks, panel) = (marks(&m.picks, &files, &aim(&m.view)), panel_view(&m.picks, &files));
    let normals_on = normals_on(m);
    // a line says its file: its tint, the one its swatch shows in tint mode
    let line_colors: Vec<[f32; 3]> = (m.doc.entries().iter())
        .map(|f| file_tint(f, m.theme).unwrap_or_else(|| f.base_tint(m.theme)))
        .collect();
    // the palette has six colors: always there
    let away = m.theme.palette.get(WARNING).copied().unwrap_or_default();
    let looks = looks(m);
    let tint = m.panels.picker.and_then(|id| file_tint(m.doc.get(id)?, m.theme));
    let WindowMetrics { viewport: vp, dpr, .. } = m.view.window();
    let styles = styles(m, dpr);
    let grid_size = surface.scene().grid_size(m.view.cam());
    let mut frame = surface.frame(m.view.cam(), vp, m.theme.bg, &styles);
    // F12: the scene alone, the panels not drawn yet
    let shot = reads.shot.then(|| frame.color());
    // a double click's point, from the depth the scene left (the panels
    // come next); Some(None) on the background
    let hit = |px| {
        let (px, depth) = frame.depth_near(px)?;
        unproject(m.view.cam(), px, depth)
    };
    let orbit = reads.orbit_at.map(hit);
    // a Shift click on no cloud point: the surface under it, if any
    let picked = reads.pick_at.and_then(hit);
    // N's lines, now that the scene's depth hides what it covers; a
    // moving view's are a stride of the points: the next frame, all
    let files: Vec<FileNormals> = (normals_on.iter())
        .filter_map(|&i| file_normals(i, m.doc.entries().get(i)?))
        .collect();
    // each file's switch, once it's in the scene: one turned on or off,
    // or a new one, changes what covers the points
    let visible: Vec<Option<bool>> = m.doc.entries().iter().map(|f| f.in_scene.then_some(f.visible)).collect();
    let normal_lines = normal_lines(lines, &files, &m.view, &visible, &frame);
    let mut again = !files.is_empty() && !lines.complete();
    let (legend, help) = (m.panels.legend, m.panels.help);
    let view = &m.view;
    let state = status_line(
        view.ortho(),
        view.fov(),
        m.display.size_step,
        view.framing() == Framing::OrbitPoint,
        grid_size,
    );
    let (hover, over) = (row(&input.rows, input.cursor), row(&input.panel_rows, input.cursor));
    let (rows, swatches) = (&mut input.rows, &mut input.swatches);
    let (panel_rows, panel_rect) = (&mut input.panel_rows, &mut input.panel_rect);
    let events = mem::take(&mut input.ui_events);
    let (open, mut color) = (m.panels.picker, tint);
    let mut shown = None;
    let entries = m.doc.entries();
    again |= frame.ui(events, dpr, |ui| {
        (*rows, *swatches) = overlay(ui, entries, &looks, hover, legend, help);
        hint(ui, entries, help, &state);
        if let (Some(id), Some(c)) = (open, color.as_mut()) {
            shown = picker(ui, rows, id, c);
        }
        (*panel_rows, *panel_rect) = picks_panel(ui, &panel, over, note);
        if let Some(s) = note.filter(|_| panel.rows.is_empty()) {
            draw_note(ui, s);
        }
        draw_normals(ui, &normal_lines, &line_colors, away);
        draw_marks(ui, &marks, over);
    });
    // no row for the picker's file (the legend hidden): it closes
    m.panels.picker = m.panels.picker.filter(|_| shown.is_some());
    input.picker_rect = shown.map(|(r, _)| r);
    frame.present()?;
    // the scene was drawn before the picker: again, with the new color
    let color = match (m.panels.picker, shown, color) {
        (Some(id), Some((_, true)), Some(tint)) => Some((id, tint)),
        _ => None,
    };
    Ok(Drawn {
        orbit,
        picked,
        shot,
        color,
        again,
    })
}

/// The view told the window's size and scale as they are now.
pub(crate) fn fit_window(view: &mut View, w: &Window) {
    view.set_window(WindowMetrics {
        viewport: viewport(w),
        dpr: scale(w),
        logical: logical_size(w),
    });
}

// }}}

// ========================================== Helpers ========================================== {{{

/// The style of each layer drawn this frame, by its id, sizes in
/// physical pixels at `dpr`.
fn styles(m: &Model, dpr: f32) -> Vec<(LayerId, Style)> {
    let per_file = file_styles(&m.display, m.doc.entries(), m.theme, dpr);
    let files = m.doc.entries().iter().zip(per_file);
    let styles = layer_styles(base_style(&m.display, dpr), files);
    styles.into_iter().map(|(id, style)| (id.layer(), style)).collect()
}

/// What each file's legend row says of how it's drawn.
fn looks(m: &Model) -> Vec<Option<Look>> {
    let all = &m.display;
    (m.doc.entries().iter())
        .map(|f| {
            let s = settings(all, &f.overrides, f.caps()?, f.base_tint(m.theme), m.doc.several());
            Some(Look {
                swatch: (s.color == ColorMode::Tint).then_some(s.tint),
                size: legend_size(all, &s),
                mode: legend_mode(all, &f.overrides, &s.color),
            })
        })
        .collect()
}

/// The files N draws the normals of, by their place in the legend:
/// shown, with normals on and some to draw.
fn normals_on(m: &Model) -> Vec<usize> {
    (m.doc.entries().iter().enumerate())
        .filter(|&(i, f)| {
            let wanted = f
                .caps()
                .is_some_and(|c| settings(&m.display, &f.overrides, c, [0.0; 3], m.doc.several()).normals);
            f.is_on() && wanted && file_normals(i, f).is_some_and(|(.., normals)| !normals.is_empty())
        })
        .map(|(i, _)| i)
        .collect()
}

/// The normals for N of `f`, the `i`-th file in the legend: its points (a
/// cloud's, kept for picking; a mesh's vertices) and their normals; None
/// before its first piece.
fn file_normals(i: usize, f: &Entry) -> Option<FileNormals<'_>> {
    let (points, normals) = match f.geometry.as_ref()? {
        Geometry::Cloud { cloud, normals } => (&cloud.points, normals),
        Geometry::Mesh { vertices, normals } => (vertices, normals),
    };
    Some((i, points.as_slice(), normals.as_slice()))
}

/// N's lines of `files` as the view's camera sees them, `visible` each
/// file's switch once it has a layer, the depth buffer read from `frame`
/// (the scene drawn) only when they're recomputed.
fn normal_lines(cache: &mut NormalLines, files: &[FileNormals], view: &View, visible: &[Option<bool>], frame: &Frame) -> Vec<Line> {
    if files.is_empty() {
        return vec![];
    }
    let cam = view.cam();
    let mvp = view.mvp();
    let WindowMetrics {
        viewport: vp,
        logical: size,
        ..
    } = view.window();
    let key = normals::key(mvp, size, visible, files.iter().map(|(i, p, _)| (*i, p.len())));
    let sight = Sight {
        mvp,
        eye: cam.position(),
        along: view.ortho().then(|| cam.view_direction()),
        size,
    };
    let depth = || {
        Some(DepthBuffer {
            values: frame.depth(),
            width: usize::try_from(vp.width).ok()?,
            height: usize::try_from(vp.height).ok()?,
            unproject: cam.projection().invert()?,
        })
    };
    cache.lines(key, files, &sight, depth).to_vec()
}

/// The window's size in logical pixels, as the cursor is.
fn logical_size(w: &Window) -> (f32, f32) {
    let s = w.inner_size().to_logical::<f32>(w.scale_factor());
    (s.width, s.height)
}

// }}}
