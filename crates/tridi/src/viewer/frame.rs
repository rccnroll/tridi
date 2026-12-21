//! One frame: the scene and the panels drawn from the model, and what the
//! frame read back for the window to act on.

// ========================================== Imports ========================================== {{{

use glutin::prelude::*;
use std::mem;
use three_d::{ClearState, RenderTarget};
use winit::window::Window;

use super::{
    ViewError, ViewResult,
    action::{Model, PANEL_ROWS, base_style, caps, file_styles, file_tint, layer_styles, legend_mode, legend_size, on},
    document::Entry,
    input::Input,
    load::State,
    normals::{self, DepthBuffer, FileNormals, Line, NormalLines, Sight},
    overlay::{Look, PanelView, draw_marks, draw_normals, hint, note as draw_note, overlay, picker, picks_panel, row, status_line},
    window::{Gl, scale, viewport, visuals},
};
use crate::{
    Theme,
    camera::{
        Framing, Guides, View, WindowMetrics,
        project::{self, unproject},
    },
    display::{ColorMode, settings},
    file_id::FileId,
    math::{SquareMatrix, Vec3},
    pick,
    render::{Style, readback::depth_near},
};

// }}}

// ========================================= Constants ========================================= {{{

/// The theme's palette color normals facing away from the eye are drawn in: its orange.
const WARNING: usize = 4;

/// A file's name in the picks panel, characters at most.
const NAME_MAX: usize = 28;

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
    /// the surface a Shift click hit
    pub(crate) surface: Option<Vec3>,
    /// F12's picture, top row first, and its width and height
    pub(crate) shot: Option<(Vec<[u8; 4]>, u32, u32)>,
    /// the picker's new color for its file: the scene is drawn again with it
    pub(crate) color: Option<(FileId, [f32; 3])>,
    /// something isn't all drawn yet: another frame
    pub(crate) again: bool,
}

/// The guides and the theme the GL scene and egui were last set to: the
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
    pub(crate) fn mirror(&mut self, gl: &mut Gl, m: &Model) {
        let Guides { axes, grid } = m.view.guides();
        if self.axes != axes {
            gl.scene.set_axes(axes);
            self.axes = axes;
        }
        if self.grid != grid {
            gl.scene.set_grid(grid);
            self.grid = grid;
        }
        if self.theme.name != m.theme.name {
            gl.scene.set_ramp(m.theme.ramp, m.theme.scale());
            gl.gui.context().set_visuals(visuals(m.theme));
            self.theme = m.theme;
        }
    }
}

