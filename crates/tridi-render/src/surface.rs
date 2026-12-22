//! A window and its GL surface: the context, the scene and the panels drawn
//! on it, and a frame of them, with what it can read back.

// ========================================== Imports ========================================== {{{

use glutin::{
    config::ConfigTemplateBuilder,
    context::{ContextAttributesBuilder, PossiblyCurrentContext},
    display::GetGlDisplay,
    error::Error as GlutinError,
    prelude::*,
    surface::{Surface as EglSurface, SurfaceAttributesBuilder, SwapInterval, WindowSurface},
};
use glutin_winit::{DisplayBuilder, GlWindow};
use std::{num::NonZeroU32, sync::Arc, time::Instant};
use three_d::{ClearState, Context, Event, GUI, HasContext, MouseButton, PhysicalPoint, RenderTarget, context};
use three_d_asset::{Camera, Vec3, Viewport};
use winit::{
    event_loop::ActiveEventLoop,
    raw_window_handle::HasWindowHandle,
    window::{Window, WindowAttributes},
};

use super::{LayerId, RenderError, RenderResult, Scene, Style, px_f32, quiet_stderr, readback};

// }}}

// ========================================== Surface ========================================== {{{

/// A window, its GL surface and what's drawn on it.
///
/// The window is winit 0.30's, not three-d's, which pins winit 0.28: on GNOME,
/// where winit draws the title bar itself, at scale 2 that one sends a 45 px
/// high buffer and the compositor kills the window. three-d only gets the GL
/// context.
pub struct Surface {
    scene: Scene,
    /// draws the legend and the keys
    gui: GUI,
    /// egui's clock, for its fade-in
    start: Instant,
    context: Context,
    ctx: PossiblyCurrentContext,
    egl: EglSurface<WindowSurface>,
    /// last: fields drop in order, and all that's GL must go before the
    /// window it's on
    window: Window,
}

impl Surface {
    /// Opens the window `attrs` asks for and its surface, on an empty scene
    /// with `up` its up axis, `ramp` and `scale` its colors, the triad on;
    /// `dark` panels or light ones.
    ///
    /// While EGL starts, the process's stderr (fd 2) is pointed at /dev/null,
    /// to silence what Mesa prints: what another thread writes there then is
    /// lost. `TRIDI_DEBUG` in the environment, to any value, leaves it alone.
    pub fn open(
        event_loop: &ActiveEventLoop,
        attrs: WindowAttributes,
        up: Vec3,
        ramp: [[f32; 3]; 2],
        scale: [[f32; 3]; 5],
        dark: bool,
    ) -> RenderResult<Self> {
        // 4x MSAA if there is one, as three-d's window had
        let tmpl = ConfigTemplateBuilder::new().with_depth_size(24);
        let (window, config) = quiet_stderr(|| {
            DisplayBuilder::new()
                .with_window_attributes(Some(attrs))
                .build(event_loop, tmpl, |cs| {
                    #[expect(
                        clippy::expect_used,
                        clippy::missing_panics_doc,
                        reason = "glutin calls the picker with at least one config"
                    )]
                    cs.max_by_key(|c| c.num_samples().min(4)).expect("no GL config")
                })
        })
        // glutin-winit's error is a Box<dyn Error> without Send: keep its text
        .map_err(|e| RenderError::Window { message: e.to_string() })?;
        let window = window.ok_or_else(|| RenderError::Window {
            message: "no window was made".to_owned(),
        })?;
        let display = config.display();
        let handle = window
            .window_handle()
            .map_err(|e| RenderError::Window {
                message: format!("no window handle: {e}"),
            })?
            .as_raw();
        let attrs = ContextAttributesBuilder::new().build(Some(handle));
        let sattrs = window
            .build_surface_attributes(SurfaceAttributesBuilder::default())
            .map_err(|e| RenderError::Window {
                message: format!("no surface: {e}"),
            })?;
        let gl_err = |step| move |e: GlutinError| RenderError::Gl { step, source: e.into() };
        // SAFETY: the config, the window handle and the surface attributes
        // all come from this display and this window, which outlive them:
        // the window is declared before both here, and is the last field of
        // the `Surface` they end up in, so it's dropped after them
        let (ctx, surface) = unsafe {
            let ctx = display.create_context(&config, &attrs).map_err(gl_err("create the context"))?;
            let surface = display
                .create_window_surface(&config, &sattrs)
                .map_err(gl_err("create the surface"))?;
            (ctx.make_current(&surface).map_err(gl_err("make the context current"))?, surface)
        };
        if let Err(e) = surface.set_swap_interval(&ctx, SwapInterval::Wait(NonZeroU32::MIN)) {
            debug!("no vsync: {e}");
        }
        // SAFETY: the context made current above, whose functions EGL returns
        let gl = unsafe { context::Context::from_loader_function_cstr(|s| display.get_proc_address(s)) };
        let context = Context::from_gl_context(Arc::new(gl)).map_err(|e| RenderError::Gl {
            step: "load GL",
            source: e.into(),
        })?;
        // SAFETY: a plain query on the current context
        debug!(renderer = unsafe { context.get_parameter_string(context::RENDERER) }, "GL");
        let scene = Scene::new(&context, vec![], true, up, ramp, scale)?;
        let gui = GUI::new(&context);
        gui.context().set_visuals(visuals(dark));
        Ok(Self {
            scene,
            gui,
            start: Instant::now(),
            context,
            ctx,
            egl: surface,
            window,
        })
    }

    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    pub fn scene_mut(&mut self) -> &mut Scene {
        &mut self.scene
    }

    pub fn window(&self) -> &Window {
        &self.window
    }

    /// The surface as big as its window is now.
    pub fn resize(&mut self) {
        self.window.resize_surface(&self.egl, &self.ctx);
    }

    /// Dark panels or light ones, from the next frame on.
    pub fn set_dark(&self, dark: bool) {
        self.gui.context().set_visuals(visuals(dark));
    }

    /// A new frame, `viewport` big: `bg`, and on it the scene through `cam`,
    /// each layer in its style of `styles`.
    pub fn frame(&mut self, cam: &Camera, viewport: Viewport, bg: [f32; 3], styles: &[(LayerId, Style)]) -> Frame<'_> {
        let screen = RenderTarget::screen(&self.context, viewport.width, viewport.height);
        let [red, green, blue] = bg;
        screen.clear(ClearState::color_and_depth(red, green, blue, 1.0, 1.0));
        self.scene.render(&screen, cam, styles);
        Frame {
            screen,
            viewport,
            gui: &mut self.gui,
            start: self.start,
            ctx: &self.ctx,
            surface: &self.egl,
        }
    }
}

