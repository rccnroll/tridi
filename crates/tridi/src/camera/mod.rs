//! The view: its camera, what frames it, the guides and the window it's
//! drawn in, and what a user can do to it. The camera's maths is in the
//! sub-modules: where a camera goes to show a box, its projection, orbit, pan
//! and zoom around its target, points to screen pixels and back, and the view
//! as text to copy and paste. No GL.

// ======================================== Sub-modules ======================================== {{{

pub(crate) mod copied;
pub(crate) mod navigate;
pub(crate) mod project;
pub(crate) mod views;

// }}}

// ========================================== Imports ========================================== {{{

use crate::math::{AxisAlignedBoundingBox, Camera, Mat4, Vec3, Viewport, degrees, vec3};
use copied::{ViewSpec, apply_view, view_text};
use navigate::{Gesture, ZOOM_MAX, ZOOM_MIN, navigate, orbit_around, orbit_step, pan_step};
use views::{FOV, Preset, fit, radius, set_ortho, step_fov, view_dir};

// }}}

// ========================================== Actions ========================================== {{{

/// One thing a user can do to the view.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum ViewAction {
    /// 1 3 7 9: frame the scene from this view
    SetView(Preset),
    /// R: the start's view and field of view
    Reset,
    /// O: orthographic or perspective
    Ortho,
    /// H J K L: an orbit step
    Orbit { dx: f32, dy: f32 },
    /// Shift + H J K L: a pan step
    Pan { dx: f32, dy: f32 },
    /// [ ], Shift + wheel: the field of view this many steps wider
    Fov(i32),
    /// a drag or the wheel on the view
    Navigate(Gesture),
    /// a double click at this physical pixel, from the top left: the next
    /// frame reads the depth there
    OrbitAt((f32, f32)),
    /// what the frame found under a double click: orbit around it, or on
    /// the background (None) reset
    OrbitAround(Option<Vec3>),
    /// Ctrl+C off the picks panel
    CopyView,
    /// Ctrl+V
    Paste,
    /// a view pasted
    SetCamera(ViewSpec),
    /// X: the axis triad
    Axes,
    /// G: the ground grid
    Grid,
}

/// What an action on the view leaves to the frame and the OS.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ViewRequest {
    /// read the depth there after the next frame, physical px from the top
    /// left, then `OrbitAround` what it finds
    ReadDepth((f32, f32)),
    /// the text for the clipboard, the note once it's copied
    Copy { text: String, note: String },
    /// read the clipboard, then `SetCamera`
    Paste,
}

// }}}

// =========================================== State =========================================== {{{

/// What the view shows, and so what a file read later does to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Framing {
    /// the whole scene from this view: a file read later reframes it
    Preset(Preset),
    /// where the user moved it: a file read later leaves it there
    Moved,
    /// moved, and orbiting around a double-clicked point, until a pan, a
    /// view key, R, a pasted view or a double click on the background
    OrbitPoint,
}

/// What's drawn to read the scene by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Guides {
    /// X: the axis triad, on from the start
    pub(crate) axes: bool,
    /// G: the ground grid
    pub(crate) grid: bool,
}

/// The window the view is drawn in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct WindowMetrics {
    /// its size in physical pixels
    pub(crate) viewport: Viewport,
    /// its scale factor
    pub(crate) dpr: f32,
    /// its size in logical pixels, as the cursor is
    pub(crate) logical: (f32, f32),
}

// }}}

// ============================================ View =========================================== {{{

/// The view's state: the camera and what it's framed by, the guides, and
/// the window it's drawn in. The camera's projection is always `ortho` and
/// `fov`'s, its viewport the window's.
pub(crate) struct View {
    /// a placeholder until the first file frames it
    cam: Camera,
    /// Shift + wheel, [ ]: the field of view, degrees; in orthographic the
    /// height it shows at the target
    fov: f32,
    /// O: orthographic
    ortho: bool,
    framing: Framing,
    guides: Guides,
    window: WindowMetrics,
    /// the scene's up axis: +Z, or +Y for glTF
    up: Vec3,
}

