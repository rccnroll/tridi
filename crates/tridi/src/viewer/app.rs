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
    ptr, slice,
    sync::{
        Arc, Once,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use three_d::{ClearState, Event, Modifiers, PhysicalPoint, RenderTarget, SquareMatrix, Vec3};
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
        Action, Panels, base_style, caps, close_picker, cycle, file_styles, file_tint, flip_switch, layer_styles, legend_mode, legend_size,
        reset, resize, retint,
    },
    camera::{
        View, apply_view, depth_at, orbit_around, orbit_step, pan_step, parse_view, set_ortho, step_fov, unproject, view_dir, view_text,
    },
    document::{Document, Entry, done_line},
    input::{self, mouse_button, wheel, wheel_either},
    load::{Generation, Loaded, Ready, Source, State, load_all},
    navigate::{ZOOM_MAX, ZOOM_MIN, navigate, pans},
    normals::{self, DepthBuffer, FileNormals, Line, NormalLines, Sight},
    overlay::{Look, PanelView, draw_marks, draw_normals, hint, note, overlay, picker, picks_panel, row, status_line},
    window::{Gl, scale, viewport, visuals, with_event_loop},
};
use crate::{
    FOV, FileId, Input, LoadError, LoadResult, Style, Theme,
    display::{ColorMode, Display, settings},
    is_gltf,
    pick::{self, Pick},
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

/// The picks panel's rows at most: the wheel scrolls the rest.
const PANEL_ROWS: usize = 8;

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
        panels: Panels {
            legend: doc.entries().len() > 1,
            ..Panels::default()
        },
        input: input::Input::default(),
        normal_lines: NormalLines::default(),
        doc,
        orbit_at: None,
        orbit_point: false,
        pick_at: None,
        theme,
        follow: forced.is_none(),
        app_id,
        up,
        out,
        gl: None,
        err: None,
        failed: vec![],
        display: Display::default(),
        shot: false,
        clipboard: None,
        copied: None,
        moved: false,
        view: View::Iso,
        fov: FOV,
        ortho: false,
        axes: true,
        grid: false,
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
#[expect(
    clippy::struct_excessive_bools,
    reason = "the panels and the view's state: independent flags, not a state machine"
)]
struct App {
    /// the `show()` this window is: a loader event of another is dropped
    generation: Generation,
    /// the files, in legend order, and the points picked on them
    doc: Document,
    /// the legend, the help, the picks panel and the color picker
    panels: Panels,
    /// the keyboard's and the mouse's state, and what the last frame drew
    /// that a click can land on
    input: input::Input,
    /// N's lines on screen, kept while the view doesn't change
    normal_lines: NormalLines,
    /// a double click's pixel, physical, from the top left: the next frame
    /// reads the depth there and orbits around what it hits
    orbit_at: Option<(f32, f32)>,
    /// the view orbits around a double-clicked point, until a view key, R
    /// or a double click on the background frames the scene again
    orbit_point: bool,
    /// a Shift click's pixel that found no cloud point, physical, from the
    /// top left: the next frame reads the depth there and picks the mesh's
    /// surface it hits
    pick_at: Option<(f32, f32)>,
    /// files not read yet
    pending: usize,
    theme: &'static Theme,
    /// no theme forced: the desktop's is followed
    follow: bool,
    /// the Wayland `app_id` the dock groups the window by
    #[expect(clippy::struct_field_names, reason = "winit and the builder call it app_id")]
    app_id: String,
    up: Vec3,
    /// stdout: the files turned off and on, the points picked and removed
    out: Box<dyn Write>,
    gl: Option<Gl>,
    /// what closed the window, if not the user
    err: Option<ViewError>,
    /// the files that failed, and why
    failed: Vec<(String, LoadError)>,
    /// how every file is drawn, unless its own overrides say otherwise
    display: Display,
    /// F12: the next frame saves the scene to a PNG
    shot: bool,
    /// made at the first copy, and kept: on X11 what's copied goes with it
    clipboard: Option<arboard::Clipboard>,
    /// when the last copy or paste was, and the note that says how it went
    copied: Option<(Instant, String)>,
    /// the user moved the view: a file read later no longer reframes it
    moved: bool,
    /// 1 3 7 9: the view a file read later reframes, R back to iso
    view: View,
    /// Shift + wheel, [ ]: the field of view, degrees; in orthographic the
    /// height it shows at the target
    fov: f32,
    /// O: orthographic
    ortho: bool,
    /// X: the axis triad, on from the start
    axes: bool,
    /// G: the ground grid
    grid: bool,
}

