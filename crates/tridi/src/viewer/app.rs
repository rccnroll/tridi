//! The event loop: the window opened with the first file read, the files
//! added as they come, the keys and the mouse.

// ========================================== Imports ========================================== {{{

use glutin::prelude::*;
use glutin_winit::GlWindow;
use std::{
    env,
    error::Error,
    fmt,
    io::Write,
    iter, mem,
    path::{Path, PathBuf},
    ptr,
    sync::{
        Arc, Once,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use three_d::{ClearState, Modifiers, PhysicalPoint, RenderTarget, SquareMatrix};
use winit::{
    application::ApplicationHandler,
    event::{ElementState, StartCause, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow},
    platform::run_on_demand::EventLoopExtRunOnDemand,
    window::{CursorIcon, Fullscreen, Window, WindowId},
};

use super::{
    Shown, ViewError, ViewResult, Viewer,
    action::{
        Action, Effects, Model, PANEL_ROWS, Panels, apply, base_style, caps, file_styles, file_tint, layer_styles, legend_mode,
        legend_size, on,
    },
    camera::{depth_at, parse_view, unproject},
    document::{Document, Entry, done_line},
    input::{self, mouse_button, wheel, wheel_either},
    load::{Generation, Loaded, Ready, Source, State, load_all},
    normals::{self, DepthBuffer, FileNormals, Line, NormalLines, Sight},
    overlay::{Look, PanelView, draw_marks, draw_normals, hint, note, overlay, picker, picks_panel, row, status_line},
    view::ViewState,
    window::{Gl, scale, viewport, visuals, with_event_loop},
};
use crate::{
    FileId, Input, LoadError, LoadResult, Style, Theme,
    display::{ColorMode, settings},
    is_gltf, pick,
    scheme::{PORTAL_TIMEOUT, read, theme_of, watch},
    up_for,
};

// }}}

// ========================================= Constants ========================================= {{{

/// The theme's palette color normals facing away from the eye are drawn in: its orange.
const WARNING: usize = 4;

/// The desktop's `color-scheme` is watched from the first window that
/// follows it on, by one thread for the process's one event loop.
static WATCHING: Once = Once::new();

/// How long the note of a copy, a paste or a screenshot stays.
const COPIED_FOR: Duration = Duration::from_secs(2);

/// A file's name in the picks panel, characters at most.
const NAME_MAX: usize = 28;

// }}}

// ============================================ App ============================================ {{{

/// Opens the files in one window and blocks until it's closed. The files
/// load in parallel and show up as they're read, a STEP file solid by solid:
/// the window opens with the first piece, so a slow file holds back nothing
/// but itself. No theme forced, it's the desktop's, followed while open.
pub(crate) fn run(v: Viewer) -> ViewResult<Shown> {
    let Viewer {
        sources,
        theme: forced,
        app_id,
        out,
    } = v;
    let theme = resolve(forced, if forced.is_none() { read(PORTAL_TIMEOUT) } else { None });
    let up = up_for(sources.iter().all(|s| matches!(s, Source::File(p) if is_gltf(p))));
    let mut doc = Document::new();
    for s in &sources {
        doc.add(s.name(), s.given());
    }
    // a file's tint is its slot's, taken as it came in: the order they
    // finish in changes nothing
    let jobs: Vec<_> = (doc.entries().iter().zip(sources))
        .map(|(e, s)| (e.id, theme.tint(e.slot), s))
        .collect();
    let generation = Generation::next();
    let mut app = App {
        generation,
        pending: doc.entries().len(),
        model: Model {
            panels: Panels {
                legend: doc.entries().len() > 1,
                ..Panels::default()
            },
            doc,
            view: ViewState::new(up),
            theme,
        },
        input: input::Input::default(),
        normal_lines: NormalLines::default(),
        orbit_at: None,
        pick_at: None,
        drawn: Drawn::opened(theme),
        follow: forced.is_none(),
        app_id,
        out,
        gl: None,
        err: None,
        failed: vec![],
        shot: false,
        clipboard: None,
        copied: None,
    };
    let stop = Arc::new(AtomicBool::new(false));
    let ran = with_event_loop(|events| {
        if app.follow {
            WATCHING.call_once(|| {
                let proxy = events.create_proxy();
                watch(move |scheme| {
                    // the event loop is gone: nobody to switch
                    if proxy.send_event(Loaded::Scheme(scheme)).is_err() {
                        debug!("color scheme {scheme}: no event loop");
                    }
                });
            });
        }
        load_all(jobs, generation, &stop, &events.create_proxy());
        let ran = events.run_app_on_demand(&mut app).map_err(ViewError::EventLoop);
        // the window is gone, however it went: its loaders stop, a STEP helper is killed
        stop.store(true, Ordering::Relaxed);
        ran
    });
    ran?;
    app.err.map_or(Ok(Shown { failed: app.failed }), Err)
}

/// Our own window (winit 0.30 + glutin) instead of three-d's, which pins
/// winit 0.28: on GNOME, where winit draws the title bar itself, at scale 2
/// that one sends a 45 px high buffer and the compositor kills the window.
/// three-d only gets the GL context.
struct App {
    /// the `show()` this window is: a loader event of another is dropped
    generation: Generation,
    /// the files and their picks, the view, the panels and the theme:
    /// what an action changes
    model: Model,
    /// the keyboard's and the mouse's state, and what the last frame drew
    /// that a click can land on
    input: input::Input,
    /// N's lines on screen, kept while the view doesn't change
    normal_lines: NormalLines,
    /// a double click's pixel, physical, from the top left: the next frame
    /// reads the depth there and orbits around what it hits
    orbit_at: Option<(f32, f32)>,
    /// a Shift click's pixel that found no cloud point, physical, from the
    /// top left: the next frame reads the depth there and picks the mesh's
    /// surface it hits
    pick_at: Option<(f32, f32)>,
    /// files not read yet
    pending: usize,
    /// what the scene and the panels were last told of the model
    drawn: Drawn,
    /// no theme forced: the desktop's is followed
    follow: bool,
    /// the Wayland `app_id` the dock groups the window by
    #[expect(clippy::struct_field_names, reason = "winit and the builder call it app_id")]
    app_id: String,
    /// stdout: the files turned off and on, the points picked and removed
    out: Box<dyn Write>,
    gl: Option<Gl>,
    /// what closed the window, if not the user
    err: Option<ViewError>,
    /// the files that failed, and why
    failed: Vec<(String, LoadError)>,
    /// F12: the next frame saves the scene to a PNG
    shot: bool,
    /// made at the first copy, and kept: on X11 what's copied goes with it
    clipboard: Option<arboard::Clipboard>,
    /// when the last copy or paste was, and the note that says how it went
    copied: Option<(Instant, String)>,
}

/// The guides and the theme the GL scene and egui were last set to: the
/// frame sets them again where the model differs.
struct Drawn {
    axes: bool,
    grid: bool,
    theme: &'static Theme,
}

impl Drawn {
    /// What a window opens with: the triad on, no grid, `theme`'s ramp and panels.
    fn opened(theme: &'static Theme) -> Self {
        Self {
            axes: true,
            grid: false,
            theme,
        }
    }

    /// The scene's guides and ramp and egui's look set to the model's, where they differ.
    fn mirror(&mut self, gl: &mut Gl, m: &Model) {
        if self.axes != m.view.axes {
            gl.scene.set_axes(m.view.axes);
            self.axes = m.view.axes;
        }
        if self.grid != m.view.grid {
            gl.scene.set_grid(m.view.grid);
            self.grid = m.view.grid;
        }
        if self.theme.name != m.theme.name {
            gl.scene.set_ramp(m.theme.ramp, m.theme.scale());
            gl.gui.context().set_visuals(visuals(m.theme));
            self.theme = m.theme;
        }
    }
}

impl App {
    /// A piece read: into the scene, the window opened if it's the first.
    fn part(&mut self, event_loop: &ActiveEventLoop, id: FileId, r: Ready) {
        if let Some(e) = self.model.doc.get_mut(id) {
            if let Some(c) = r.cloud {
                e.cloud = Some(c);
            }
            e.normals.0.extend(r.vertices);
            e.normals.1.extend(r.normals);
            e.bounds.expand_with_aabb(r.bounds);
        }
        let to = self.model.doc.get(id).and_then(|e| e.layer);
        let layer = match self.show(event_loop, to, r.input) {
            Ok(layer) => layer,
            Err(e) => {
                self.err = Some(e);
                return event_loop.exit();
            }
        };
        if let Some(f) = self.model.doc.get_mut(id) {
            f.layer = Some(layer);
            if let State::Shown { count, bb, .. } = &mut f.state {
                *count += r.count;
                bb.expand_with_aabb(r.bb);
            } else {
                f.state = State::Shown {
                    caps: r.caps,
                    // the theme now, which may not be the one it was read under
                    tint: self.model.theme.tint(f.slot),
                    count: r.count,
                    unit: r.unit,
                    bb: r.bb,
                    loading: true,
                    skipped: 0,
                };
            }
        }
        self.request_redraw();
    }

    /// A file all in: what it is told on stdout, or why it failed.
    fn done(&mut self, event_loop: &ActiveEventLoop, id: FileId, result: LoadResult<usize>) {
        self.pending = self.pending.saturating_sub(1);
        if let Some(f) = self.model.doc.get_mut(id) {
            match result {
                Ok(n) => {
                    if let State::Shown { loading, skipped, .. } = &mut f.state {
                        (*loading, *skipped) = (false, n);
                    }
                    // a load that went well sent at least one piece
                    if let Some(line) = done_line(f, n) {
                        tell(&mut *self.out, format_args!("{line}"));
                    }
                }
                Err(e) => {
                    warn!("{}: {}", f.name, chain(&e));
                    f.state = State::Failed;
                    self.failed.push((f.name.clone(), e));
                }
            }
        }
        if self.pending == 0 && self.gl.is_none() {
            self.err = Some(ViewError::NothingOpened {
                failed: mem::take(&mut self.failed),
            });
            event_loop.exit();
        }
        self.request_redraw();
    }

    /// Puts a piece in the scene, in layer `to` if its file has one already
    /// (a STEP file's next solid), the window opened with the first; the
    /// scene's bounds and, unless the user moved it, the view follow the
    /// document's, the piece's already in. Returns the layer.
    fn show(&mut self, event_loop: &ActiveEventLoop, to: Option<usize>, input: Input) -> ViewResult<usize> {
        let layer = if let Some(gl) = self.gl.as_mut() {
            match (to, input) {
                (Some(layer), Input::Mesh(m)) => {
                    gl.scene.add_to(layer, m)?;
                    layer
                }
                // only meshes come in pieces
                (_, input) => gl.scene.add(input)?,
            }
        } else {
            let gl = Gl::open(
                event_loop,
                self.model.doc.entries(),
                &self.app_id,
                self.model.theme,
                self.model.view.up,
                input,
            )?;
            fit_window(&mut self.model.view, &gl.window);
            self.drawn = Drawn::opened(self.model.theme);
            self.gl = Some(gl);
            0
        };
        let bounds = self.model.doc.bounds();
        if let Some(gl) = self.gl.as_mut() {
            gl.scene.set_bounds(bounds);
        }
        if !self.model.view.moved {
            self.model.view.frame(&bounds);
        }
        Ok(layer)
    }

    /// Does what `a` says on the model, then what it leaves to the window
    /// and the OS: stdout, the clipboard, the next frame's reads, full
    /// screen, quitting.
    fn act(&mut self, event_loop: &ActiveEventLoop, a: Action) {
        let Effects {
            lines,
            orbit_at,
            pick_at,
            screenshot,
            clipboard,
            paste,
            note,
            fullscreen,
            quit,
        } = apply(&mut self.model, a);
        for line in lines {
            tell(&mut *self.out, format_args!("{line}"));
        }
        self.orbit_at = orbit_at.or(self.orbit_at);
        self.pick_at = pick_at.or(self.pick_at);
        self.shot |= screenshot;
        if let Some((text, done)) = clipboard {
            self.clip(text, done);
        }
        if let Some(note) = note {
            self.copied = Some((Instant::now(), note));
        }
        if paste {
            self.paste(event_loop);
        }
        if let Some(gl) = self.gl.as_ref().filter(|_| fullscreen) {
            toggle_fullscreen(&gl.window);
        }
        if quit {
            event_loop.exit();
        }
        self.request_redraw();
    }

    /// `text` to the clipboard; the note says `done` for a while, or why not.
    fn clip(&mut self, text: String, done: String) {
        let said = match self.clipboard().map(|c| c.set_text(text)) {
            Some(Ok(())) => done,
            Some(Err(e)) => {
                warn!("cannot copy: {e}");
                "cannot copy".to_owned()
            }
            None => "no clipboard".to_owned(),
        };
        self.copied = Some((Instant::now(), said));
    }

    /// Ctrl+V: the view the clipboard holds, as Ctrl+C wrote it; anything
    /// else leaves the view as it is and the note says so.
    fn paste(&mut self, event_loop: &ActiveEventLoop) {
        let view = match self.clipboard().map(arboard::Clipboard::get_text) {
            Some(Ok(text)) => parse_view(&text),
            Some(Err(_)) => None,
            None => return self.copied = Some((Instant::now(), "no clipboard".to_owned())),
        };
        if self.gl.is_none() {
            return;
        }
        match view {
            Some(v) => self.act(event_loop, Action::SetCamera(v)),
            None => self.copied = Some((Instant::now(), "not a view".to_owned())),
        }
    }

    /// F12's picture, `width` by `height` pixels top row first, saved as a
    /// PNG where `screenshot_path` says; its path on stdout, and a note.
    fn save_shot(&mut self, pixels: &[[u8; 4]], width: u32, height: u32) {
        let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        let pictures = env::var_os("XDG_PICTURES_DIR").or_else(|| env::var_os("HOME")).map(PathBuf::from);
        let path = screenshot_path(&cwd, pictures.as_deref(), local_now());
        // the window is opaque: no alpha
        let rgb: Vec<u8> = pixels.iter().flat_map(|&[r, g, b, _]| [r, g, b]).collect();
        let saved = image::save_buffer_with_format(&path, &rgb, width, height, image::ExtendedColorType::Rgb8, image::ImageFormat::Png);
        let note = match saved {
            Ok(()) => {
                tell(&mut *self.out, format_args!("screenshot: {}", path.display()));
                let name = path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                format!("saved {name}")
            }
            Err(e) => {
                warn!("cannot save {}: {e}", path.display());
                "cannot save the screenshot".to_owned()
            }
        };
        self.copied = Some((Instant::now(), note));
    }

    /// The clipboard, made the first time: on X11 what's copied goes with it.
    fn clipboard(&mut self) -> Option<&mut arboard::Clipboard> {
        if self.clipboard.is_none() {
            self.clipboard = arboard::Clipboard::new().map_err(|e| warn!("no clipboard: {e}")).ok();
        }
        self.clipboard.as_mut()
    }

    /// Where the picks are on screen, numbered from 1: those of shown files,
    /// in view.
    fn marks(&self) -> Vec<(usize, (f32, f32))> {
        if self.gl.is_none() {
            return vec![];
        }
        let mvp = self.model.view.cam.projection() * self.model.view.cam.view();
        let size = self.model.view.logical;
        // a surface pick of no one file always shows
        let shown = |file: Option<FileId>| file.is_none_or(|f| self.model.doc.get(f).is_some_and(on));
        (self.model.doc.picks.iter().enumerate())
            .filter(|(_, p)| shown(p.file))
            .filter_map(|(n, p)| Some((n + 1, pick::screen(p.at, mvp, size)?)))
            .collect()
    }

    /// What the picks panel shows, if it's open: the picks in view, each
    /// with its place in `picks`, its row, its file's name when there are
    /// several files, and whether that file is shown.
    fn panel_view(&self) -> PanelView {
        let mut view = PanelView::default();
        if self.gl.is_none() || !self.model.panels.picks {
            return view;
        }
        let shown = |file: Option<FileId>| file.is_none_or(|f| self.model.doc.get(f).is_some_and(on));
        let picks = &self.model.doc.picks;
        let range = pick::shown(picks.len(), self.model.panels.top, PANEL_ROWS);
        (view.above, view.below) = (range.start, picks.len() - range.end);
        for (n, p) in picks.iter().enumerate().take(range.end).skip(range.start) {
            let name = (self.model.doc.entries().len() > 1).then(|| {
                p.file
                    .and_then(|f| self.model.doc.get(f))
                    .map_or_else(String::new, |f| pick::short_name(&f.name, NAME_MAX))
            });
            let prev = n.checked_sub(1).and_then(|k| picks.get(k));
            view.rows.push((n, pick::row(n + 1, p, prev), name, shown(p.file)));
        }
        view
    }

    /// Each layer's style this frame, None for one not drawn, sizes in
    /// physical pixels at `dpr`.
    fn styles(&self, dpr: f32) -> Vec<Option<Style>> {
        let per_file = file_styles(&self.model.view.display, self.model.doc.entries(), self.model.theme, dpr);
        let files = (self.model.doc.entries().iter().zip(per_file)).map(|(f, s)| (f.layer, f.visible, s));
        layer_styles(base_style(&self.model.view.display, dpr), files)
    }

    /// What each file's legend row says of how it's drawn.
    fn looks(&self) -> Vec<Option<Look>> {
        let all = &self.model.view.display;
        (self.model.doc.entries().iter())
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

    /// The file `id`'s tint, its own or its base one, once it's shown.
    fn tint(&self, id: FileId) -> Option<[f32; 3]> {
        self.model.doc.get(id).and_then(file_tint)
    }

    /// The files N draws the normals of, by their place in the legend:
    /// shown, with normals on and some to draw.
    fn normals_on(&self) -> Vec<usize> {
        if self.gl.is_none() {
            return vec![];
        }
        (self.model.doc.entries().iter().enumerate())
            .filter(|(_, f)| {
                let wanted = caps(f).is_some_and(|c| settings(&self.model.view.display, &f.overrides, c, [0.0; 3]).normals);
                on(f) && wanted && !f.normals.1.is_empty()
            })
            .map(|(i, _)| i)
            .collect()
    }

    /// The pointer for where the cursor is now, if it isn't `was` any more:
    /// a hand on a legend or pick row.
    fn set_icon(&self, was: CursorIcon) {
        let now = self.input.icon();
        if let Some(gl) = self.gl.as_ref().filter(|_| now != was) {
            gl.window.set_cursor(now);
        }
    }

    fn request_redraw(&self) {
        if let Some(gl) = &self.gl {
            gl.window.request_redraw();
        }
    }

    /// Draws the scene and the panels, and shows the frame.
    fn redraw(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(gl) = self.gl.as_mut() {
            fit_window(&mut self.model.view, &gl.window);
            self.drawn.mirror(gl, &self.model);
        }
        let marks = self.marks();
        let normals_on = self.normals_on();
        // a line says its file: its tint, the one its swatch shows in tint mode
        let line_colors: Vec<[f32; 3]> = (self.model.doc.entries().iter())
            .map(|f| file_tint(f).unwrap_or_else(|| self.model.theme.tint(f.slot)))
            .collect();
        // the palette has six colors: always there
        let away = self.model.theme.palette.get(WARNING).copied().unwrap_or_default();
        let lines = self.panel_view();
        // "copied" stays a while, then a timer redraws without it
        self.copied = self.copied.take().filter(|(t, _)| t.elapsed() < COPIED_FOR);
        if let Some((t, _)) = &self.copied {
            event_loop.set_control_flow(ControlFlow::WaitUntil(*t + COPIED_FOR));
        }
        let status = self.copied.as_ref().map(|(_, s)| s.as_str());
        let looks = self.looks();
        let tint = self.model.panels.picker.and_then(|id| self.tint(id));
        let (dpr, vp) = (self.model.view.dpr, self.model.view.viewport);
        let styles = self.styles(dpr);
        let Some(gl) = self.gl.as_mut() else { return };
        let screen = RenderTarget::screen(&gl.context, vp.width, vp.height);
        let [r, g, b] = self.model.theme.bg;
        screen.clear(ClearState::color_and_depth(r, g, b, 1.0, 1.0));
        gl.scene.render(&screen, &self.model.view.cam, &styles);
        // F12: the scene alone, the panels not drawn yet; three-d's
        // read_color gives the top row first
        let shot = mem::take(&mut self.shot).then(|| (screen.read_color::<[u8; 4]>(), vp.width, vp.height));
        // a double click's point, from the depth the scene left (the panels
        // come next); Some(None) on the background
        let surface = |px| {
            let (px, d) = depth_at(&screen, vp, px)?;
            unproject(&self.model.view.cam, px, d)
        };
        let center = self.orbit_at.take().map(surface);
        // a Shift click on no cloud point: the surface under it, if any
        let picked = self.pick_at.take().and_then(surface);
        // N's lines, now that the scene's depth hides what it covers; a
        // moving view's are a stride of the points: the next frame, all
        let files: Vec<FileNormals> = (normals_on.iter())
            .filter_map(|&i| Some(file_normals(i, self.model.doc.entries().get(i)?)))
            .collect();
        // each file's switch, once it has a layer: one turned on or off,
        // or a new one, changes what covers the points
        let visible: Vec<Option<bool>> = self.model.doc.entries().iter().map(|f| f.layer.map(|_| f.visible)).collect();
        let normal_lines = normal_lines(&mut self.normal_lines, &files, &self.model.view, &visible, &screen);
        if !files.is_empty() && !self.normal_lines.complete() {
            gl.window.request_redraw();
        }
        let (legend, help) = (self.model.panels.legend, self.model.panels.help);
        let v = &self.model.view;
        let state = status_line(v.ortho, v.fov, v.display.size_step, v.orbit_point, gl.scene.grid_size(&v.cam));
        let ms = gl.start.elapsed().as_secs_f64() * 1000.0;
        let input = &mut self.input;
        let (hover, over) = (row(&input.rows, input.cursor), row(&input.panel_rows, input.cursor));
        let (rows, swatches) = (&mut input.rows, &mut input.swatches);
        let (panel_rows, panel_rect) = (&mut input.panel_rows, &mut input.panel_rect);
        let mut events = mem::take(&mut input.gui_events);
        let (open, mut color) = (self.model.panels.picker, tint);
        let mut shown = None;
        gl.gui.update(&mut events, ms, vp, dpr, |ui| {
            (*rows, *swatches) = overlay(ui, self.model.doc.entries(), &looks, hover, legend, help);
            hint(ui, self.model.doc.entries(), help, &state);
            if let (Some(id), Some(c)) = (open, color.as_mut()) {
                shown = picker(ui, rows, id, c);
            }
            (*panel_rows, *panel_rect) = picks_panel(ui, &lines, over, status);
            if let Some(s) = status.filter(|_| lines.rows.is_empty()) {
                note(ui, s);
            }
            draw_normals(ui, &normal_lines, &line_colors, away);
            draw_marks(ui, &marks, over);
        });
        if let Err(e) = screen.write(|| gl.gui.render()) {
            warn!("cannot draw the panels: {e}");
        }
        // egui sizes a new area on one frame and shows it on the next
        if gl.gui.context().has_requested_repaint() {
            gl.window.request_redraw();
        }
        if let Err(source) = gl.surface.swap_buffers(&gl.ctx) {
            self.err = Some(ViewError::Gl {
                step: "show the frame",
                source,
            });
            event_loop.exit();
        }
        // no row for the picker's file (the legend hidden): it closes
        self.model.panels.picker = self.model.panels.picker.filter(|_| shown.is_some());
        self.input.picker_rect = shown.map(|(r, _)| r);
        if let (Some(id), Some((_, true)), Some(c)) = (self.model.panels.picker, shown, color) {
            // the scene was drawn before the picker: again, with the new color
            self.act(event_loop, Action::PickColor(id, c));
        }
        if let Some(p) = picked {
            self.act(event_loop, Action::PickSurface(p));
        }
        if let Some((pixels, width, height)) = shot {
            self.save_shot(&pixels, width, height);
            self.request_redraw();
        }
        if let Some(at) = center {
            self.act(event_loop, Action::OrbitAround(at));
        }
    }
}

impl ApplicationHandler<Loaded> for App {
    // the window opens with the first file read, in `user_event`
    fn resumed(&mut self, _event_loop: &ActiveEventLoop) {}

    /// The picks panel's "copied" timer ran out: drawn again without it.
    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        if matches!(cause, StartCause::ResumeTimeReached { .. }) {
            event_loop.set_control_flow(ControlFlow::Wait);
            self.request_redraw();
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: Loaded) {
        // a closed window's loader, late: the loop outlived it
        if !event.is_for(self.generation) {
            return;
        }
        match event {
            Loaded::Part { id, ready, .. } => self.part(event_loop, id, *ready),
            Loaded::Done { id, result, .. } => self.done(event_loop, id, result),
            Loaded::Scheme(scheme) if self.follow => self.act(event_loop, Action::SetTheme(theme_of(Some(scheme)))),
            // a forced theme stays
            Loaded::Scheme(_) => {}
        }
    }

    // run_app_on_demand returns with the loop alive: the window must go now
    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        self.gl = None;
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _window_id: WindowId, event: WindowEvent) {
        let Some(gl) = self.gl.as_ref() else { return };
        let dpr = scale(&gl.window);
        let height = gl.window.inner_size().cast::<f32>().height;
        let icon = self.input.icon();
        // the picker open: the mouse is egui's
        if let Some(a) = self.input.picker_event(&event, &self.model.panels, dpr, height) {
            // the pointer kept right for when the picker closes
            self.set_icon(icon);
            return match a {
                Some(a) => self.act(event_loop, a),
                None => self.request_redraw(),
            };
        }
        #[expect(clippy::wildcard_enum_match_arm, reason = "winit has dozens of events; these are ours")]
        let a = match event {
            WindowEvent::CloseRequested => Some(Action::Quit),
            WindowEvent::Resized(_) => {
                gl.window.resize_surface(&gl.surface, &gl.ctx);
                fit_window(&mut self.model.view, &gl.window);
                None
            }
            // the logical size and the scale follow it, before any click reads them
            WindowEvent::ScaleFactorChanged { .. } => {
                return fit_window(&mut self.model.view, &gl.window);
            }
            WindowEvent::ModifiersChanged(m) => {
                let m = m.state();
                self.input.mods = Modifiers {
                    alt: m.alt_key(),
                    ctrl: m.control_key(),
                    shift: m.shift_key(),
                    command: m.control_key(),
                };
                None
            }
            WindowEvent::MouseInput { state, button, .. } => self.input.button(mouse_button(button), state == ElementState::Pressed, dpr),
            WindowEvent::CursorMoved { position, .. } => {
                let p = position.to_logical::<f32>(f64::from(dpr));
                let at = position.cast::<f32>();
                let a = self.input.cursor((p.x, p.y), PhysicalPoint { x: at.x, y: at.y });
                // the row under the cursor is highlighted: the one the wheel and clicks act on
                self.set_icon(icon);
                a
            }
            WindowEvent::MouseWheel { delta, .. } => self.input.wheel(wheel(delta, dpr), wheel_either(delta, dpr), &self.model.panels),
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                let Some(a) = self.input.key(&event.logical_key, &self.model.panels) else {
                    return;
                };
                Some(a)
            }
            WindowEvent::RedrawRequested => return self.redraw(event_loop),
            _ => return,
        };
        match a {
            Some(a) => self.act(event_loop, a),
            None => self.request_redraw(),
        }
    }
}

// }}}

// ========================================== Display ========================================== {{{

/// The window's theme: the one forced, else the desktop's `scheme`.
fn resolve(forced: Option<&'static Theme>, scheme: Option<u32>) -> &'static Theme {
    forced.unwrap_or_else(|| theme_of(scheme))
}

// }}}

// ========================================== Helpers ========================================== {{{

/// F11, Alt+Enter: borderless full screen on the window's monitor, or back.
fn toggle_fullscreen(w: &Window) {
    w.set_fullscreen(w.fullscreen().is_none().then_some(Fullscreen::Borderless(None)));
}

/// Where F12 saves: `tridi-YYYYMMDD-HHMMSS.png` at `now` (local time: year,
/// month, day, hours, minutes, seconds), in `cwd`; in `pictures` when `cwd`
/// is `/` (a launcher's), where nobody looks and nobody may write.
pub(crate) fn screenshot_path(cwd: &Path, pictures: Option<&Path>, now: (i32, u32, u32, u32, u32, u32)) -> PathBuf {
    let (year, month, day, hour, min, sec) = now;
    let dir = match pictures {
        Some(pictures) if cwd == Path::new("/") => pictures,
        _ => cwd,
    };
    dir.join(format!("tridi-{year:04}{month:02}{day:02}-{hour:02}{min:02}{sec:02}.png"))
}

/// The local time now: year, month, day, hours, minutes, seconds; zeros if
/// the C library can't tell.
fn local_now() -> (i32, u32, u32, u32, u32, u32) {
    // SAFETY: time(NULL) only returns the time; localtime_r writes into our
    // own tm (a plain C struct, all zeros a valid value) and keeps no pointer
    let tm = unsafe {
        let t = libc::time(ptr::null_mut());
        let mut tm: libc::tm = mem::zeroed();
        if libc::localtime_r(&raw const t, &raw mut tm).is_null() {
            return (0, 0, 0, 0, 0, 0);
        }
        tm
    };
    let u = |v: libc::c_int| u32::try_from(v).unwrap_or(0);
    (
        tm.tm_year + 1900,
        u(tm.tm_mon + 1),
        u(tm.tm_mday),
        u(tm.tm_hour),
        u(tm.tm_min),
        u(tm.tm_sec),
    )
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
fn normal_lines(
    cache: &mut NormalLines,
    files: &[FileNormals],
    view: &ViewState,
    visible: &[Option<bool>],
    screen: &RenderTarget,
) -> Vec<Line> {
    if files.is_empty() {
        return vec![];
    }
    let cam = &view.cam;
    let mvp = cam.projection() * cam.view();
    let size = view.logical;
    let key = normals::key(mvp, size, visible, files.iter().map(|(i, p, _)| (*i, p.len())));
    let sight = Sight {
        mvp,
        eye: cam.position(),
        along: view.ortho.then(|| cam.view_direction()),
        size,
    };
    let depth = || {
        let vp = view.viewport;
        Some(DepthBuffer {
            values: screen.read_depth(),
            width: usize::try_from(vp.width).ok()?,
            height: usize::try_from(vp.height).ok()?,
            unproject: cam.projection().invert()?,
        })
    };
    cache.lines(key, files, &sight, depth).to_vec()
}

/// The view told the window's size and scale as they are now.
fn fit_window(view: &mut ViewState, w: &Window) {
    view.set_window(viewport(w), scale(w), logical_size(w));
}

/// The window's size in logical pixels, as the cursor is.
fn logical_size(w: &Window) -> (f32, f32) {
    let s = w.inner_size().to_logical::<f32>(w.scale_factor());
    (s.width, s.height)
}

/// A line for the user on `out` (stdout): what tridi read, what it did.
fn tell(out: &mut dyn Write, line: fmt::Arguments) {
    #[expect(clippy::let_underscore_must_use, reason = "a closed stdout (a pipe to head) is no reason to stop")]
    let _ = writeln!(out, "{line}");
}

/// An error and its causes on one line, "a: b: c", as the binary prints them.
fn chain(e: &(dyn Error + 'static)) -> String {
    iter::successors(Some(e), |&e| e.source())
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(": ")
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DARK, LIGHT};

    // F12's file: in the current directory, or the pictures' from `/`
    #[test]
    fn screenshot_name_and_place() {
        let t = (2026, 12, 10, 9, 5, 3);
        assert_eq!(
            screenshot_path(Path::new("/home/r/scans"), None, t),
            Path::new("/home/r/scans/tridi-20261210-090503.png")
        );
        assert_eq!(
            screenshot_path(Path::new("/"), Some(Path::new("/home/r/Pictures")), t),
            Path::new("/home/r/Pictures/tridi-20261210-090503.png")
        );
    }

    #[test]
    fn forced_theme_wins() {
        assert_eq!(resolve(Some(&LIGHT), Some(1)).name, LIGHT.name);
        assert_eq!(resolve(None, Some(1)).name, DARK.name);
        assert_eq!(resolve(None, None).name, LIGHT.name);
    }
}

// }}}