impl View {
    /// The start's view: iso, the default field of view, the axes on, no
    /// grid, perspective; the camera a placeholder on a 1×1 viewport.
    pub(crate) fn new(up: Vec3) -> Self {
        let viewport = Viewport::new_at_origo(1, 1);
        // off every up axis, so the placeholder's view matrix is a sane one
        let cam = Camera::new_perspective(viewport, vec3(1.0, 1.0, 1.0), vec3(0.0, 0.0, 0.0), up, degrees(FOV), 0.01, 100.0);
        Self {
            cam,
            fov: FOV,
            ortho: false,
            framing: Framing::Preset(Preset::Iso),
            guides: Guides { axes: true, grid: false },
            window: WindowMetrics {
                viewport,
                dpr: 1.0,
                logical: (1.0, 1.0),
            },
            up,
        }
    }

    pub(crate) fn cam(&self) -> &Camera {
        &self.cam
    }

    pub(crate) fn fov(&self) -> f32 {
        self.fov
    }

    pub(crate) fn ortho(&self) -> bool {
        self.ortho
    }

    pub(crate) fn framing(&self) -> Framing {
        self.framing
    }

    pub(crate) fn guides(&self) -> Guides {
        self.guides
    }

    pub(crate) fn window(&self) -> WindowMetrics {
        self.window
    }

    pub(crate) fn up(&self) -> Vec3 {
        self.up
    }

    /// The camera's projection × view: from the scene to clip space.
    pub(crate) fn mvp(&self) -> Mat4 {
        self.cam.projection() * self.cam.view()
    }

    /// The window as it is now; the camera follows its size.
    pub(crate) fn set_window(&mut self, window: WindowMetrics) {
        self.window = window;
        self.cam.set_viewport(window.viewport);
    }

    /// The scene is `bounds` big now, a piece of a file just in: framed
    /// again, unless the user moved the view.
    pub(crate) fn scene_grew(&mut self, bounds: &AxisAlignedBoundingBox) {
        if let Framing::Preset(p) = self.framing {
            self.fit_to(p, bounds);
        }
    }

    /// Orthographic or not, and the field of view: the one place they
    /// change, with the camera.
    fn set_projection(&mut self, ortho: bool, fov: f32) {
        (self.ortho, self.fov) = (ortho, fov);
        set_ortho(&mut self.cam, ortho, fov);
    }

    /// The scene framed from the view `p`, ortho and field of view as they
    /// are; files read later are framed the same way.
    fn frame(&mut self, p: Preset, scene: Option<&AxisAlignedBoundingBox>) {
        self.framing = Framing::Preset(p);
        // nothing to frame before the first piece
        if let Some(bounds) = scene {
            self.fit_to(p, bounds);
        }
    }

    /// The camera on the view `p`, framing `bounds`, ortho and field of
    /// view as they are.
    fn fit_to(&mut self, p: Preset, bounds: &AxisAlignedBoundingBox) {
        let (dir, cam_up) = view_dir(p, self.up);
        self.cam = fit(bounds, self.window.viewport, dir, cam_up, self.fov);
        if self.ortho {
            set_ortho(&mut self.cam, true, self.fov);
        }
    }

    /// R: the start's view and field of view; orthographic stays as O left it.
    fn reset(&mut self, scene: Option<&AxisAlignedBoundingBox>) {
        self.set_projection(self.ortho, FOV);
        self.frame(Preset::Iso, scene);
    }

    /// The user turned or zoomed the view: no preset's any more, but still
    /// around a double-clicked point.
    fn leave_preset(&mut self) {
        if matches!(self.framing, Framing::Preset(_)) {
            self.framing = Framing::Moved;
        }
    }

    /// A drag or a wheel turn, once there's a scene to move in.
    fn navigate(&mut self, scene: Option<&AxisAlignedBoundingBox>, g: Gesture) {
        // a pan takes the target off the double-clicked point
        if matches!(g, Gesture::Pan { .. }) && self.framing == Framing::OrbitPoint {
            self.framing = Framing::Moved;
        }
        let Some(bounds) = scene else { return };
        self.leave_preset();
        let r = radius(bounds);
        navigate(&mut self.cam, g, self.window.dpr, r * ZOOM_MIN, r * ZOOM_MAX, self.up);
    }

