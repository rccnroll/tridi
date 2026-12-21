//! The event loop: the window opened with the first file read, the files
//! added as they come, the keys and the mouse.

// ========================================== Imports ========================================== {{{

use egui::Modifiers;
use std::{
    error::Error,
    fmt,
    io::Write,
    iter, mem,
    sync::{
        Arc, Once,
        atomic::{AtomicBool, Ordering},
    },
};
use tridi_render::{Input, Surface};
use winit::{
    application::ApplicationHandler,
    event::{ElementState, StartCause, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow},
    platform::run_on_demand::EventLoopExtRunOnDemand,
    window::{CursorIcon, Fullscreen, Window, WindowId},
};

use super::{
    Shown, ViewError, ViewResult, Viewer,
    action::{Action, Effects, Model, Panels, apply},
    document::{Document, Finished},
    frame::{self, Mirror, Reads, fit_window},
    input::{self, mouse_button, wheel, wheel_either},
    load::{Generation, Ready, Source, Upload, UserEvent, load_all},
    normals::NormalLines,
    services::Services,
    window::{self, scale, with_event_loop},
};
use crate::{
    LoadError, Theme,
    camera::{View, ViewAction, copied::parse_view},
    display::Display,
    file_id::FileId,
    model::{LoadResult, is_gltf, up_for},
    pick::{PickAction, Picks},
    scheme::{PORTAL_TIMEOUT, read, theme_of, watch},
};

// }}}

// ========================================= Constants ========================================= {{{