// }}}

// =========================================== Frame =========================================== {{{

/// A frame being drawn, the scene already in it. What is read back is the
/// scene alone until `ui` draws the panels over it: read first.
pub struct Frame<'a> {
    screen: RenderTarget<'a>,
    viewport: Viewport,
    gui: &'a mut GUI,
    start: Instant,
    ctx: &'a PossiblyCurrentContext,
    surface: &'a EglSurface<WindowSurface>,
}

impl Frame<'_> {
    /// The frame's pixels, top row first, and its width and height.
    #[must_use]
    pub fn color(&self) -> (Vec<[u8; 4]>, u32, u32) {
        // three-d's read_color gives the top row first
        (self.screen.read_color::<[u8; 4]>(), self.viewport.width, self.viewport.height)
    }

    /// The depth of the scene around `px` (physical pixels from the top
    /// left): the closest sample to it, a couple of pixels away at most,
    /// that isn't background, with its pixel's center. None if there is none.
    /// The depth is from 0, near, to 1, far: `(ndc.z + 1) / 2` by the camera's
    /// projection; never 1, which is where nothing wrote one.
    #[must_use]
    pub fn depth_near(&self, px: (f32, f32)) -> Option<((f32, f32), f32)> {
        readback::depth_near(&self.screen, self.viewport, px)
    }

    /// The whole depth buffer, in rows from the bottom: slow, a read of
    /// every pixel. Each depth is from 0, near, to 1, far: `(ndc.z + 1) / 2`
    /// by the camera's projection; 1 where nothing wrote one (the background,
    /// and the grid or a see-through part over it).
    #[must_use]
    pub fn depth(&self) -> Vec<f32> {
        self.screen.read_depth()
    }

    /// Draws egui's panels, as `draw` lays them out, over the frame, at
    /// `dpr` physical pixels a logical one; `events` are the mouse's since
    /// the last frame. True if egui asks for another frame.
    pub fn ui<F: FnMut(&mut egui::Ui)>(&mut self, events: Vec<UiEvent>, dpr: f32, draw: F) -> bool {
        let ms = self.start.elapsed().as_secs_f64() * 1000.0;
        let height = px_f32(self.viewport.height);
        let mut events: Vec<Event> = events.into_iter().filter_map(|e| gui_event(e, dpr, height)).collect();
        self.gui.update(&mut events, ms, self.viewport, dpr, draw);
        if let Err(e) = self.screen.write(|| self.gui.render()) {
            warn!("cannot draw the panels: {e}");
        }
        // egui sizes a new area on one frame and shows it on the next
        self.gui.context().has_requested_repaint()
    }

    /// Shows the frame in the window.
    pub fn present(self) -> RenderResult<()> {
        self.surface.swap_buffers(self.ctx).map_err(|e| RenderError::Gl {
            step: "show the frame",
            source: e.into(),
        })
    }
}

// }}}