    /// A pasted view, once there's a scene to look at.
    fn set_camera(&mut self, scene: Option<&AxisAlignedBoundingBox>, v: ViewSpec) {
        if let Some(bounds) = scene {
            let fov = apply_view(&mut self.cam, v, radius(bounds));
            self.set_projection(v.ortho, fov);
            self.framing = Framing::Moved;
        }
    }
}

// }}}

// ============================================ Act ============================================ {{{

/// Does what `a` says on the view; `scene` is the box of what's in it, None
/// before the first piece. What's left for the frame and the OS comes back.
pub(crate) fn act(view: &mut View, scene: Option<&AxisAlignedBoundingBox>, a: ViewAction) -> Option<ViewRequest> {
    match a {
        ViewAction::SetView(p) => view.frame(p, scene),
        // a double click on the background resets, as R
        ViewAction::Reset | ViewAction::OrbitAround(None) => view.reset(scene),
        ViewAction::Ortho => view.set_projection(!view.ortho, view.fov),
        ViewAction::Orbit { dx, dy } => {
            orbit_step(&mut view.cam, view.up, dx, dy);
            view.leave_preset();
        }
        ViewAction::Pan { dx, dy } => {
            pan_step(&mut view.cam, dx, dy);
            // the target leaves the double-clicked point
            view.framing = Framing::Moved;
        }
        ViewAction::Fov(steps) => view.set_projection(view.ortho, step_fov(view.fov, steps)),
        ViewAction::Navigate(g) => view.navigate(scene, g),
        ViewAction::OrbitAt(px) => return Some(ViewRequest::ReadDepth(px)),
        ViewAction::OrbitAround(Some(p)) => {
            orbit_around(&mut view.cam, p);
            view.framing = Framing::OrbitPoint;
        }
        ViewAction::CopyView => {
            return Some(ViewRequest::Copy {
                text: view_text(&view.cam, view.fov, view.ortho),
                note: "copied the view".to_owned(),
            });
        }
        ViewAction::Paste => return Some(ViewRequest::Paste),
        ViewAction::SetCamera(v) => view.set_camera(scene, v),
        ViewAction::Axes => view.guides.axes = !view.guides.axes,
        ViewAction::Grid => view.guides.grid = !view.guides.grid,
    }
    None
}

// }}}

// ========================================== Fixtures ========================================= {{{

/// What the tests of these modules share.
#[cfg(test)]
mod fixtures {
    use super::views::FOV;
    use crate::math::{Camera, InnerSpace, Vec3, Viewport, Zero, degrees, vec3};

    pub(crate) fn close(a: Vec3, b: Vec3) -> bool {
        (a - b).magnitude() < 1e-5
    }

    pub(crate) fn cam() -> Camera {
        let vp = Viewport::new_at_origo(800, 600);
        Camera::new_perspective(vp, vec3(0.0, -10.0, 0.0), Vec3::zero(), Vec3::unit_z(), degrees(FOV), 0.1, 100.0)
    }

    /// The height at the target as the projection has it.
    pub(crate) fn shown_height(cam: &Camera) -> f32 {
        2.0 / cam.projection().y.y
    }
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_state_starts_as_today() {
        let mut v = View::new(Vec3::unit_z());
        assert_eq!(v.framing, Framing::Preset(Preset::Iso));
        assert!((v.fov - FOV).abs() < f32::EPSILON, "fov {}", v.fov);
        assert!(v.guides.axes && !v.guides.grid && !v.ortho);
        assert_eq!(v.up, Vec3::unit_z());
        assert_eq!(v.cam.viewport(), Viewport::new_at_origo(1, 1));
        let vp = Viewport::new_at_origo(1600, 900);
        v.set_window(WindowMetrics {
            viewport: vp,
            dpr: 2.0,
            logical: (800.0, 450.0),
        });
        assert_eq!(v.window.viewport, vp);
        assert!((v.window.dpr - 2.0).abs() < f32::EPSILON);
        assert_eq!(v.window.logical, (800.0, 450.0));
        assert_eq!(v.cam.viewport(), vp);
    }
}

// }}}