/// Draws the scene and the panels and shows the frame; `note` is the
/// status note, if one is up. The panels' hit areas go back into `input`,
/// the picker closes if its row is gone.
pub(crate) fn redraw(
    gl: &mut Gl,
    m: &mut Model,
    input: &mut Input,
    lines: &mut NormalLines,
    note: Option<&str>,
    reads: Reads,
) -> ViewResult<Drawn> {
    fit_window(&mut m.view, &gl.window);
    let marks = marks(m);
    let normals_on = normals_on(m);
    // a line says its file: its tint, the one its swatch shows in tint mode
    let line_colors: Vec<[f32; 3]> = (m.doc.entries().iter())
        .map(|f| file_tint(f).unwrap_or_else(|| m.theme.tint(f.id.tint_index())))
        .collect();
    // the palette has six colors: always there
    let away = m.theme.palette.get(WARNING).copied().unwrap_or_default();
    let panel = panel_view(m);
    let looks = looks(m);
    let tint = m.panels.picker.and_then(|id| m.doc.get(id).and_then(file_tint));
    let WindowMetrics { viewport: vp, dpr, .. } = m.view.window();
    let styles = styles(m, dpr);
    let screen = RenderTarget::screen(&gl.context, vp.width, vp.height);
    let [red, green, blue] = m.theme.bg;
    screen.clear(ClearState::color_and_depth(red, green, blue, 1.0, 1.0));
    gl.scene.render(&screen, m.view.cam(), &styles);
    // F12: the scene alone, the panels not drawn yet; three-d's
    // read_color gives the top row first
    let shot = reads.shot.then(|| (screen.read_color::<[u8; 4]>(), vp.width, vp.height));
    // a double click's point, from the depth the scene left (the panels
    // come next); Some(None) on the background
    let surface = |px| {
        let (px, depth) = depth_near(&screen, vp, px)?;
        unproject(m.view.cam(), px, depth)
    };
    let orbit = reads.orbit_at.map(surface);
    // a Shift click on no cloud point: the surface under it, if any
    let picked = reads.pick_at.and_then(surface);
    // N's lines, now that the scene's depth hides what it covers; a
    // moving view's are a stride of the points: the next frame, all
    let files: Vec<FileNormals> = (normals_on.iter())
        .filter_map(|&i| Some(file_normals(i, m.doc.entries().get(i)?)))
        .collect();
    // each file's switch, once it's in the scene: one turned on or off,
    // or a new one, changes what covers the points
    let visible: Vec<Option<bool>> = m.doc.entries().iter().map(|f| f.in_scene.then_some(f.visible)).collect();
    let normal_lines = normal_lines(lines, &files, &m.view, &visible, &screen);
    let mut again = !files.is_empty() && !lines.complete();
    let (legend, help) = (m.panels.legend, m.panels.help);
    let view = &m.view;
    let state = status_line(
        view.ortho(),
        view.fov(),
        m.display.size_step,
        view.framing() == Framing::OrbitPoint,
        gl.scene.grid_size(view.cam()),
    );
    let ms = gl.start.elapsed().as_secs_f64() * 1000.0;
    let (hover, over) = (row(&input.rows, input.cursor), row(&input.panel_rows, input.cursor));
    let (rows, swatches) = (&mut input.rows, &mut input.swatches);
    let (panel_rows, panel_rect) = (&mut input.panel_rows, &mut input.panel_rect);
    let mut events = mem::take(&mut input.gui_events);
    let (open, mut color) = (m.panels.picker, tint);
    let mut shown = None;
    let entries = m.doc.entries();
    gl.gui.update(&mut events, ms, vp, dpr, |ui| {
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
    if let Err(e) = screen.write(|| gl.gui.render()) {
        warn!("cannot draw the panels: {e}");
    }
    // egui sizes a new area on one frame and shows it on the next
    again |= gl.gui.context().has_requested_repaint();
    // no row for the picker's file (the legend hidden): it closes
    m.panels.picker = m.panels.picker.filter(|_| shown.is_some());
    input.picker_rect = shown.map(|(r, _)| r);
    gl.surface.swap_buffers(&gl.ctx).map_err(|source| ViewError::Gl {
        step: "show the frame",
        source,
    })?;
    // the scene was drawn before the picker: again, with the new color
    let color = match (m.panels.picker, shown, color) {
        (Some(id), Some((_, true)), Some(tint)) => Some((id, tint)),
        _ => None,
    };
    Ok(Drawn {
        orbit,
        surface: picked,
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

/// Where the picks are on screen, numbered from 1: those of shown files,
/// in view.
fn marks(m: &Model) -> Vec<(usize, (f32, f32))> {
    let mvp = m.view.mvp();
    let size = m.view.window().logical;
    // a surface pick of no one file always shows
    let shown = |file: Option<FileId>| file.is_none_or(|f| m.doc.get(f).is_some_and(on));
    (m.doc.picks.iter().enumerate())
        .filter(|(_, p)| shown(p.file))
        .filter_map(|(n, p)| Some((n + 1, project::screen(p.at, mvp, size)?)))
        .collect()
}

/// What the picks panel shows, if it's open: the picks in view, each
/// with its place in `picks`, its row, its file's name when there are
/// several files, and whether that file is shown.
fn panel_view(m: &Model) -> PanelView {
    let mut view = PanelView::default();
    if !m.panels.picks {
        return view;
    }
    let shown = |file: Option<FileId>| file.is_none_or(|f| m.doc.get(f).is_some_and(on));
    let picks = &m.doc.picks;
    let range = pick::shown(picks.len(), m.panels.top, PANEL_ROWS);
    (view.above, view.below) = (range.start, picks.len() - range.end);
    for (n, p) in picks.iter().enumerate().take(range.end).skip(range.start) {
        let name = (m.doc.entries().len() > 1).then(|| {
            p.file
                .and_then(|f| m.doc.get(f))
                .map_or_else(String::new, |f| pick::short_name(&f.name, NAME_MAX))
        });
        let prev = n.checked_sub(1).and_then(|k| picks.get(k));
        view.rows.push((n, pick::row(n + 1, p, prev), name, shown(p.file)));
    }
    view
}

/// The style of each layer drawn this frame, by its file's id, sizes in
/// physical pixels at `dpr`.
fn styles(m: &Model, dpr: f32) -> Vec<(FileId, Style)> {
    let per_file = file_styles(&m.display, m.doc.entries(), m.theme, dpr);
    let files = m.doc.entries().iter().zip(per_file);
    layer_styles(base_style(&m.display, dpr), files)
}

/// What each file's legend row says of how it's drawn.
fn looks(m: &Model) -> Vec<Option<Look>> {
    let all = &m.display;
    (m.doc.entries().iter())
        .map(|f| {
            let State::Shown { caps, tint, .. } = &f.state else { return None };
            let s = settings(all, &f.overrides, caps, *tint);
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
        .filter(|(_, f)| {
            let wanted = caps(f).is_some_and(|c| settings(&m.display, &f.overrides, c, [0.0; 3]).normals);
            on(f) && wanted && !f.normals.1.is_empty()
        })
        .map(|(i, _)| i)
        .collect()
}

/// The normals for N of `f`, the `i`-th file in the legend: its points (a
/// cloud's, kept for picking; a mesh's vertices) and their normals.
fn file_normals(i: usize, f: &Entry) -> FileNormals<'_> {
    let (vertices, normals) = &f.normals;
    let points = f.cloud.as_ref().map_or(vertices, |c| &c.points);
    (i, points.as_slice(), normals.as_slice())
}

/// N's lines of `files` as the view's camera sees them, `visible` each
/// file's switch once it has a layer, the depth buffer read from `screen`
/// (the scene drawn) only when they're recomputed.
fn normal_lines(cache: &mut NormalLines, files: &[FileNormals], view: &View, visible: &[Option<bool>], screen: &RenderTarget) -> Vec<Line> {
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
            values: screen.read_depth(),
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