// ========================================= UI events ========================================= {{{

/// The mouse's events for the panels, `at` in logical pixels from the top left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum UiEvent {
    Moved {
        at: (f32, f32),
        mods: egui::Modifiers,
    },
    Button {
        button: egui::PointerButton,
        pressed: bool,
        at: (f32, f32),
        mods: egui::Modifiers,
    },
    /// a turn of `dy` egui points, up positive
    Wheel {
        at: (f32, f32),
        dy: f32,
        mods: egui::Modifiers,
    },
}

/// `e` as three-d's egui takes it, in a window `height` physical pixels
/// high at `dpr`; None for a button it doesn't know.
fn gui_event(e: UiEvent, dpr: f32, height: f32) -> Option<Event> {
    Some(match e {
        UiEvent::Moved { at, mods } => Event::MouseMotion {
            button: None,
            delta: (0.0, 0.0),
            position: gui_point(at, dpr, height),
            modifiers: gui_modifiers(mods),
            handled: false,
        },
        UiEvent::Button { button, pressed, at, mods } => {
            let button = gui_button(button)?;
            let (position, modifiers) = (gui_point(at, dpr, height), gui_modifiers(mods));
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
        }
        UiEvent::Wheel { at, dy, mods } => Event::MouseWheel {
            delta: (0.0, dy),
            position: gui_point(at, dpr, height),
            modifiers: gui_modifiers(mods),
            handled: false,
        },
    })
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

/// A button as three-d's egui reads it.
fn gui_button(b: egui::PointerButton) -> Option<MouseButton> {
    match b {
        egui::PointerButton::Primary => Some(MouseButton::Left),
        egui::PointerButton::Secondary => Some(MouseButton::Right),
        egui::PointerButton::Middle => Some(MouseButton::Middle),
        egui::PointerButton::Extra1 | egui::PointerButton::Extra2 => None,
    }
}

fn gui_modifiers(m: egui::Modifiers) -> three_d::Modifiers {
    let egui::Modifiers {
        alt, ctrl, shift, command, ..
    } = m;
    three_d::Modifiers { alt, ctrl, shift, command }
}

// }}}

// ========================================== Helpers ========================================== {{{

/// egui's look: dark panels, for a dark background, or light ones.
fn visuals(dark: bool) -> egui::Visuals {
    if dark { egui::Visuals::dark() } else { egui::Visuals::light() }
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Modifiers, PointerButton};

    // the exact events egui is handed, the ones the viewer's input made
    // itself; what the picker makes of the window's is pinned in ui/picker.rs
    #[test]
    fn ui_events_are_eguis() {
        let mods = Modifiers {
            alt: true,
            shift: true,
            ..Modifiers::default()
        };
        let at = (250.0, 60.0);
        let button = |button, pressed| UiEvent::Button { button, pressed, at, mods };
        let events = [
            UiEvent::Moved { at, mods },
            button(PointerButton::Primary, true),
            button(PointerButton::Primary, false),
            button(PointerButton::Secondary, true),
            button(PointerButton::Secondary, false),
            button(PointerButton::Middle, true),
            button(PointerButton::Middle, false),
            // three-d's egui has no name for it
            button(PointerButton::Extra1, true),
            UiEvent::Wheel { at, dy: -48.0, mods },
            UiEvent::Wheel { at, dy: 2.399_999_9, mods },
        ];
        let at = "position: PixelPoint { x: 500.0, y: 480.0 }, \
            modifiers: Modifiers { alt: true, ctrl: false, shift: true, command: false }, handled: false }";
        let want = [
            format!("MouseMotion {{ button: None, delta: (0.0, 0.0), {at}"),
            format!("MousePress {{ button: Left, {at}"),
            format!("MouseRelease {{ button: Left, {at}"),
            format!("MousePress {{ button: Right, {at}"),
            format!("MouseRelease {{ button: Right, {at}"),
            format!("MousePress {{ button: Middle, {at}"),
            format!("MouseRelease {{ button: Middle, {at}"),
            format!("MouseWheel {{ delta: (0.0, -48.0), {at}"),
            format!("MouseWheel {{ delta: (0.0, 2.3999999), {at}"),
        ];
        let (dpr, height) = (2.0, 600.0);
        let got: Vec<String> = events
            .into_iter()
            .filter_map(|e| gui_event(e, dpr, height))
            .map(|e| format!("{e:?}"))
            .collect();
        assert_eq!(got, want);
    }

    // egui reads three-d's points from the bottom, in physical pixels
    #[test]
    fn gui_points_land_on_the_cursor() {
        let (dpr, height) = (2.0, 600.0);
        let p = gui_point((30.0, 40.0), dpr, height);
        assert_eq!((p.x / dpr, (height - p.y) / dpr), (30.0, 40.0));
    }
}

// }}}