/// The desktop's `color-scheme` is watched from the first window that
/// follows it on, by one thread for the process's one event loop.
static WATCHING: Once = Once::new();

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
    // a file's tint is its id's, taken as it came in: the order they
    // finish in changes nothing
    let jobs: Vec<_> = (doc.entries().iter().zip(sources))
        .map(|(e, s)| (e.id, theme.tint(e.id.tint_index()), s))
        .collect();
    let generation = Generation::next();
    let mut app = App {
        generation,
        model: Model {
            panels: Panels {
                legend: doc.entries().len() > 1,
                ..Panels::default()
            },
            doc,
            picks: Picks::default(),
            view: View::new(up),
            display: Display::default(),
            theme,
        },
        input: input::Input::default(),
        normal_lines: NormalLines::default(),
        reads: Reads::default(),
        mirror: Mirror::opened(theme),
        follow: forced.is_none(),
        app_id,
        out,
        surface: None,
        err: None,
        failed: vec![],
        services: Services::default(),
    };
    let stop = Arc::new(AtomicBool::new(false));
    let ran = with_event_loop(|events| {
        if app.follow {
            WATCHING.call_once(|| {
                let proxy = events.create_proxy();
                watch(move |scheme| {
                    // the event loop is gone: nobody to switch
                    if proxy.send_event(UserEvent::Scheme(scheme)).is_err() {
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

/// Our own window (winit 0.30) instead of three-d's, which pins winit 0.28:
/// on GNOME, where winit draws the title bar itself, at scale 2 that one
/// sends a 45 px high buffer and the compositor kills the window. three-d
/// only gets the GL context (`tridi_render::Surface`).
struct App {
    /// the `show()` this window is: a loader event of another is dropped
    generation: Generation,
    /// the files and their picks, the view, the display settings, the
    /// panels and the theme: what an action changes
    model: Model,
    /// the keyboard's and the mouse's state, and what the last frame drew
    /// that a click can land on
    input: input::Input,
    /// N's lines on screen, kept while the view doesn't change
    normal_lines: NormalLines,
    /// what the next frame reads back: a double click's depth, a Shift
    /// click's surface, F12's pixels
    reads: Reads,
    /// what the scene and the panels were last told of the model
    mirror: Mirror,
    /// no theme forced: the desktop's is followed
    follow: bool,
    /// the Wayland `app_id` the dock groups the window by
    #[expect(clippy::struct_field_names, reason = "winit and the builder call it app_id")]
    app_id: String,
    /// stdout: the files turned off and on, the points picked and removed
    out: Box<dyn Write>,
    surface: Option<Surface>,
    /// what closed the window, if not the user
    err: Option<ViewError>,
    /// the files that failed, and why
    failed: Vec<(String, LoadError)>,
    /// the clipboard, and the note of the last copy, paste or screenshot
    services: Services,
}

impl App {
    /// A piece read: into the scene, the window opened if it's the first.
    fn part(&mut self, event_loop: &ActiveEventLoop, id: FileId, r: Ready) {
        let upload = self.model.doc.piece(id, r, self.model.theme);
        if let Err(e) = self.show(event_loop, id, upload) {
            self.err = Some(e);
            return event_loop.exit();
        }
        self.request_redraw();
    }

    /// A file all in: what it is told on stdout, or why it failed.
    fn done(&mut self, event_loop: &ActiveEventLoop, id: FileId, result: LoadResult<usize>) {
        match self.model.doc.finish(id, result) {
            Some(Finished::Shown(line)) => tell(&mut *self.out, format_args!("{line}")),
            Some(Finished::Failed(name, e)) => {
                warn!("{name}: {}", chain(&e));
                self.failed.push((name, e));
            }
            None => {}
        }
        if self.model.doc.all_in() && self.surface.is_none() {
            self.err = Some(ViewError::NothingOpened {
                failed: mem::take(&mut self.failed),
            });
            event_loop.exit();
        }
        self.request_redraw();
    }

    /// Puts a piece of the file `id` in the scene, in its layer if it has
    /// one already (a STEP file's next solid), the window opened, empty,
    /// for the first; the scene's bounds and, unless the user moved it, the
    /// view follow the document's, the piece's already in. A cloud goes up
    /// from the points the document keeps.
    fn show(&mut self, event_loop: &ActiveEventLoop, id: FileId, upload: Upload) -> ViewResult<()> {
        if self.surface.is_none() {
            let names: Vec<&str> = self.model.doc.entries().iter().map(|f| f.name.as_str()).collect();
            let surface = window::open(event_loop, &names, &self.app_id, self.model.theme, self.model.view.up())?;
            fit_window(&mut self.model.view, surface.window());
            self.mirror = Mirror::opened(self.model.theme);
            self.surface = Some(surface);
        }
        let bounds = self.model.doc.bounds();
        if let Some(surface) = self.surface.as_mut() {
            let input = match upload {
                Upload::Mesh(m) => Some(Input::Mesh(m)),
                Upload::Cloud { colors, fields } => {
                    let e = self.model.doc.get(id);
                    e.and_then(|e| e.points_in(colors, fields)).map(Input::Points)
                }
            };
            if let Some(input) = input {
                surface.scene_mut().add(id.layer(), input)?;
            }
            surface.scene_mut().set_bounds(bounds);
        }
        self.model.view.scene_grew(&bounds);
        Ok(())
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
            fullscreen,
            quit,
        } = apply(&mut self.model, a);
        for line in lines {
            tell(&mut *self.out, format_args!("{line}"));
        }
        self.reads.orbit_at = orbit_at.or(self.reads.orbit_at);
        self.reads.pick_at = pick_at.or(self.reads.pick_at);
        self.reads.shot |= screenshot;
        if let Some((text, done)) = clipboard {
            self.services.copy(text, done);
        }
        if paste {
            self.paste(event_loop);
        }
        if let Some(surface) = self.surface.as_ref().filter(|_| fullscreen) {
            toggle_fullscreen(surface.window());
        }
        if quit {
            event_loop.exit();
        }
        self.request_redraw();
    }

    /// Ctrl+V: the view the clipboard holds, as Ctrl+C wrote it; anything
    /// else leaves the view as it is and the note says so.
    fn paste(&mut self, event_loop: &ActiveEventLoop) {
        let Some(text) = self.services.paste() else { return };
        if self.surface.is_none() {
            return;
        }
        match parse_view(&text) {
            Some(v) => self.act(event_loop, Action::View(ViewAction::SetCamera(v))),
            None => self.services.note("not a view".to_owned()),
        }
    }

    /// The pointer for where the cursor is now, if it isn't `was` any more:
    /// a hand on a legend or pick row.
    fn set_icon(&self, was: CursorIcon) {
        let now = self.input.icon();
        if let Some(surface) = self.surface.as_ref().filter(|_| now != was) {
            surface.window().set_cursor(now);
        }
    }

    fn request_redraw(&self) {
        if let Some(surface) = &self.surface {
            surface.window().request_redraw();
        }
    }

    /// Draws the frame, then does what it read back: the picker's color,
    /// a surface pick, F12's file, a double click's orbit.
    fn redraw(&mut self, event_loop: &ActiveEventLoop) {
        let Some(surface) = self.surface.as_mut() else { return };
        self.mirror.mirror(surface, &self.model);
        // the note stays a while, then a timer redraws without it
        let note = self.services.current();
        if let Some((until, _)) = note {
            event_loop.set_control_flow(ControlFlow::WaitUntil(until));
        }
        let reads = mem::take(&mut self.reads);
        let note = note.map(|(_, s)| s);
        let drawn = match frame::redraw(surface, &mut self.model, &mut self.input, &mut self.normal_lines, note, reads) {
            Ok(d) => d,
            Err(e) => {
                self.err = Some(e);
                return event_loop.exit();
            }
        };
        if drawn.again {
            self.request_redraw();
        }
        if let Some((id, c)) = drawn.color {
            self.act(event_loop, Action::PickColor(id, c));
        }
        if let Some(p) = drawn.surface {
            self.act(event_loop, Action::Pick(PickAction::Surface(p)));
        }
        if let Some((pixels, width, height)) = drawn.shot {
            if let Some(path) = self.services.save_shot(&pixels, width, height) {
                tell(&mut *self.out, format_args!("screenshot: {}", path.display()));
            }
            self.request_redraw();
        }
        if let Some(at) = drawn.orbit {
            self.act(event_loop, Action::View(ViewAction::OrbitAround(at)));
        }
    }
}

impl ApplicationHandler<UserEvent> for App {
    // the window opens with the first file read, in `user_event`
    fn resumed(&mut self, _event_loop: &ActiveEventLoop) {}

    /// The picks panel's "copied" timer ran out: drawn again without it.
    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        if matches!(cause, StartCause::ResumeTimeReached { .. }) {
            event_loop.set_control_flow(ControlFlow::Wait);
            self.request_redraw();
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        // a closed window's loader, late: the loop outlived it
        if !event.is_for(self.generation) {
            return;
        }
        match event {
            UserEvent::Part { id, ready, .. } => self.part(event_loop, id, *ready),
            UserEvent::Done { id, result, .. } => self.done(event_loop, id, result),
            UserEvent::Scheme(scheme) if self.follow => self.act(event_loop, Action::SetTheme(theme_of(Some(scheme)))),
            // a forced theme stays
            UserEvent::Scheme(_) => {}
        }
    }

    // run_app_on_demand returns with the loop alive: the window must go now
    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        self.surface = None;
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _window_id: WindowId, event: WindowEvent) {
        let Some(surface) = self.surface.as_mut() else { return };
        let dpr = scale(surface.window());
        let icon = self.input.icon();
        // the picker open: the mouse is egui's
        if let Some(a) = self.input.picker_event(&event, &self.model.panels, dpr) {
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
                surface.resize();
                fit_window(&mut self.model.view, surface.window());
                None
            }
            // the logical size and the scale follow it, before any click reads them
            WindowEvent::ScaleFactorChanged { .. } => {
                return fit_window(&mut self.model.view, surface.window());
            }
            WindowEvent::ModifiersChanged(m) => {
                let m = m.state();
                self.input.mods = Modifiers {
                    alt: m.alt_key(),
                    ctrl: m.control_key(),
                    shift: m.shift_key(),
                    command: m.control_key(),
                    ..Modifiers::default()
                };
                None
            }
            WindowEvent::MouseInput { state, button, .. } => self.input.button(mouse_button(button), state == ElementState::Pressed, dpr),
            WindowEvent::CursorMoved { position, .. } => {
                let p = position.to_logical::<f32>(f64::from(dpr));
                let a = self.input.cursor((p.x, p.y));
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

    #[test]
    fn forced_theme_wins() {
        assert_eq!(resolve(Some(&LIGHT), Some(1)).name, LIGHT.name);
        assert_eq!(resolve(None, Some(1)).name, DARK.name);
        assert_eq!(resolve(None, None).name, LIGHT.name);
    }
}

// }}}
