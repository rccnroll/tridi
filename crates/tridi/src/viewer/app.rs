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
use three_d::{ClearState, Event, Modifiers, MouseButton, PhysicalPoint, RenderTarget, SquareMatrix, Vec3, egui};
use winit::{
    application::ApplicationHandler,
    event::{ElementState, MouseButton as WinitButton, MouseScrollDelta, StartCause, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow},
    keyboard::{Key, NamedKey},
    platform::run_on_demand::EventLoopExtRunOnDemand,
    window::{CursorIcon, Fullscreen, Window, WindowId},
};

use super::{
    Shown, ViewError, ViewResult, Viewer,
    camera::{
        View, apply_view, depth_at, is_double, orbit_around, orbit_step, pan_step, parse_view, set_ortho, step_fov, unproject, view_dir,
        view_text,
    },
    load::{File, Generation, Loaded, Ready, Source, State, load_all},
    navigate::{WHEEL_NOTCH, WHEEL_PIXEL, ZOOM_MAX, ZOOM_MIN, navigate, pans},
    normals::{self, DepthBuffer, FileNormals, Line, NormalLines, Sight},
    overlay::{Click, Look, PanelView, click, draw_marks, draw_normals, hint, note, overlay, picker, picks_panel, row, status_line},
    window::{Gl, scale, viewport, visuals, with_event_loop},
};
use crate::{
    Cloud, FOV, Input, LoadError, LoadResult, Style, Theme,
    display::{Caps, ColorMode, Display, Overrides, STEP_MAX, STEP_MIN, Settings, modes, next, point_size, settings, shade, union_modes},
    is_gltf,
    pick::{self, Pick},
    scheme::{PORTAL_TIMEOUT, read, theme_of, watch},
    up_for,
};

// }}}

// ========================================= Constants ========================================= {{{

/// A mesh's vertices and their normals; a cloud's normals alone, its
/// points being in `App::clouds`.
type VertexNormals = (Vec<[f32; 3]>, Vec<[f32; 3]>);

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
    let files: Vec<File> = sources
        .iter()
        .map(|s| File {
            name: s.name(),
            state: State::Loading,
        })
        .collect();
    let paths: Vec<String> = sources.iter().map(Source::given).collect();
    let up = up_for(sources.iter().all(|s| matches!(s, Source::File(p) if is_gltf(p))));
    let generation = Generation::next();
    let mut app = App {
        generation,
        pending: files.len(),
        legend: files.len() > 1,
        clouds: paths.iter().map(|_| None).collect(),
        normals: paths.iter().map(|_| (vec![], vec![])).collect(),
        normal_lines: NormalLines::default(),
        overrides: paths.iter().map(|_| Overrides::default()).collect(),
        paths,
        picks: vec![],
        press: None,
        left_press: None,
        last_click: None,
        orbit_at: None,
        orbit_point: false,
        pick_at: None,
        files,
        theme,
        follow: forced.is_none(),
        app_id,
        up,
        out,
        gl: None,
        err: None,
        failed: vec![],
        display: Display::default(),
        help: false,
        shot: false,
        panel: false,
        panel_rows: vec![],
        panel_top: None,
        panel_rect: None,
        clipboard: None,
        copied: None,
        rows: vec![],
        swatches: vec![],
        picker: None,
        picker_rect: None,
        gui_events: vec![],
        moved: false,
        view: View::Iso,
        fov: FOV,
        ortho: false,
        axes: true,
        grid: false,
        cursor: None,
        button: None,
        mods: Modifiers::default(),
        size_wheel: (None, 0.0),
        fov_wheel: 0.0,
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
        load_all(sources, theme, generation, &stop, &events.create_proxy());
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
    files: Vec<File>,
    /// the files as given (a cloud's name for one from memory): what the pick lines name
    paths: Vec<String>,
    /// each file's points, if it's a cloud and shown: what Shift + click picks from
    clouds: Vec<Option<Cloud>>,
    /// each file's normals for N: a mesh's vertices and their normals, its
    /// pieces' appended as they come; a cloud's normals alone, one per point
    /// of its `clouds` entry
    normals: Vec<VertexNormals>,
    /// N's lines on screen, kept while the view doesn't change
    normal_lines: NormalLines,
    /// the points picked, in order: Shift + right click takes the last off
    picks: Vec<Pick>,
    /// the button and where it was pressed with Shift, logical pixels
    press: Option<(MouseButton, (f32, f32))>,
    /// where the left button was pressed without Shift, logical pixels: a
    /// click if released there, else a drag
    left_press: Option<(f32, f32)>,
    /// the last left click, when and where: the next one may make it double
    last_click: Option<(Instant, (f32, f32))>,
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
    /// each file's own settings: a display key with the mouse on its legend
    /// row sets them, a right click on the row clears them
    overrides: Vec<Overrides>,
    /// I: the legend, on from the start with several files
    legend: bool,
    /// ? or F1: the keys
    help: bool,
    /// F12: the next frame saves the scene to a PNG
    shot: bool,
    /// P: the picks panel, opened by the first pick
    panel: bool,
    /// the picks panel's rows on screen, logical pixels, and their pick: a click copies it
    panel_rows: Vec<(egui::Rect, usize)>,
    /// the first pick the panel shows, scrolled with the wheel; None follows the newest
    panel_top: Option<usize>,
    /// where the picks panel is, logical pixels, while it shows: Ctrl+C on
    /// it copies the picks, anywhere else the view
    panel_rect: Option<egui::Rect>,
    /// made at the first copy, and kept: on X11 what's copied goes with it
    clipboard: Option<arboard::Clipboard>,
    /// when the last copy or paste was, and the note that says how it went
    copied: Option<(Instant, String)>,
    /// the legend's rows on screen, logical pixels, and their file: a click toggles it
    rows: Vec<(egui::Rect, usize)>,
    /// the legend's swatches on screen, logical pixels, and their file: a click opens its picker
    swatches: Vec<(egui::Rect, usize)>,
    /// the file whose color picker is open: the mouse goes to egui, not to the view
    picker: Option<usize>,
    /// where the picker was last drawn, logical pixels: a click outside closes it
    picker_rect: Option<egui::Rect>,
    /// the mouse's events for egui while the picker is open, until the next frame
    gui_events: Vec<Event>,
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
    /// last cursor position, logical pixels
    cursor: Option<(f32, f32)>,
    button: Option<MouseButton>,
    mods: Modifiers,
    /// the point size's wheel turned short of a notch, in notches, and the
    /// file it was on (None: all files): a touchpad's small turns add up to
    /// a step
    size_wheel: (Option<usize>, f32),
    /// the field of view's wheel turned short of a notch, in notches
    fov_wheel: f32,
}