impl App {
    /// A piece read: into the scene, the window opened if it's the first.
    fn part(&mut self, event_loop: &ActiveEventLoop, id: FileId, r: Ready) {
        if let Some(e) = self.doc.get_mut(id) {
            if let Some(c) = r.cloud {
                e.cloud = Some(c);
            }
            e.normals.0.extend(r.vertices);
            e.normals.1.extend(r.normals);
        }
        let to = self.doc.get(id).and_then(layer);
        let layer = match self.show(event_loop, to, r.input) {
            Ok(layer) => layer,
            Err(e) => {
                self.err = Some(e);
                return event_loop.exit();
            }
        };
        if let Some(f) = self.doc.get_mut(id) {
            if let State::Shown { count, bb, .. } = &mut f.state {
                *count += r.count;
                bb.expand_with_aabb(r.bb);
            } else {
                f.state = State::Shown {
                    layer,
                    caps: r.caps,
                    // the theme now, which may not be the one it was read under
                    tint: self.theme.tint(f.slot),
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
        if let Some(f) = self.doc.get_mut(id) {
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
    /// (a STEP file's next solid); returns the layer.
    fn show(&mut self, event_loop: &ActiveEventLoop, to: Option<usize>, input: Input) -> ViewResult<usize> {
        let Some(gl) = self.gl.as_mut() else {
            self.gl = Some(Gl::open(event_loop, self.doc.entries(), &self.app_id, self.theme, self.up, input)?);
            return Ok(0);
        };
        let layer = match (to, input) {
            (Some(layer), Input::Mesh(m)) => {
                gl.scene.add_to(layer, m)?;
                layer
            }
            // only meshes come in pieces
            (_, input) => gl.scene.add(input)?,
        };
        if !self.moved {
            self.frame();
        }
        Ok(layer)
    }

    /// Does what `a` says, on the document, the view and the panels.
    #[expect(clippy::too_many_lines, reason = "one arm per action, each a line or a few")]
    fn apply(&mut self, event_loop: &ActiveEventLoop, a: Action) {
        match a {
            Action::SetView(v) => self.view(v),
            Action::Reset => self.reset_view(),
            Action::Ortho => {
                self.ortho = !self.ortho;
                if let Some(gl) = self.gl.as_mut() {
                    set_ortho(&mut gl.cam, self.ortho, self.fov);
                }
            }
            Action::Orbit { dx, dy } => {
                if let Some(gl) = self.gl.as_mut() {
                    orbit_step(&mut gl.cam, self.up, dx, dy);
                }
                self.moved = true;
            }
            Action::Pan { dx, dy } => {
                if let Some(gl) = self.gl.as_mut() {
                    pan_step(&mut gl.cam, dx, dy);
                }
                // the target leaves the double-clicked point
                self.orbit_point = false;
                self.moved = true;
            }
            Action::Fov(steps) => self.zoom_fov(steps),
            Action::Drag { button, delta, at, mods } => {
                // a pan takes the target off the double-clicked point
                self.orbit_point &= !pans(button, mods.shift);
                self.navigate(Event::MouseMotion {
                    button: Some(button),
                    delta,
                    position: at,
                    modifiers: mods,
                    handled: false,
                });
            }
            Action::Zoom { y, mods } => self.navigate(Event::MouseWheel {
                delta: (0.0, y),
                position: PhysicalPoint { x: 0.0, y: 0.0 },
                modifiers: mods,
                handled: false,
            }),
            Action::OrbitAt(px) => self.orbit_at = Some(px),
            Action::OrbitAround(at) => self.double_clicked(at),
            Action::CopyView => {
                if let Some(gl) = self.gl.as_ref() {
                    let text = view_text(&gl.cam, self.fov, self.ortho);
                    self.clip(text, "copied the view".to_owned());
                }
            }
            Action::Paste => self.paste(event_loop),
            Action::SetCamera(v) => {
                if let Some(gl) = self.gl.as_mut() {
                    self.fov = apply_view(&mut gl.cam, v, gl.scene.radius());
                    self.ortho = v.4;
                    self.moved = true;
                    self.orbit_point = false;
                }
            }
            Action::Axes => {
                self.axes = !self.axes;
                if let Some(gl) = self.gl.as_mut() {
                    gl.scene.set_axes(self.axes);
                }
            }
            Action::Grid => {
                self.grid = !self.grid;
                if let Some(gl) = self.gl.as_mut() {
                    gl.scene.set_grid(self.grid);
                }
            }
            Action::Resize { target, by } => resize(&mut self.display, &mut self.doc, target, by),
            Action::Cycle(target) => cycle(&mut self.display, &mut self.doc, target),
            Action::Flip { switch, target } => flip_switch(&mut self.display, &mut self.doc, switch, target),
            Action::Toggle(id) => self.toggle(id),
            Action::ToggleAll => self.toggle_all(),
            Action::ResetFile(id) => reset(&mut self.doc, id),
            Action::OpenPicker(id) => self.panels.picker = Some(id),
            Action::ClosePicker => self.panels.picker = None,
            Action::PickColor(id, tint) => self.picked(id, tint),
            Action::Legend => self.panels.legend = !self.panels.legend,
            Action::Help => self.panels.help = !self.panels.help,
            Action::Pick(at) => self.pick(at),
            Action::PickSurface(at) => self.pick_surface(at),
            Action::Unpick(n) => self.unpick(n),
            Action::ClearPicks => {
                while !self.doc.picks.is_empty() {
                    self.unpick(None);
                }
            }
            Action::CopyPicks(n) => self.copy(n),
            Action::ScrollPicks { up } => {
                self.panels.top = pick::scroll(self.doc.picks.len(), self.panels.top, PANEL_ROWS, up);
            }
            Action::PicksPanel => self.panels.picks = !self.panels.picks,
            Action::SetTheme(theme) => self.set_theme(theme),
            Action::Screenshot => self.shot = true,
            Action::Fullscreen => {
                if let Some(gl) = self.gl.as_ref() {
                    toggle_fullscreen(&gl.window);
                }
            }
            Action::Escape if close_picker(&mut self.panels.picker) => {}
            Action::Escape | Action::Quit => event_loop.exit(),
        }
    }

    /// A mouse drag or wheel turn on the view: orbit, pan or zoom.
    fn navigate(&mut self, mut e: Event) {
        let Some(gl) = self.gl.as_mut() else { return };
        self.moved = true;
        let (dpr, r) = (scale(&gl.window), gl.scene.radius());
        navigate(&mut gl.cam, slice::from_mut(&mut e), dpr, r * ZOOM_MIN, r * ZOOM_MAX, self.up);
    }

    /// A: any on, all off; all off, all on.
    fn toggle_all(&mut self) {
        let Some(gl) = self.gl.as_ref() else { return };
        let on = !gl.scene.visible().iter().any(|v| *v);
        let flip: Vec<FileId> = (self.doc.entries().iter())
            .filter(|f| {
                matches!(f.state, State::Shown { layer, .. }
                    if gl.scene.visible().get(layer).is_some_and(|v| *v != on))
            })
            .map(|f| f.id)
            .collect();
        for id in flip {
            self.toggle(id);
        }
    }

    /// Frames the scene from the view `v`, ortho and field of view as they
    /// are; files read later are framed the same way.
    fn view(&mut self, v: View) {
        self.view = v;
        self.moved = false;
        self.orbit_point = false;
        self.frame();
    }

    /// R: the start's view and field of view; orthographic stays as O left it.
    fn reset_view(&mut self) {
        self.fov = FOV;
        self.view(View::Iso);
    }

    /// The camera on the current view, framing every shown file.
    fn frame(&mut self) {
        let Some(gl) = self.gl.as_mut() else { return };
        let (dir, cam_up) = view_dir(self.view, self.up);
        gl.cam = gl.scene.camera_along(viewport(&gl.window), dir, cam_up, self.fov);
        if self.ortho {
            set_ortho(&mut gl.cam, true, self.fov);
        }
    }

    /// The field of view `steps` of `FOV_STEP` wider, within bounds, the view kept.
    fn zoom_fov(&mut self, steps: i32) {
        self.set_fov(step_fov(self.fov, steps));
    }

    /// The field of view `fov` degrees, the view kept.
    fn set_fov(&mut self, fov: f32) {
        self.fov = fov;
        if let Some(gl) = self.gl.as_mut() {
            set_ortho(&mut gl.cam, self.ortho, self.fov);
        }
    }

    /// Turns the file `id` off or on, if it's shown.
    fn toggle(&mut self, id: FileId) {
        if let Some(gl) = self.gl.as_mut()
            && let Some(f) = self.doc.get(id)
            && let State::Shown { layer, .. } = f.state
            && let Some(on) = gl.scene.toggle(layer)
        {
            tell(&mut *self.out, format_args!("{}: {}", f.name, if on { "on" } else { "off" }));
        }
    }

    /// Shift + click at `at` (logical pixels): the point of a shown cloud
    /// under it, kept and told on stdout; none there, the next frame looks
    /// for a shown mesh's surface.
    fn pick(&mut self, at: (f32, f32)) {
        let Some(gl) = self.gl.as_ref() else { return };
        let mvp = gl.cam.projection() * gl.cam.view();
        let visible = gl.scene.visible();
        // sizes in logical pixels, as the cursor is
        let styles = file_styles(&self.display, self.doc.entries(), self.theme, 1.0);
        let clouds = self.doc.entries().iter().zip(&styles).filter_map(|(f, style)| {
            let State::Shown { layer, .. } = f.state else { return None };
            let c = f.cloud.as_ref().filter(|_| visible.get(layer).is_some_and(|v| *v))?;
            // a big point is picked anywhere it's drawn
            let size = style.map_or(0.0, |s| s.size);
            let radius = pick::PICK_RADIUS.max(size / 2.0);
            Some((f.id, c.points.as_slice(), radius))
        });
        let Some((file, i)) = pick::under(clouds, mvp, logical_size(&gl.window), at) else {
            let dpr = scale(&gl.window);
            self.pick_at = Some((at.0 * dpr, at.1 * dpr));
            return;
        };
        let Some(c) = self.doc.get(file).and_then(|f| f.cloud.as_ref()) else {
            return;
        };
        let Some(&at) = c.points.get(i) else { return };
        self.keep(Pick {
            file: Some(file),
            index: Some(c.file_index(i)),
            at: at.into(),
        });
    }

    /// The surface point a Shift click found at `at`: a pick if it's on a
    /// shown mesh, its file the one whose box holds it, if only one does.
    fn pick_surface(&mut self, at: Vec3) {
        let Some(gl) = self.gl.as_ref() else { return };
        let visible = gl.scene.visible();
        let meshes = self.doc.entries().iter().filter_map(|f| match &f.state {
            State::Shown { layer, caps, bb, .. } if caps.mesh && visible.get(*layer).is_some_and(|v| *v) => {
                Some((f.id, bb.min(), bb.max()))
            }
            State::Shown { .. } | State::Loading | State::Failed => None,
        });
        if let Some(p) = pick::surface(at, meshes) {
            self.keep(p);
        }
    }

    /// A pick kept, told on stdout.
    fn keep(&mut self, p: Pick) {
        tell(
            &mut *self.out,
            format_args!("{}", pick::line("picked", &p, pick::path_of(&p, |id| given(&self.doc, id)))),
        );
        // the panel shows up with the first pick: no terminal, no stdout
        self.panels.picks |= self.doc.picks.is_empty();
        self.panels.top = None;
        self.doc.picks.push(p);
    }

    /// Pick `n` (0-based) taken off, or the last one, told on stdout.
    fn unpick(&mut self, n: Option<usize>) {
        let n = n.unwrap_or(self.doc.picks.len().saturating_sub(1));
        if n < self.doc.picks.len() {
            let p = self.doc.picks.remove(n);
            tell(
                &mut *self.out,
                format_args!("{}", pick::line("removed", &p, pick::path_of(&p, |id| given(&self.doc, id)))),
            );
        }
    }

    /// Copies pick `n` (0-based), or all of them, as their stdout lines; the
    /// panel says how it went for a while.
    fn copy(&mut self, n: Option<usize>) {
        let picks = match n {
            Some(n) => self.doc.picks.get(n..=n).unwrap_or_default(),
            None => &self.doc.picks,
        };
        if picks.is_empty() {
            return;
        }
        let text = pick::copy(picks, |id| given(&self.doc, id));
        let what = if picks.len() == 1 {
            "1 point".to_owned()
        } else {
            format!("{} points", picks.len())
        };
        self.clip(text, format!("copied {what}"));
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
            Some(v) => self.apply(event_loop, Action::SetCamera(v)),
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
        let Some(gl) = self.gl.as_ref() else { return vec![] };
        let mvp = gl.cam.projection() * gl.cam.view();
        let size = logical_size(&gl.window);
        // a surface pick of no one file always shows
        let shown = |file: Option<FileId>| {
            file.is_none_or(|f| (self.doc.get(f).and_then(layer)).is_some_and(|l| gl.scene.visible().get(l).is_some_and(|v| *v)))
        };
        (self.doc.picks.iter().enumerate())
            .filter(|(_, p)| shown(p.file))
            .filter_map(|(n, p)| Some((n + 1, pick::screen(p.at, mvp, size)?)))
            .collect()
    }

    /// What the picks panel shows, if it's open: the picks in view, each
    /// with its place in `picks`, its row, its file's name when there are
    /// several files, and whether that file is shown.
    fn panel_view(&self) -> PanelView {
        let mut view = PanelView::default();
        let Some(gl) = self.gl.as_ref().filter(|_| self.panels.picks) else {
            return view;
        };
        let shown = |file: Option<FileId>| {
            file.is_none_or(|f| (self.doc.get(f).and_then(layer)).is_some_and(|l| gl.scene.visible().get(l).is_some_and(|v| *v)))
        };
        let picks = &self.doc.picks;
        let range = pick::shown(picks.len(), self.panels.top, PANEL_ROWS);
        (view.above, view.below) = (range.start, picks.len() - range.end);
        for (n, p) in picks.iter().enumerate().take(range.end).skip(range.start) {
            let name = (self.doc.entries().len() > 1).then(|| {
                p.file
                    .and_then(|f| self.doc.get(f))
                    .map_or_else(String::new, |f| pick::short_name(&f.name, NAME_MAX))
            });
            let prev = n.checked_sub(1).and_then(|k| picks.get(k));
            view.rows.push((n, pick::row(n + 1, p, prev), name, shown(p.file)));
        }
        view
    }

    /// Each layer's style this frame, sizes in physical pixels at `dpr`.
    fn styles(&self, dpr: f32) -> Vec<Style> {
        let per_file = file_styles(&self.display, self.doc.entries(), self.theme, dpr);
        let layers = self.gl.as_ref().map_or(0, |gl| gl.scene.visible().len());
        let files = self.doc.entries().iter().map(layer);
        layer_styles(layers, base_style(&self.display, dpr), files.zip(per_file))
    }

    /// What each file's legend row says of how it's drawn.
    fn looks(&self) -> Vec<Option<Look>> {
        let all = &self.display;
        (self.doc.entries().iter())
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
        self.doc.get(id).and_then(file_tint)
    }

    /// Another theme, the window open or not: the background, the panels,
    /// the ramp and the files' tints follow; a color the user picked stays.
    fn set_theme(&mut self, theme: &'static Theme) {
        if theme.name == self.theme.name {
            return;
        }
        debug!(theme = theme.name, "the desktop switched");
        self.theme = theme;
        retint(self.doc.entries_mut(), theme);
        if let Some(gl) = self.gl.as_mut() {
            gl.scene.set_ramp(theme.ramp, theme.scale());
            gl.gui.context().set_visuals(visuals(theme));
        }
        self.request_redraw();
    }

    /// The files N draws the normals of, by their place in the legend:
    /// shown, with normals on and some to draw.
    fn normals_on(&self) -> Vec<usize> {
        let Some(gl) = self.gl.as_ref() else { return vec![] };
        let visible = gl.scene.visible();
        (self.doc.entries().iter().enumerate())
            .filter(|(_, f)| {
                let shown = layer(f).is_some_and(|l| visible.get(l).is_some_and(|v| *v));
                let on = caps(f).is_some_and(|c| settings(&self.display, &f.overrides, c, [0.0; 3]).normals);
                shown && on && !f.normals.1.is_empty()
            })
            .map(|(i, _)| i)
            .collect()
    }

    /// A color picked for the file `id`: its tint, and its points (or mesh) in tint mode.
    fn picked(&mut self, id: FileId, tint: [f32; 3]) {
        if let Some(f) = self.doc.get_mut(id) {
            f.overrides.tint = Some(tint);
            f.overrides.color = Some(ColorMode::Tint);
        }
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
        let marks = self.marks();
        let normals_on = self.normals_on();
        // a line says its file: its tint, the one its swatch shows in tint mode
        let line_colors: Vec<[f32; 3]> = (self.doc.entries().iter())
            .map(|f| file_tint(f).unwrap_or_else(|| self.theme.tint(f.slot)))
            .collect();
        // the palette has six colors: always there
        let away = self.theme.palette.get(WARNING).copied().unwrap_or_default();
        let lines = self.panel_view();
        // "copied" stays a while, then a timer redraws without it
        self.copied = self.copied.take().filter(|(t, _)| t.elapsed() < COPIED_FOR);
        if let Some((t, _)) = &self.copied {
            event_loop.set_control_flow(ControlFlow::WaitUntil(*t + COPIED_FOR));
        }
        let status = self.copied.as_ref().map(|(_, s)| s.as_str());
        let looks = self.looks();
        let tint = self.panels.picker.and_then(|id| self.tint(id));
        let Some(dpr) = self.gl.as_ref().map(|gl| scale(&gl.window)) else {
            return;
        };
        let styles = self.styles(dpr);
        let Some(gl) = self.gl.as_mut() else { return };
        let vp = viewport(&gl.window);
        gl.cam.set_viewport(vp);
        let screen = RenderTarget::screen(&gl.context, vp.width, vp.height);
        let [r, g, b] = self.theme.bg;
        screen.clear(ClearState::color_and_depth(r, g, b, 1.0, 1.0));
        gl.scene.render(&screen, &gl.cam, &styles);
        // F12: the scene alone, the panels not drawn yet; three-d's
        // read_color gives the top row first
        let shot = mem::take(&mut self.shot).then(|| (screen.read_color::<[u8; 4]>(), vp.width, vp.height));
        // a double click's point, from the depth the scene left (the panels
        // come next); Some(None) on the background
        let surface = |px| {
            let (px, d) = depth_at(&screen, vp, px)?;
            unproject(&gl.cam, px, d)
        };
        let center = self.orbit_at.take().map(surface);
        // a Shift click on no cloud point: the surface under it, if any
        let picked = self.pick_at.take().and_then(surface);
        // N's lines, now that the scene's depth hides what it covers; a
        // moving view's are a stride of the points: the next frame, all
        let files: Vec<FileNormals> = (normals_on.iter())
            .filter_map(|&i| Some(file_normals(i, self.doc.entries().get(i)?)))
            .collect();
        let normal_lines = normal_lines(&mut self.normal_lines, &files, gl, &screen, self.ortho);
        if !files.is_empty() && !self.normal_lines.complete() {
            gl.window.request_redraw();
        }
        let (visible, legend, help) = (gl.scene.visible(), self.panels.legend, self.panels.help);
        let state = status_line(
            self.ortho,
            self.fov,
            self.display.size_step,
            self.orbit_point,
            gl.scene.grid_size(&gl.cam),
        );
        let ms = gl.start.elapsed().as_secs_f64() * 1000.0;
        let input = &mut self.input;
        let (hover, over) = (row(&input.rows, input.cursor), row(&input.panel_rows, input.cursor));
        let (rows, swatches) = (&mut input.rows, &mut input.swatches);
        let (panel_rows, panel_rect) = (&mut input.panel_rows, &mut input.panel_rect);
        let mut events = mem::take(&mut input.gui_events);
        let (open, mut color) = (self.panels.picker, tint);
        let mut shown = None;
        gl.gui.update(&mut events, ms, vp, dpr, |ui| {
            (*rows, *swatches) = overlay(ui, self.doc.entries(), visible, &looks, hover, legend, help);
            hint(ui, self.doc.entries(), help, &state);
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
        self.panels.picker = self.panels.picker.filter(|_| shown.is_some());
        self.input.picker_rect = shown.map(|(r, _)| r);
        if let (Some(id), Some((_, true)), Some(c)) = (self.panels.picker, shown, color) {
            // the scene was drawn before the picker: again, with the new color
            self.apply(event_loop, Action::PickColor(id, c));
            self.request_redraw();
        }
        if let Some(p) = picked {
            self.apply(event_loop, Action::PickSurface(p));
            self.request_redraw();
        }
        if let Some((pixels, width, height)) = shot {
            self.save_shot(&pixels, width, height);
            self.request_redraw();
        }
        if let Some(at) = center {
            self.apply(event_loop, Action::OrbitAround(at));
        }
    }

    /// A double click on `at`, the scene's point under it: around it from
    /// now on, or on the background (None) the start's view, as R.
    fn double_clicked(&mut self, at: Option<Vec3>) {
        match at {
            Some(p) => {
                if let Some(gl) = self.gl.as_mut() {
                    orbit_around(&mut gl.cam, p);
                }
                self.moved = true;
                self.orbit_point = true;
            }
            None => self.reset_view(),
        }
        self.request_redraw();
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
            Loaded::Scheme(scheme) if self.follow => self.apply(event_loop, Action::SetTheme(theme_of(Some(scheme)))),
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
        if let Some(a) = self.input.picker_event(&event, &self.panels, dpr, height) {
            // the pointer kept right for when the picker closes
            self.set_icon(icon);
            if let Some(a) = a {
                self.apply(event_loop, a);
            }
            return self.request_redraw();
        }
        #[expect(clippy::wildcard_enum_match_arm, reason = "winit has dozens of events; these are ours")]
        let a = match event {
            WindowEvent::CloseRequested => Some(Action::Quit),
            WindowEvent::Resized(_) => {
                gl.window.resize_surface(&gl.surface, &gl.ctx);
                None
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
            WindowEvent::MouseWheel { delta, .. } => self.input.wheel(wheel(delta, dpr), wheel_either(delta, dpr), &self.panels),
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                let Some(a) = self.input.key(&event.logical_key, &self.panels) else {
                    return;
                };
                Some(a)
            }
            WindowEvent::RedrawRequested => return self.redraw(event_loop),
            _ => return,
        };
        if let Some(a) = a {
            self.apply(event_loop, a);
        }
        self.request_redraw();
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

/// N's lines of `files` as `gl`'s camera sees them, the depth buffer read
/// from `screen` (the scene drawn) only when they're recomputed.
fn normal_lines(cache: &mut NormalLines, files: &[FileNormals], gl: &Gl, screen: &RenderTarget, ortho: bool) -> Vec<Line> {
    if files.is_empty() {
        return vec![];
    }
    let mvp = gl.cam.projection() * gl.cam.view();
    let size = logical_size(&gl.window);
    let key = normals::key(mvp, size, gl.scene.visible(), files.iter().map(|(i, p, _)| (*i, p.len())));
    let sight = Sight {
        mvp,
        eye: gl.cam.position(),
        along: ortho.then(|| gl.cam.view_direction()),
        size,
    };
    let depth = || {
        let vp = viewport(&gl.window);
        Some(DepthBuffer {
            values: screen.read_depth(),
            width: usize::try_from(vp.width).ok()?,
            height: usize::try_from(vp.height).ok()?,
            unproject: gl.cam.projection().invert()?,
        })
    };
    cache.lines(key, files, &sight, depth).to_vec()
}

/// The scene's layer of a file, once shown: files come in as they're read.
fn layer(f: &Entry) -> Option<usize> {
    match f.state {
        State::Shown { layer, .. } => Some(layer),
        State::Loading | State::Failed => None,
    }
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

/// What a pick's line names of the file `id`: its path as given.
fn given(doc: &Document, id: FileId) -> Option<&str> {
    doc.get(id).map(|f| f.given.as_str())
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