impl App {
    /// A piece read: into the scene, the window opened if it's the first.
    fn part(&mut self, event_loop: &ActiveEventLoop, i: usize, r: Ready) {
        if let (Some(c), Some(slot)) = (r.cloud, self.clouds.get_mut(i)) {
            *slot = Some(c);
        }
        if let Some((vertices, normals)) = self.normals.get_mut(i) {
            vertices.extend(r.vertices);
            normals.extend(r.normals);
        }
        let to = match self.files.get(i) {
            Some(File {
                state: State::Shown { layer, .. },
                ..
            }) => Some(*layer),
            _ => None,
        };
        let layer = match self.show(event_loop, to, r.input) {
            Ok(layer) => layer,
            Err(e) => {
                self.err = Some(e);
                return event_loop.exit();
            }
        };
        if let Some(f) = self.files.get_mut(i) {
            if let State::Shown { count, bb, .. } = &mut f.state {
                *count += r.count;
                bb.expand_with_aabb(r.bb);
            } else {
                f.state = State::Shown {
                    layer,
                    caps: r.caps,
                    // the theme now, which may not be the one it was read under
                    tint: self.theme.tint(i),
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
    fn done(&mut self, event_loop: &ActiveEventLoop, i: usize, result: LoadResult<usize>) {
        self.pending = self.pending.saturating_sub(1);
        if let Some(f) = self.files.get_mut(i) {
            match (result, &mut f.state) {
                (
                    Ok(n),
                    State::Shown {
                        caps,
                        tint,
                        count,
                        unit,
                        bb,
                        loading,
                        skipped,
                        ..
                    },
                ) => {
                    (*loading, *skipped) = (false, n);
                    let e = bb.max() - bb.min();
                    // the tint, when it's what the points get at the start
                    let tag = if caps.auto == ColorMode::Tint {
                        let [red, green, blue] = *tint;
                        format!("  color [{red:.2}, {green:.2}, {blue:.2}]")
                    } else {
                        String::new()
                    };
                    let skip = if n > 0 { format!(", {n} solids skipped") } else { String::new() };
                    tell(
                        &mut *self.out,
                        format_args!("{}: {count} {unit}, extent [{:.3}, {:.3}, {:.3}]{tag}{skip}", f.name, e.x, e.y, e.z),
                    );
                }
                (Err(e), state) => {
                    warn!("{}: {}", f.name, chain(&e));
                    *state = State::Failed;
                    self.failed.push((f.name.clone(), e));
                }
                // a load that went well sent at least one piece
                (Ok(_), _) => {}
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
            self.gl = Some(Gl::open(event_loop, &self.files, &self.app_id, self.theme, self.up, input)?);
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

    /// A key pressed; true if the scene has to be drawn again.
    fn key(&mut self, event_loop: &ActiveEventLoop, key: &Key) -> bool {
        let Some(gl) = self.gl.as_mut() else { return false };
        let Some(c) = key_name(key) else { return false };
        let shift = self.mods.shift;
        match c.as_str() {
            "r" => self.reset_view(),
            "9" => self.view(View::Iso),
            "1" => self.view(View::Front),
            "3" => self.view(View::Right),
            "7" => self.view(View::Top),
            "o" => {
                self.ortho = !self.ortho;
                set_ortho(&mut gl.cam, self.ortho, self.fov);
            }
            // vim's left, down, up, right: as a drag that way, with Shift a pan
            "h" | "j" | "k" | "l" => {
                let (dx, dy) = match c.as_str() {
                    "h" => (-1.0, 0.0),
                    "j" => (0.0, 1.0),
                    "k" => (0.0, -1.0),
                    _ => (1.0, 0.0),
                };
                if shift {
                    pan_step(&mut gl.cam, dx, dy);
                    // the target leaves the double-clicked point
                    self.orbit_point = false;
                } else {
                    orbit_step(&mut gl.cam, self.up, dx, dy);
                }
                self.moved = true;
            }
            "[" => self.zoom_fov(-1),
            "]" => self.zoom_fov(1),
            "+" | "=" => self.resize(1),
            "-" => self.resize(-1),
            "escape" if close_picker(&mut self.picker) => {}
            "q" | "escape" => event_loop.exit(),
            "?" | "f1" => self.help = !self.help,
            "f11" => toggle_fullscreen(&gl.window),
            "enter" if self.mods.alt => toggle_fullscreen(&gl.window),
            "f12" => self.shot = true,
            "p" => self.panel = !self.panel,
            "delete" => {
                while !self.picks.is_empty() {
                    self.unpick(None);
                }
            }
            // on the picks panel the picks, anywhere else the view
            "c" if self.mods.ctrl => {
                if (self.panel_rect.zip(self.cursor)).is_some_and(|(r, (x, y))| r.contains(egui::pos2(x, y))) {
                    self.copy(None);
                } else {
                    let text = view_text(&gl.cam, self.fov, self.ortho);
                    self.clip(text, "copied the view".to_owned());
                }
            }
            "v" if self.mods.ctrl => self.paste(),
            "c" => {
                let (target, caps) = (self.target(), caps(&self.files));
                cycle(&mut self.display, &mut self.overrides, &caps, target);
            }
            // meshes' wireframe, flat shading, back faces, the normals, under the mouse rule
            "w" | "s" | "b" | "n" => {
                let own = self.target().and_then(|i| self.overrides.get_mut(i));
                let d = &mut self.display;
                let (all, own) = match c.as_str() {
                    "w" => (&mut d.wire, own.map(|o| &mut o.wire)),
                    "s" => (&mut d.flat, own.map(|o| &mut o.flat)),
                    "n" => (&mut d.normals, own.map(|o| &mut o.normals)),
                    _ => (&mut d.cull, own.map(|o| &mut o.cull)),
                };
                flip(all, own);
            }
            "x" => {
                self.axes = !self.axes;
                gl.scene.set_axes(self.axes);
            }
            "g" => {
                self.grid = !self.grid;
                gl.scene.set_grid(self.grid);
            }
            "i" => self.legend = !self.legend,
            "a" => {
                // any on: all off; all off: all on
                let on = !gl.scene.visible().iter().any(|v| *v);
                let flip: Vec<usize> = (self.files.iter().enumerate())
                    .filter(|(_, f)| {
                        matches!(f.state, State::Shown { layer, .. }
                            if gl.scene.visible().get(layer).is_some_and(|v| *v != on))
                    })
                    .map(|(i, _)| i)
                    .collect();
                for i in flip {
                    self.toggle(i);
                }
            }
            _ => return false,
        }
        true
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

    /// Turns the i-th file off or on, if it's shown.
    fn toggle(&mut self, i: usize) {
        if let Some(gl) = self.gl.as_mut()
            && let Some(f) = self.files.get(i)
            && let State::Shown { layer, .. } = f.state
            && let Some(on) = gl.scene.toggle(layer)
        {
            tell(&mut *self.out, format_args!("{}: {}", f.name, if on { "on" } else { "off" }));
        }
    }

    /// A Shift click: left picks the point at `at`, right takes the last pick off.
    fn clicked(&mut self, b: MouseButton, at: (f32, f32)) {
        if b == MouseButton::Left {
            self.pick(at);
        } else {
            self.unpick(None);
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
        let styles = file_styles(&self.display, &self.overrides, &caps(&self.files), self.theme, 1.0);
        let clouds = self.files.iter().zip(&self.clouds).enumerate().filter_map(|(i, (f, c))| {
            let State::Shown { layer, .. } = f.state else { return None };
            let c = c.as_ref().filter(|_| visible.get(layer).is_some_and(|v| *v))?;
            // a big point is picked anywhere it's drawn
            let size = styles.get(i).copied().flatten().map_or(0.0, |s| s.size);
            let radius = pick::PICK_RADIUS.max(size / 2.0);
            Some((i, c.points.as_slice(), radius))
        });
        let Some((file, i)) = pick::under(clouds, mvp, logical_size(&gl.window), at) else {
            let dpr = scale(&gl.window);
            self.pick_at = Some((at.0 * dpr, at.1 * dpr));
            return;
        };
        let Some(c) = self.clouds.get(file).and_then(Option::as_ref) else {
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
        let meshes = self.files.iter().enumerate().filter_map(|(i, f)| match &f.state {
            State::Shown { layer, caps, bb, .. } if caps.mesh && visible.get(*layer).is_some_and(|v| *v) => Some((i, bb.min(), bb.max())),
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
            format_args!("{}", pick::line("picked", &p, pick::path_of(&p, &self.paths))),
        );
        // the panel shows up with the first pick: no terminal, no stdout
        self.panel |= self.picks.is_empty();
        self.panel_top = None;
        self.picks.push(p);
    }

    /// Pick `n` (0-based) taken off, or the last one, told on stdout.
    fn unpick(&mut self, n: Option<usize>) {
        let n = n.unwrap_or(self.picks.len().saturating_sub(1));
        if n < self.picks.len() {
            let p = self.picks.remove(n);
            tell(
                &mut *self.out,
                format_args!("{}", pick::line("removed", &p, pick::path_of(&p, &self.paths))),
            );
        }
    }

    /// A click on the picks panel's row `n`: left copies that pick, right
    /// takes it off.
    fn panel_click(&mut self, b: Option<MouseButton>, n: usize) {
        match b {
            Some(MouseButton::Left) => self.copy(Some(n)),
            Some(MouseButton::Right) => self.unpick(Some(n)),
            _ => {}
        }
    }

    /// Copies pick `n` (0-based), or all of them, as their stdout lines; the
    /// panel says how it went for a while.
    fn copy(&mut self, n: Option<usize>) {
        let picks = match n {
            Some(n) => self.picks.get(n..=n).unwrap_or_default(),
            None => &self.picks,
        };
        if picks.is_empty() {
            return;
        }
        let text = pick::copy(picks, &self.paths);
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
    fn paste(&mut self) {
        let view = match self.clipboard().map(arboard::Clipboard::get_text) {
            Some(Ok(text)) => parse_view(&text),
            Some(Err(_)) => None,
            None => return self.copied = Some((Instant::now(), "no clipboard".to_owned())),
        };
        let Some(gl) = self.gl.as_mut() else { return };
        match view {
            Some(v) => {
                self.fov = apply_view(&mut gl.cam, v, gl.scene.radius());
                self.ortho = v.4;
                self.moved = true;
                self.orbit_point = false;
            }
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
        let shown =
            |file: Option<usize>| file.is_none_or(|f| layer(&self.files, f).is_some_and(|l| gl.scene.visible().get(l).is_some_and(|v| *v)));
        (self.picks.iter().enumerate())
            .filter(|(_, p)| shown(p.file))
            .filter_map(|(n, p)| Some((n + 1, pick::screen(p.at, mvp, size)?)))
            .collect()
    }

    /// What the picks panel shows, if it's open: the picks in view, each
    /// with its place in `picks`, its row, its file's name when there are
    /// several files, and whether that file is shown.
    fn panel_view(&self) -> PanelView {
        let mut view = PanelView::default();
        let Some(gl) = self.gl.as_ref().filter(|_| self.panel) else {
            return view;
        };
        let shown =
            |file: Option<usize>| file.is_none_or(|f| layer(&self.files, f).is_some_and(|l| gl.scene.visible().get(l).is_some_and(|v| *v)));
        let range = pick::shown(self.picks.len(), self.panel_top, PANEL_ROWS);
        (view.above, view.below) = (range.start, self.picks.len() - range.end);
        for (n, p) in self.picks.iter().enumerate().take(range.end).skip(range.start) {
            let name = (self.files.len() > 1).then(|| {
                p.file
                    .and_then(|f| self.files.get(f))
                    .map_or_else(String::new, |f| pick::short_name(&f.name, NAME_MAX))
            });
            let prev = n.checked_sub(1).and_then(|k| self.picks.get(k));
            view.rows.push((n, pick::row(n + 1, p, prev), name, shown(p.file)));
        }
        view
    }

    /// The file a display key acts on: the one whose legend row is under
    /// the mouse; None, all files, anywhere else or with the legend hidden.
    fn target(&self) -> Option<usize> {
        row(&self.rows, self.cursor).filter(|_| self.legend)
    }

    /// The point size `by` steps bigger, under the mouse rule.
    fn resize(&mut self, by: i32) {
        let target = self.target();
        resize(&mut self.display, &mut self.overrides, target, by);
    }

    /// The wheel turned `y` wheel units on the point size: its whole
    /// notches, under the mouse rule.
    fn wheel_size(&mut self, y: f32) {
        let target = self.target();
        let by = size_notches(&mut self.size_wheel, target, y);
        self.resize(by);
    }

    /// Each layer's style this frame, sizes in physical pixels at `dpr`.
    fn styles(&self, dpr: f32) -> Vec<Style> {
        let per_file = file_styles(&self.display, &self.overrides, &caps(&self.files), self.theme, dpr);
        let layers = self.gl.as_ref().map_or(0, |gl| gl.scene.visible().len());
        let files = (0..self.files.len()).map(|i| layer(&self.files, i));
        layer_styles(layers, base_style(&self.display, dpr), files.zip(per_file))
    }

    /// What each file's legend row says of how it's drawn.
    fn looks(&self) -> Vec<Option<Look>> {
        let all = &self.display;
        (self.files.iter().zip(&self.overrides))
            .map(|(f, o)| {
                let State::Shown { caps, tint, .. } = &f.state else { return None };
                let s = settings(all, o, caps, *tint);
                Some(Look {
                    swatch: (s.color == ColorMode::Tint).then_some(s.tint),
                    size: legend_size(all, &s),
                    mode: legend_mode(all, o, &s.color),
                })
            })
            .collect()
    }

    /// File `i`'s tint, its own or its base one, once it's shown.
    fn tint(&self, i: usize) -> Option<[f32; 3]> {
        file_tint(&self.files, &self.overrides, i)
    }

    /// Another theme, the window open or not: the background, the panels,
    /// the ramp and the files' tints follow; a color the user picked stays.
    fn set_theme(&mut self, theme: &'static Theme) {
        if theme.name == self.theme.name {
            return;
        }
        debug!(theme = theme.name, "the desktop switched");
        self.theme = theme;
        retint(&mut self.files, theme);
        if let Some(gl) = self.gl.as_mut() {
            gl.scene.set_ramp(theme.ramp, theme.scale());
            gl.gui.context().set_visuals(visuals(theme));
        }
        self.request_redraw();
    }

    /// The files N draws the normals of: shown, with normals on and some to draw.
    fn normals_on(&self) -> Vec<usize> {
        let Some(gl) = self.gl.as_ref() else { return vec![] };
        let caps = caps(&self.files);
        let visible = gl.scene.visible();
        (0..self.files.len())
            .filter(|&i| {
                let shown = layer(&self.files, i).is_some_and(|l| visible.get(l).is_some_and(|v| *v));
                let on = (self.overrides.get(i).zip(caps.get(i).copied().flatten()))
                    .is_some_and(|(o, c)| settings(&self.display, o, c, [0.0; 3]).normals);
                shown && on && self.normals.get(i).is_some_and(|(_, n)| !n.is_empty())
            })
            .collect()
    }

    /// A color picked for file `i`: its tint, and its points (or mesh) in tint mode.
    fn picked(&mut self, i: usize, tint: [f32; 3]) {
        if let Some(o) = self.overrides.get_mut(i) {
            o.tint = Some(tint);
            o.color = Some(ColorMode::Tint);
        }
    }

    /// A button pressed or released on the scene, `dpr` the window's scale:
    /// Shift + click picks, Shift + right click takes the last pick off; the
    /// second click of a double click orbits around the point under it from
    /// the next frame, which reads the depth there.
    fn scene_click(&mut self, b: Option<MouseButton>, pressed: bool, dpr: f32) {
        if let Some((click, at)) = shift_click(&mut self.press, self.cursor, self.mods.shift, b, pressed) {
            self.clicked(click, at);
        }
        let Some(at) = left_click(&mut self.left_press, self.cursor, self.mods.shift, b, pressed) else {
            return;
        };
        let now = Instant::now();
        if is_double(self.last_click, now, at) {
            self.last_click = None;
            self.orbit_at = Some((at.0 * dpr, at.1 * dpr));
        } else {
            self.last_click = Some((now, at));
        }
    }

    /// The pointer for where the cursor is: a hand on a legend or pick row.
    fn icon(&self) -> CursorIcon {
        if row(&self.rows, self.cursor)
            .or_else(|| row(&self.panel_rows, self.cursor))
            .is_some()
        {
            CursorIcon::Pointer
        } else {
            CursorIcon::Default
        }
    }

    /// The mouse while the picker is open: egui's, as three-d's events for
    /// the next frame, not the view's nor the legend's; a press outside the
    /// picker closes it and does nothing else. True if the event was the
    /// picker's (false for any other event, or with the picker closed).
    fn picker_mouse(&mut self, event: &WindowEvent) -> bool {
        let Some(gl) = self.gl.as_ref().filter(|_| self.picker.is_some()) else {
            return false;
        };
        let dpr = scale(&gl.window);
        let height = gl.window.inner_size().cast::<f32>().height;
        let modifiers = self.mods;
        #[expect(clippy::wildcard_enum_match_arm, reason = "the mouse's events; the others go on as usual")]
        let e = match event {
            WindowEvent::CursorMoved { position, .. } => {
                let p = position.to_logical::<f32>(f64::from(dpr));
                // the pointer kept right for when the picker closes
                let was = self.icon();
                self.cursor = Some((p.x, p.y));
                if let Some(gl) = self.gl.as_ref().filter(|_| self.icon() != was) {
                    gl.window.set_cursor(self.icon());
                }
                Some(Event::MouseMotion {
                    button: None,
                    delta: (0.0, 0.0),
                    position: gui_point((p.x, p.y), dpr, height),
                    modifiers,
                    handled: false,
                })
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let pressed = *state == ElementState::Pressed;
                let inside = (self.picker_rect.zip(self.cursor)).is_some_and(|(r, (x, y))| r.contains(egui::pos2(x, y)));
                if pressed && !inside {
                    self.picker = None;
                    self.request_redraw();
                    return true;
                }
                let at = self.cursor.map(|c| gui_point(c, dpr, height));
                mouse_button(*button).zip(at).map(|(button, position)| {
                    if pressed {
                        Event::MousePress {
                            button,
                            position,
                            modifiers,
                            handled: false,
                        }
                    } else {
                        Event::MouseRelease {
                            button,
                            position,
                            modifiers,
                            handled: false,
                        }
                    }
                })
            }
            WindowEvent::MouseWheel { delta, .. } => self.cursor.map(|c| Event::MouseWheel {
                delta: (0.0, wheel(*delta, dpr)),
                position: gui_point(c, dpr, height),
                modifiers,
                handled: false,
            }),
            _ => return false,
        };
        self.gui_events.extend(e);
        self.request_redraw();
        true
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
        let line_colors: Vec<[f32; 3]> = (0..self.files.len())
            .map(|i| self.tint(i).unwrap_or_else(|| self.theme.tint(i)))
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
        let tint = self.picker.and_then(|i| self.tint(i));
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
            .filter_map(|&i| file_normals(i, &self.clouds, &self.normals))
            .collect();
        let normal_lines = normal_lines(&mut self.normal_lines, &files, gl, &screen, self.ortho);
        if !files.is_empty() && !self.normal_lines.complete() {
            gl.window.request_redraw();
        }
        let (visible, legend, help) = (gl.scene.visible(), self.legend, self.help);
        let state = status_line(
            self.ortho,
            self.fov,
            self.display.size_step,
            self.orbit_point,
            gl.scene.grid_size(&gl.cam),
        );
        let ms = gl.start.elapsed().as_secs_f64() * 1000.0;
        let (hover, over) = (row(&self.rows, self.cursor), row(&self.panel_rows, self.cursor));
        let (rows, swatches) = (&mut self.rows, &mut self.swatches);
        let (panel_rows, panel_rect) = (&mut self.panel_rows, &mut self.panel_rect);
        let mut events = mem::take(&mut self.gui_events);
        let (open, mut color) = (self.picker, tint);
        let mut shown = None;
        gl.gui.update(&mut events, ms, vp, dpr, |ui| {
            (*rows, *swatches) = overlay(ui, &self.files, visible, &looks, hover, legend, help);
            hint(ui, &self.files, help, &state);
            if let (Some(i), Some(c)) = (open, color.as_mut()) {
                shown = picker(ui, rows, i, c);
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
        self.picker = self.picker.filter(|_| shown.is_some());
        self.picker_rect = shown.map(|(r, _)| r);
        if let (Some(i), Some((_, true)), Some(c)) = (self.picker, shown, color) {
            // the scene was drawn before the picker: again, with the new color
            self.picked(i, c);
            self.request_redraw();
        }
        if let Some(p) = picked {
            self.pick_surface(p);
            self.request_redraw();
        }
        if let Some((pixels, width, height)) = shot {
            self.save_shot(&pixels, width, height);
            self.request_redraw();
        }
        if let Some(at) = center {
            self.double_clicked(at);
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
            Loaded::Part { i, ready, .. } => self.part(event_loop, i, *ready),
            Loaded::Done { i, result, .. } => self.done(event_loop, i, result),
            Loaded::Scheme(scheme) if self.follow => self.set_theme(theme_of(Some(scheme))),
            // a forced theme stays
            Loaded::Scheme(_) => {}
        }
    }

    // run_app_on_demand returns with the loop alive: the window must go now
    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        self.gl = None;
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _window_id: WindowId, event: WindowEvent) {
        if self.picker_mouse(&event) {
            return;
        }
        let Some(gl) = self.gl.as_mut() else { return };
        let dpr = scale(&gl.window);
        let mut events = vec![];
        #[expect(clippy::wildcard_enum_match_arm, reason = "winit has dozens of events; these are ours")]
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(_) => gl.window.resize_surface(&gl.surface, &gl.ctx),
            WindowEvent::ModifiersChanged(m) => {
                let m = m.state();
                self.mods = Modifiers {
                    alt: m.alt_key(),
                    ctrl: m.control_key(),
                    shift: m.shift_key(),
                    command: m.control_key(),
                };
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let (b, pressed) = (mouse_button(button), state == ElementState::Pressed);
                // on a pick's row, left copies it, right takes it off
                if let Some(n) = row(&self.panel_rows, self.cursor).filter(|_| pressed) {
                    self.panel_click(b, n);
                    return self.request_redraw();
                }
                // on a legend row, left turns its file off or on, or on its
                // swatch opens its color picker; right brings it back to the
                // all-files settings; none moves the view
                if let Some(c) = click(&self.rows, &self.swatches, self.cursor).filter(|_| pressed) {
                    match (b, c) {
                        (Some(MouseButton::Left), Click::Swatch(i)) => self.picker = Some(i),
                        (Some(MouseButton::Left), Click::Row(i)) => self.toggle(i),
                        (Some(MouseButton::Right), Click::Swatch(i) | Click::Row(i)) => reset(&mut self.overrides, i),
                        _ => {}
                    }
                    self.button = None;
                    return self.request_redraw();
                }
                self.button = b.filter(|_| pressed);
                self.scene_click(b, pressed, dpr);
                // a button moves nothing by itself: the cursor's motion does
                return self.request_redraw();
            }
            WindowEvent::CursorMoved { position, .. } => {
                let p = position.to_logical::<f32>(f64::from(dpr));
                if let (Some((x, y)), Some(b)) = (self.cursor, self.button) {
                    // a pan takes the target off the double-clicked point
                    self.orbit_point &= !pans(b, self.mods.shift);
                    let at = position.cast::<f32>();
                    events.push(Event::MouseMotion {
                        button: Some(b),
                        delta: (p.x - x, p.y - y),
                        position: PhysicalPoint { x: at.x, y: at.y },
                        modifiers: self.mods,
                        handled: false,
                    });
                }
                let on_row = |c| (row(&self.rows, c), row(&self.panel_rows, c));
                let was = on_row(self.cursor);
                self.cursor = Some((p.x, p.y));
                // the row under the cursor is highlighted: the one the wheel and clicks act on
                let now = on_row(self.cursor);
                if now != was {
                    gl.window.set_cursor(if now == (None, None) {
                        CursorIcon::Default
                    } else {
                        CursorIcon::Pointer
                    });
                    gl.window.request_redraw();
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let y = wheel(delta, dpr);
                // the wheel on the picks panel scrolls it, a row a step
                if row(&self.panel_rows, self.cursor).is_some() {
                    self.panel_top = pick::scroll(self.picks.len(), self.panel_top, PANEL_ROWS, y > 0.0);
                    return self.request_redraw();
                }
                // Alt + wheel sizes the points, and so does the wheel on a legend
                // row, that file's: not the view
                // (`target()`, spelled out: `gl` holds `self` for the view below)
                if self.mods.alt || (self.legend && row(&self.rows, self.cursor).is_some()) {
                    self.wheel_size(y);
                    return self.request_redraw();
                }
                // Shift + wheel: the field of view, up narrows it as a zoom in
                if self.mods.shift {
                    let fov = wheel_fov(self.fov, &mut self.fov_wheel, -wheel_either(delta, dpr));
                    self.set_fov(fov);
                    return self.request_redraw();
                }
                events.push(Event::MouseWheel {
                    delta: (0.0, y),
                    position: PhysicalPoint { x: 0.0, y: 0.0 },
                    modifiers: self.mods,
                    handled: false,
                });
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                if self.key(event_loop, &event.logical_key.clone()) {
                    self.request_redraw();
                }
                return;
            }
            WindowEvent::RedrawRequested => return self.redraw(event_loop),
            _ => return,
        }
        self.moved |= !events.is_empty();
        let r = gl.scene.radius();
        navigate(&mut gl.cam, &mut events, dpr, r * ZOOM_MIN, r * ZOOM_MAX, self.up);
        gl.window.request_redraw();
    }
}

// }}}

// ========================================== Display ========================================== {{{

/// The window's theme: the one forced, else the desktop's `scheme`.
fn resolve(forced: Option<&'static Theme>, scheme: Option<u32>) -> &'static Theme {
    forced.unwrap_or_else(|| theme_of(scheme))
}

/// Each shown file's base tint from `theme`; a color picked is an override,
/// left alone.
fn retint(files: &mut [File], theme: &Theme) {
    for (i, f) in files.iter_mut().enumerate() {
        if let State::Shown { tint, .. } = &mut f.state {
            *tint = theme.tint(i);
        }
    }
}

/// File `i`'s tint, its own or its base one, once it's shown.
fn file_tint(files: &[File], overrides: &[Overrides], i: usize) -> Option<[f32; 3]> {
    let State::Shown { tint, .. } = &files.get(i)?.state else {
        return None;
    };
    Some(overrides.get(i)?.tint.unwrap_or(*tint))
}

/// What each file can show, None while it isn't (loading, failed).
fn caps(files: &[File]) -> Vec<Option<&Caps>> {
    files
        .iter()
        .map(|f| match &f.state {
            State::Shown { caps, .. } => Some(caps),
            State::Loading | State::Failed => None,
        })
        .collect()
}

/// Each file's style, in file order (None while it isn't shown): its
/// settings over `all`, its tint `theme.tint(i)`, sizes times `dpr`.
fn file_styles(all: &Display, overrides: &[Overrides], caps: &[Option<&Caps>], theme: &Theme, dpr: f32) -> Vec<Option<Style>> {
    (caps.iter().zip(overrides).enumerate())
        .map(|(i, (c, o))| {
            let c = (*c)?;
            let s = settings(all, o, c, theme.tint(i));
            Some(Style {
                size: s.size * dpr,
                shade: shade(&s.color, &c.fields),
                tint: s.tint,
                wire: s.wire,
                flat: s.flat,
                cull: s.cull,
                ..Style::default()
            })
        })
        .collect()
}

/// The style of a layer no shown file owns (a STEP file that failed after
/// some solids were in): the all-files settings, its own colors.
fn base_style(all: &Display, dpr: f32) -> Style {
    Style {
        size: point_size(all.size_step) * dpr,
        wire: all.wire,
        flat: all.flat,
        cull: all.cull,
        ..Style::default()
    }
}

/// Each of the scene's `layers` styles: a shown file's own on its layer,
/// `base` on any other. `files` is each file's layer and style, if shown.
fn layer_styles(layers: usize, base: Style, files: impl Iterator<Item = (Option<usize>, Option<Style>)>) -> Vec<Style> {
    let mut styles = vec![base; layers];
    for (layer, s) in files {
        if let (Some(slot), Some(s)) = (layer.and_then(|l| styles.get_mut(l)), s) {
            *slot = s;
        }
    }
    styles
}

/// W, S, B: a switch flipped, the `own` file's from what it shows (its
/// value or `all`'s), else `all`, its overrides kept.
fn flip(all: &mut bool, own: Option<&mut Option<bool>>) {
    match own {
        Some(o) => *o = Some(!o.unwrap_or(*all)),
        None => *all = !*all,
    }
}

/// C: the `target` file's next color mode among its own, from the one it
/// shows (auto when the mode it's given is one it lacks); without a target,
/// all files' next mode among any file's, overrides kept. A step that
/// changes no file's colors (RGB right after auto, when auto is RGB) is
/// skipped, so every press shows; auto never is, so C always comes back to
/// the startup look. A file not shown yet has no modes:
/// nothing changes.
fn cycle(all: &mut Display, overrides: &mut [Overrides], caps: &[Option<&Caps>], target: Option<usize>) {
    // the colors every shown file gets: what a step must change
    let colors = |all: &Display, overrides: &[Overrides]| -> Vec<ColorMode> {
        (caps.iter().zip(overrides))
            .filter_map(|(c, o)| Some(settings(all, o, (*c)?, [0.0; 3]).color))
            .collect()
    };
    let before = colors(all, overrides);
    let Some(i) = target else {
        let among = union_modes(caps.iter().flatten().copied());
        for _ in 0..among.len() {
            all.color = next(&all.color, &among);
            if all.color == ColorMode::Auto || colors(all, overrides) != before {
                break;
            }
        }
        return;
    };
    let Some(Some(c)) = caps.get(i) else { return };
    let among = modes(c);
    let Some(o) = overrides.get(i) else { return };
    let wanted = o.color.as_ref().unwrap_or(&all.color);
    let mut m = if among.contains(wanted) { wanted.clone() } else { ColorMode::Auto };
    for _ in 0..among.len() {
        m = next(&m, &among);
        if let Some(o) = overrides.get_mut(i) {
            o.color = Some(m.clone());
        }
        if m == ColorMode::Auto || colors(all, overrides) != before {
            break;
        }
    }
}

/// The point size a file's legend row says, logical px: the file's as
/// drawn, when it isn't all files' drawn size.
fn legend_size(all: &Display, s: &Settings) -> Option<f32> {
    // the same step is the very same size, bit for bit
    (s.size.to_bits() != point_size(all.size_step).to_bits()).then_some(s.size)
}

/// The mode a file's legend row names, `shown` the one it's drawn in: the
/// one it wants when that isn't auto and it has it; auto when C left the
/// file there while all files are on another mode, which it then won't follow.
fn legend_mode(all: &Display, o: &Overrides, shown: &ColorMode) -> Option<ColorMode> {
    if o.color == Some(ColorMode::Auto) && all.color != ColorMode::Auto {
        return Some(ColorMode::Auto);
    }
    let wanted = o.color.as_ref().unwrap_or(&all.color);
    (*wanted != ColorMode::Auto && shown == wanted).then(|| shown.clone())
}

/// The point size `by` steps bigger (+ and -, Alt + wheel, the wheel on a
/// legend row), within `STEP_MIN..=STEP_MAX`: the `target` file's, from the
/// size it's drawn at, kept as steps from all files'; or all files', each
/// file's steps from theirs kept.
fn resize(all: &mut Display, overrides: &mut [Overrides], target: Option<usize>, by: i32) {
    let within = |k: i32| k.clamp(STEP_MIN, STEP_MAX);
    match target.and_then(|i| overrides.get_mut(i)) {
        Some(o) => {
            let drawn = within(all.size_step.saturating_add(o.size_offset.unwrap_or(0)));
            o.size_offset = Some(within(drawn.saturating_add(by)) - all.size_step);
        }
        None => all.size_step = within(all.size_step.saturating_add(by)),
    }
}

/// The field of view after a wheel turn of `delta` wheel units, `pending`
/// the turn left short of a notch: a whole step a notch; short of one,
/// `fov` as it is, even off the 5° grid (a pasted view).
fn wheel_fov(fov: f32, pending: &mut f32, delta: f32) -> f32 {
    match notches(pending, delta) {
        0 => fov,
        steps => step_fov(fov, steps),
    }
}

/// The point size's whole steps for a wheel turn of `delta` on `target`
/// (a legend row's file, or None for all files), `pending` the turn left
/// short of a notch and the target it was on: another target starts over.
fn size_notches(pending: &mut (Option<usize>, f32), target: Option<usize>, delta: f32) -> i32 {
    if pending.0 != target {
        *pending = (target, 0.0);
    }
    notches(&mut pending.1, delta)
}

/// The whole notches in `pending` and a turn of `delta` wheel units, the
/// rest kept in `pending` for the next turn; a turn the other way starts
/// over, so a touchpad never stalls nor jumps. A turn that isn't a number
/// is no turn, and leaves nothing behind.
fn notches(pending: &mut f32, delta: f32) -> i32 {
    if !pending.is_finite() {
        *pending = 0.0;
    }
    let turn = delta / WHEEL_NOTCH;
    if !turn.is_finite() {
        return 0;
    }
    if *pending * turn < 0.0 {
        *pending = 0.0;
    }
    *pending += turn;
    let whole = pending.trunc();
    *pending -= whole;
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "a finite wheel turn's notches, far below i32's range"
    )]
    let whole = whole as i32;
    whole
}

/// A right click on file `i`'s legend row: back to the all-files settings.
fn reset(overrides: &mut [Overrides], i: usize) {
    if let Some(o) = overrides.get_mut(i) {
        *o = Overrides::default();
    }
}

// }}}

// ========================================== Helpers ========================================== {{{

/// A Shift click from the mouse buttons' events: the button and where it
/// was kept in `press` when pressed; on release, where it ended, if Shift is
/// still down, it's the same button and it moved too little to be a drag (a
/// Shift drag pans). Only left and right count.
fn shift_click(
    press: &mut Option<(MouseButton, (f32, f32))>,
    cursor: Option<(f32, f32)>,
    shift: bool,
    b: Option<MouseButton>,
    pressed: bool,
) -> Option<(MouseButton, (f32, f32))> {
    if pressed {
        // every press starts over: one without Shift leaves nothing behind
        *press = b
            .zip(cursor)
            .filter(|(b, _)| shift && matches!(b, MouseButton::Left | MouseButton::Right));
        return None;
    }
    let (down, from) = press.take()?;
    let to = cursor?;
    (shift && b == Some(down) && pick::is_click(from, to)).then_some((down, to))
}

/// A plain left click from the buttons' events, as `shift_click` without
/// Shift: where it ended, if it moved too little to be a drag (a drag
/// orbits).
fn left_click(
    press: &mut Option<(f32, f32)>,
    cursor: Option<(f32, f32)>,
    shift: bool,
    b: Option<MouseButton>,
    pressed: bool,
) -> Option<(f32, f32)> {
    let left = !shift && b == Some(MouseButton::Left);
    if pressed {
        *press = cursor.filter(|_| left);
        return None;
    }
    let from = press.take()?;
    let to = cursor?;
    (left && pick::is_click(from, to)).then_some(to)
}

/// A key as `App::key` matches it: a character in lower case, a named key
/// we use by its name; None for any other.
fn key_name(key: &Key) -> Option<String> {
    #[expect(clippy::wildcard_enum_match_arm, reason = "the keys we use; every other one does nothing")]
    let name = match key {
        Key::Character(c) => return Some(c.to_lowercase()),
        Key::Named(NamedKey::Escape) => "escape",
        Key::Named(NamedKey::Delete) => "delete",
        Key::Named(NamedKey::Enter) => "enter",
        Key::Named(NamedKey::F1) => "f1",
        Key::Named(NamedKey::F11) => "f11",
        Key::Named(NamedKey::F12) => "f12",
        _ => return None,
    };
    Some(name.to_owned())
}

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

/// Esc: closes the color picker if it's open (true); else it quits.
fn close_picker(picker: &mut Option<usize>) -> bool {
    picker.take().is_some()
}

/// A point in logical pixels from the top, as the cursor is, where three-d's
/// egui reads it: physical pixels from the bottom of a window `height`
/// physical pixels high.
fn gui_point((x, y): (f32, f32), dpr: f32, height: f32) -> PhysicalPoint {
    PhysicalPoint {
        x: x * dpr,
        y: height - y * dpr,
    }
}

/// A wheel turn in three-d's wheel units, up positive.
fn wheel(delta: MouseScrollDelta, dpr: f32) -> f32 {
    wheel_xy(delta, dpr).1
}

/// The wheel's larger axis, in the same units: with Shift held macOS and
/// some mice send the vertical wheel as horizontal.
fn wheel_either(delta: MouseScrollDelta, dpr: f32) -> f32 {
    let (x, y) = wheel_xy(delta, dpr);
    if x.abs() > y.abs() { x } else { y }
}

fn wheel_xy(delta: MouseScrollDelta, dpr: f32) -> (f32, f32) {
    match delta {
        MouseScrollDelta::LineDelta(x, y) => (x * WHEEL_NOTCH, y * WHEEL_NOTCH),
        MouseScrollDelta::PixelDelta(d) => {
            let d = d.to_logical::<f32>(f64::from(dpr));
            (d.x * WHEEL_PIXEL, d.y * WHEEL_PIXEL)
        }
    }
}

/// The buttons that move the view, click legend rows and pick.
fn mouse_button(b: WinitButton) -> Option<MouseButton> {
    #[expect(clippy::wildcard_enum_match_arm, reason = "the three buttons that move the view")]
    match b {
        WinitButton::Left => Some(MouseButton::Left),
        WinitButton::Right => Some(MouseButton::Right),
        WinitButton::Middle => Some(MouseButton::Middle),
        _ => None,
    }
}

/// File `i`'s normals for N: its points (a cloud's, kept for picking; a
/// mesh's vertices) and their normals.
fn file_normals<'a>(i: usize, clouds: &'a [Option<Cloud>], normals: &'a [VertexNormals]) -> Option<FileNormals<'a>> {
    let (vertices, normals) = normals.get(i)?;
    let points = clouds.get(i).and_then(Option::as_ref).map_or(vertices, |c| &c.points);
    Some((i, points.as_slice(), normals.as_slice()))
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

/// The scene's layer of the i-th file, once shown: files come in as they're read.
fn layer(files: &[File], i: usize) -> Option<usize> {
    match files.get(i)?.state {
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
    use crate::{DARK, LIGHT, Shade, display::POINT_STEP, viewer::camera::FOV_STEP};
    use three_d::AxisAlignedBoundingBox;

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
    fn esc_closes_the_picker_before_it_quits() {
        let mut picker = Some(1);
        assert!(close_picker(&mut picker), "the first Esc closes the picker");
        assert_eq!(picker, None);
        assert!(!close_picker(&mut picker), "the next one quits");
    }

    // egui reads three-d's points from the bottom, in physical pixels
    #[test]
    fn gui_points_land_on_the_cursor() {
        let (dpr, height) = (2.0, 600.0);
        let p = gui_point((30.0, 40.0), dpr, height);
        assert_eq!((p.x / dpr, (height - p.y) / dpr), (30.0, 40.0));
    }

    #[test]
    fn shift_click_not_drag() {
        let (mut press, l) = (None, Some(MouseButton::Left));
        assert_eq!(shift_click(&mut press, Some((10.0, 10.0)), true, l, true), None);
        assert_eq!(
            shift_click(&mut press, Some((11.0, 12.0)), true, l, false),
            Some((MouseButton::Left, (11.0, 12.0)))
        );
        // a drag pans, and without Shift (or with the middle button) nothing picks
        shift_click(&mut press, Some((10.0, 10.0)), true, l, true);
        assert_eq!(shift_click(&mut press, Some((40.0, 10.0)), true, l, false), None);
        shift_click(&mut press, Some((10.0, 10.0)), false, l, true);
        assert_eq!(shift_click(&mut press, Some((10.0, 10.0)), false, l, false), None);
        let m = Some(MouseButton::Middle);
        shift_click(&mut press, Some((10.0, 10.0)), true, m, true);
        assert_eq!(shift_click(&mut press, Some((10.0, 10.0)), true, m, false), None);
    }

    #[test]
    fn left_click_not_drag() {
        let (mut press, l, r) = (None, Some(MouseButton::Left), Some(MouseButton::Right));
        assert_eq!(left_click(&mut press, Some((10.0, 10.0)), false, l, true), None);
        assert_eq!(left_click(&mut press, Some((11.0, 10.0)), false, l, false), Some((11.0, 10.0)));
        // a drag orbits; Shift picks; the right button pans
        left_click(&mut press, Some((10.0, 10.0)), false, l, true);
        assert_eq!(left_click(&mut press, Some((40.0, 10.0)), false, l, false), None);
        left_click(&mut press, Some((10.0, 10.0)), true, l, true);
        assert_eq!(left_click(&mut press, Some((10.0, 10.0)), true, l, false), None);
        left_click(&mut press, Some((10.0, 10.0)), false, r, true);
        assert_eq!(left_click(&mut press, Some((10.0, 10.0)), false, r, false), None);
    }

    #[test]
    fn shift_click_needs_shift_on_the_same_button_throughout() {
        let (mut press, l, r) = (None, Some(MouseButton::Left), Some(MouseButton::Right));
        // pressed without Shift, released with it: no pick
        shift_click(&mut press, Some((10.0, 10.0)), true, l, true);
        shift_click(&mut press, Some((10.0, 10.0)), false, l, false);
        shift_click(&mut press, Some((50.0, 50.0)), false, l, true);
        assert_eq!(shift_click(&mut press, Some((10.0, 10.0)), true, l, false), None);
        // Shift + left pressed, right released: neither picks nor removes
        shift_click(&mut press, Some((10.0, 10.0)), true, l, true);
        assert_eq!(shift_click(&mut press, Some((10.0, 10.0)), true, r, false), None);
    }

    fn tinted(fields: &[&str]) -> Caps {
        Caps {
            mesh: false,
            rgb: false,
            normals: false,
            fields: fields.iter().map(|s| (*s).to_owned()).collect(),
            auto: ColorMode::Tint,
        }
    }

    #[test]
    fn forced_theme_wins() {
        assert_eq!(resolve(Some(&LIGHT), Some(1)).name, LIGHT.name);
        assert_eq!(resolve(None, Some(1)).name, DARK.name);
        assert_eq!(resolve(None, None).name, LIGHT.name);
    }

    // a switch while a file has a picked color: it keeps it, the rest follow
    #[test]
    fn switch_keeps_picked_colors() {
        let shown = |i| File {
            name: format!("f{i}"),
            state: State::Shown {
                layer: i,
                caps: tinted(&[]),
                tint: LIGHT.tint(i),
                count: 1,
                unit: "points",
                bb: AxisAlignedBoundingBox::EMPTY,
                loading: false,
                skipped: 0,
            },
        };
        let mut files = vec![shown(0), shown(1)];
        let picked = [0.1, 0.2, 0.3];
        let mut o = vec![Overrides::default(), Overrides::default()];
        o[0].tint = Some(picked);
        o[0].color = Some(ColorMode::Tint);
        retint(&mut files, &DARK);
        assert_eq!(file_tint(&files, &o, 0), Some(picked));
        assert_eq!(file_tint(&files, &o, 1), Some(DARK.tint(1)));
        assert_ne!(DARK.tint(1), LIGHT.tint(1), "the themes' tints differ");
        let styles = file_styles(&Display::default(), &o, &caps(&files), &DARK, 1.0);
        let drawn: Vec<[f32; 3]> = styles.iter().map(|s| s.unwrap().tint).collect();
        assert_eq!(drawn, [picked, DARK.tint(1)]);
    }

    #[test]
    fn display_for_many_files() {
        let caps: Vec<Caps> = iter::repeat_with(|| tinted(&[])).take(12).collect();
        let caps: Vec<Option<&Caps>> = caps.iter().map(Some).collect();
        let (mut all, mut o) = (Display::default(), vec![]);
        o.resize_with(12, Overrides::default);
        let before = file_styles(&all, &o, &caps, &LIGHT, 1.0);
        let tints: Vec<[f32; 3]> = before.iter().map(|s| s.unwrap().tint).collect();
        assert!(tints.iter().enumerate().all(|(i, t)| !tints[..i].contains(t)), "{tints:?}");
        assert!(before.iter().all(|s| s.unwrap().shade == Shade::Tint));
        cycle(&mut all, &mut o, &caps, Some(10));
        let after = file_styles(&all, &o, &caps, &LIGHT, 1.0);
        for (i, (b, a)) in before.iter().zip(&after).enumerate() {
            assert_eq!(i == 10, b != a, "file {i}");
        }
        // C on all files clears no override: file 10 keeps its own mode
        let ten = o[10].color.clone();
        cycle(&mut all, &mut o, &caps, None);
        // and skips tint, which every other file shows already
        assert_eq!((o[10].color.clone(), all.color.clone()), (ten, ColorMode::Axis(0)));
    }

    #[test]
    fn right_click_resets_every_override() {
        let caps = [tinted(&["intensity"])];
        let caps: Vec<Option<&Caps>> = caps.iter().map(Some).collect();
        let all = Display::default();
        let clean = file_styles(&all, &[Overrides::default()], &caps, &LIGHT, 1.0);
        let mut o = vec![Overrides {
            size_offset: Some(7),
            color: Some(ColorMode::Field("intensity".into())),
            tint: Some([0.1, 0.2, 0.3]),
            ..Overrides::default()
        }];
        assert_ne!(file_styles(&all, &o, &caps, &LIGHT, 1.0), clean);
        reset(&mut o, 0);
        assert_eq!(file_styles(&all, &o, &caps, &LIGHT, 1.0), clean);
    }

    #[test]
    fn size_on_the_target_from_the_all_files_value() {
        let (mut all, mut o) = (Display::default(), vec![Overrides::default(), Overrides::default()]);
        resize(&mut all, &mut o, Some(1), 1);
        assert_eq!((all.size_step, o[0].size_offset, o[1].size_offset), (0, None, Some(1)));
        for _ in 0..40 {
            resize(&mut all, &mut o, None, 1);
        }
        assert_eq!((all.size_step, o[1].size_offset), (STEP_MAX, Some(1)));
        for _ in 0..40 {
            resize(&mut all, &mut o, Some(1), -1);
        }
        assert_eq!(o[1].size_offset, Some(STEP_MIN - STEP_MAX));
    }

    // + then - is the very size it started from; a file sized down to the
    // bottom and back up is the others' size again, and its row says no ×
    #[test]
    fn sizes_come_back_exactly() {
        let caps = [tinted(&[])];
        let caps: Vec<Option<&Caps>> = caps.iter().map(Some).collect();
        let (mut all, mut o) = (Display::default(), vec![Overrides::default()]);
        let size = |all: &Display, o: &[Overrides]| file_styles(all, o, &caps, &LIGHT, 1.0)[0].unwrap().size;
        let start = size(&all, &o);
        resize(&mut all, &mut o, None, 1);
        resize(&mut all, &mut o, None, -1);
        assert_eq!(size(&all, &o), start);
        for _ in 0..40 {
            resize(&mut all, &mut o, Some(0), -1);
        }
        for _ in 0..-STEP_MIN {
            resize(&mut all, &mut o, Some(0), 1);
        }
        assert_eq!(size(&all, &o) / point_size(all.size_step), 1.0);
    }

    // the legend says a file's own size in px, as drawn, and only when it
    // isn't all files' drawn size
    #[test]
    fn legend_says_a_files_own_size_in_px() {
        let caps = tinted(&[]);
        let (mut all, mut o) = (
            Display {
                size_step: 1,
                ..Display::default()
            },
            vec![Overrides::default()],
        );
        let said = |all: &Display, o: &[Overrides]| legend_size(all, &settings(all, &o[0], &caps, [0.0; 3]));
        assert_eq!(said(&all, &o), None);
        for _ in 0..40 {
            resize(&mut all, &mut o, Some(0), -1);
        }
        assert_eq!(said(&all, &o), Some(point_size(STEP_MIN)));
        // all files down to the bound too: the same size, nothing to say
        for _ in 0..40 {
            resize(&mut all, &mut o, None, -1);
        }
        assert_eq!(said(&all, &o), None);
    }

    // a file's own size is steps from all files': it follows them, and at
    // the top, where the bound eats its steps, is drawn at all files' size
    #[test]
    fn a_files_size_follows_all_files() {
        let caps = [tinted(&[])];
        let caps: Vec<Option<&Caps>> = caps.iter().map(Some).collect();
        let (mut all, mut o) = (Display::default(), vec![Overrides::default()]);
        let ratio = |all: &Display, o: &[Overrides]| file_styles(all, o, &caps, &LIGHT, 1.0)[0].unwrap().size / point_size(all.size_step);
        resize(&mut all, &mut o, Some(0), 2);
        for _ in 0..3 {
            resize(&mut all, &mut o, None, 1);
        }
        assert_eq!(ratio(&all, &o), point_size(5) / point_size(3));
        assert!((ratio(&all, &o) - POINT_STEP.powi(2)).abs() < 1e-5);
        for _ in 0..40 {
            resize(&mut all, &mut o, None, 1);
        }
        assert_eq!(ratio(&all, &o), 1.0, "at the top both are drawn at the bound");
        // - on the row from what it shows, + back: the others' size exactly
        resize(&mut all, &mut o, Some(0), -1);
        assert_eq!(ratio(&all, &o), point_size(STEP_MAX - 1) / point_size(STEP_MAX));
        resize(&mut all, &mut o, Some(0), 1);
        assert_eq!(ratio(&all, &o), 1.0);
    }

    // a touchpad's small turns add up to whole steps, a notch at a time
    #[test]
    fn wheel_steps_on_whole_notches() {
        let mut pending = 0.0;
        let steps: Vec<i32> = iter::repeat_n(WHEEL_NOTCH / 4.0, 8).map(|d| notches(&mut pending, d)).collect();
        assert_eq!(steps, [0, 0, 0, 1, 0, 0, 0, 1]);
        assert_eq!(notches(&mut pending, WHEEL_NOTCH * 3.0), 3);
        // a turn back starts from nothing: no step owed either way
        notches(&mut pending, WHEEL_NOTCH * 0.75);
        assert_eq!(notches(&mut pending, -WHEEL_NOTCH * 0.5), 0);
        assert_eq!(notches(&mut pending, -WHEEL_NOTCH * 0.5), -1);
        // a turn that isn't a number counts for nothing, and spoils nothing
        notches(&mut pending, WHEEL_NOTCH * 0.5);
        for odd in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(notches(&mut pending, odd), 0);
        }
        assert_eq!(notches(&mut pending, WHEEL_NOTCH * 0.5), 1);
        let mut spoilt = f32::NAN;
        assert_eq!(notches(&mut spoilt, WHEEL_NOTCH), 1);
        assert_eq!(spoilt, 0.0);
    }

    // Shift + wheel: a notch is a whole step of the field of view, a
    // touchpad's small turns adding up to one
    #[test]
    #[expect(clippy::float_cmp_const, reason = "a step must land on the grid exactly")]
    fn fov_wheel_in_whole_steps() {
        let (mut fov, mut pending) = (FOV, 0.0);
        let mut turn = |fov: f32, d: f32| wheel_fov(fov, &mut pending, d);
        fov = turn(fov, WHEEL_NOTCH);
        fov = turn(fov, -WHEEL_NOTCH);
        assert_eq!(fov, FOV);
        for _ in 0..3 {
            fov = turn(fov, WHEEL_NOTCH / 3.0 + 0.01);
        }
        assert_eq!(fov, FOV + FOV_STEP);
        fov = turn(fov, f32::NAN);
        assert_eq!(fov, FOV + FOV_STEP);
        // a pasted view off the grid stays as it is until a whole notch
        let mut pending = 0.0;
        assert_eq!(wheel_fov(46.3, &mut pending, WHEEL_NOTCH / 3.0), 46.3);
        assert_eq!(wheel_fov(46.3, &mut pending, f32::NAN), 46.3);
        assert_eq!(wheel_fov(46.3, &mut pending, WHEEL_NOTCH), 50.0);
    }

    // a turn short of a notch on one row isn't owed to another, nor to all files
    #[test]
    fn wheel_leftover_stays_with_its_target() {
        let mut pending = (None, 0.0);
        assert_eq!(size_notches(&mut pending, Some(1), WHEEL_NOTCH * 0.75), 0);
        assert_eq!(size_notches(&mut pending, Some(2), WHEEL_NOTCH * 0.5), 0);
        assert_eq!(size_notches(&mut pending, None, WHEEL_NOTCH * 0.5), 0);
        assert_eq!(size_notches(&mut pending, None, WHEEL_NOTCH * 0.5), 1);
    }

    #[test]
    fn c_on_a_file_starts_from_what_it_shows() {
        let caps = [tinted(&[])];
        let caps: Vec<Option<&Caps>> = caps.iter().map(Some).collect();
        // all files on a field this file lacks: it shows auto (its tint), so
        // C goes on from auto, past tint, which looks the same
        let mut all = Display {
            color: ColorMode::Field("intensity".into()),
            ..Display::default()
        };
        let mut o = vec![Overrides::default()];
        cycle(&mut all, &mut o, &caps, Some(0));
        assert_eq!(o[0].color, Some(ColorMode::Axis(0)));
        // around, back to auto
        for _ in 0..3 {
            cycle(&mut all, &mut o, &caps, Some(0));
        }
        assert_eq!(o[0].color, Some(ColorMode::Auto));
        // a file still loading has no modes: C on it does nothing
        cycle(&mut all, &mut o, &[None], Some(0));
        assert_eq!(o[0].color, Some(ColorMode::Auto));
    }

    // a file C left on auto, while all files are on another mode: its row
    // says auto, why C on all files passes it by
    #[test]
    fn legend_names_a_files_own_auto() {
        let all = Display {
            color: ColorMode::Axis(2),
            ..Display::default()
        };
        let own = Overrides {
            color: Some(ColorMode::Auto),
            ..Overrides::default()
        };
        assert_eq!(legend_mode(&all, &own, &ColorMode::Tint), Some(ColorMode::Auto));
        // without its own, on the all-files mode it lacks: nothing
        assert_eq!(legend_mode(&all, &Overrides::default(), &ColorMode::Tint), None);
        // all files on auto too: the file's auto is no news
        assert_eq!(legend_mode(&Display::default(), &own, &ColorMode::Tint), None);
    }

    // a file whose auto is the height ramp: C stops on auto, and on Z,
    // whose scale is another look
    #[test]
    fn c_always_comes_back_to_auto() {
        let z = Caps {
            auto: ColorMode::Height,
            ..tinted(&[])
        };
        let caps = [Some(&z)];
        let presses = modes(&z).len();
        let (mut all, mut o) = (Display::default(), vec![Overrides::default()]);
        let seen: Vec<ColorMode> = iter::repeat_with(|| {
            cycle(&mut all, &mut o, &caps, None);
            all.color.clone()
        })
        .take(presses)
        .collect();
        assert!(
            seen.contains(&ColorMode::Auto) && seen.contains(&ColorMode::Axis(2)),
            "all files: {seen:?}"
        );
        let seen: Vec<ColorMode> = iter::repeat_with(|| {
            cycle(&mut all, &mut o, &caps, Some(0));
            o[0].color.clone().unwrap()
        })
        .take(presses)
        .collect();
        assert!(
            seen.contains(&ColorMode::Auto) && seen.contains(&ColorMode::Axis(2)),
            "one file: {seen:?}"
        );
    }

    #[test]
    fn flip_on_the_target_from_what_it_shows() {
        let (mut all, mut own) = (true, None);
        flip(&mut all, Some(&mut own));
        assert_eq!((all, own), (true, Some(false)));
        // all files: the override stays
        flip(&mut all, None);
        flip(&mut all, None);
        flip(&mut all, None);
        assert_eq!((all, own), (false, Some(false)));
        flip(&mut all, Some(&mut own));
        assert_eq!(own, Some(true));
    }

    // a layer whose file failed after some solids: still a style, the all-files one
    #[test]
    fn every_layer_has_a_style() {
        let all = Display {
            wire: true,
            size_step: 1,
            ..Display::default()
        };
        let own = Style {
            shade: Shade::Tint,
            ..Style::default()
        };
        let styles = layer_styles(2, base_style(&all, 2.0), [(None, None), (Some(1), Some(own))].into_iter());
        assert_eq!(styles.len(), 2);
        assert_eq!(
            (styles[0].wire, styles[0].size, styles[0].shade),
            (true, 2.0 * point_size(1), Shade::Rgb)
        );
        assert_eq!(styles[1], own);
    }

    #[test]
    fn field_shade_is_the_index_in_the_file() {
        let caps = [tinted(&["z_score", "intensity"])];
        let caps: Vec<Option<&Caps>> = caps.iter().map(Some).collect();
        let all = Display {
            color: ColorMode::Field("intensity".into()),
            size_step: 1,
            ..Display::default()
        };
        let s = file_styles(&all, &[Overrides::default()], &caps, &LIGHT, 2.0)[0].unwrap();
        assert_eq!((s.shade, s.size), (Shade::Field(1), 2.0 * point_size(1)));
    }
}

// }}}
