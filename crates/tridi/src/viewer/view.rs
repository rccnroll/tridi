//! What the window looks at and how: the camera, the view it frames, the
//! guides and the all-files display settings, apart from the GL that draws them.

// ========================================== Imports ========================================== {{{

use super::camera::{View, set_ortho, view_dir};
use three_d::Camera;

use crate::{
    display::Display,
    math::{AxisAlignedBoundingBox, Vec3, Viewport, degrees, vec3},
    render::{FOV, framing::fit},
};

// }}}

// ========================================= ViewState ========================================= {{{

/// The view's state: the camera and what it's framed by, the guides, the
/// all-files display, and the window it's drawn in.
#[expect(
    clippy::struct_excessive_bools,
    reason = "the view's switches: independent flags, not a state machine"
)]
pub(crate) struct ViewState {
    /// a placeholder until the first file frames it
    pub(crate) cam: Camera,
    /// 1 3 7 9: the view a file read later reframes, R back to iso
    pub(crate) view: View,
    /// Shift + wheel, [ ]: the field of view, degrees; in orthographic the
    /// height it shows at the target
    pub(crate) fov: f32,
    /// O: orthographic
    pub(crate) ortho: bool,
    /// X: the axis triad, on from the start
    pub(crate) axes: bool,
    /// G: the ground grid
    pub(crate) grid: bool,
    /// the user moved the view: a file read later no longer reframes it
    pub(crate) moved: bool,
    /// the view orbits around a double-clicked point, until a view key, R
    /// or a double click on the background frames the scene again
    pub(crate) orbit_point: bool,
    /// how every file is drawn, unless its own overrides say otherwise
    pub(crate) display: Display,
    /// the scene's up axis: +Z, or +Y for glTF
    pub(crate) up: Vec3,
    /// the window's size in physical pixels
    pub(crate) viewport: Viewport,
    /// the window's scale factor
    pub(crate) dpr: f32,
    /// the window's size in logical pixels, as the cursor is
    pub(crate) logical: (f32, f32),
}

impl ViewState {
    /// The start's view: iso, the default field of view, the axes on, no
    /// grid, perspective; the camera a placeholder on a 1×1 viewport.
    pub(crate) fn new(up: Vec3) -> Self {
        let viewport = Viewport::new_at_origo(1, 1);
        // off every up axis, so the placeholder's view matrix is a sane one
        let cam = Camera::new_perspective(viewport, vec3(1.0, 1.0, 1.0), vec3(0.0, 0.0, 0.0), up, degrees(FOV), 0.01, 100.0);
        Self {
            cam,
            view: View::Iso,
            fov: FOV,
            ortho: false,
            axes: true,
            grid: false,
            moved: false,
            orbit_point: false,
            display: Display::default(),
            up,
            viewport,
            dpr: 1.0,
            logical: (1.0, 1.0),
        }
    }

    /// The window as it is now: its size in physical pixels, its scale
    /// factor and its size in logical pixels; the camera follows its size.
    pub(crate) fn set_window(&mut self, viewport: Viewport, dpr: f32, logical: (f32, f32)) {
        (self.viewport, self.dpr, self.logical) = (viewport, dpr, logical);
        self.cam.set_viewport(viewport);
    }

    /// The camera on the current view, framing `bounds`, ortho and field
    /// of view as they are.
    pub(crate) fn frame(&mut self, bounds: &AxisAlignedBoundingBox) {
        let (dir, cam_up) = view_dir(self.view, self.up);
        self.cam = fit(bounds, self.viewport, dir, cam_up, self.fov);
        if self.ortho {
            set_ortho(&mut self.cam, true, self.fov);
        }
    }
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{display::ColorMode, viewer::document::Document};

    #[test]
    fn view_state_starts_as_today() {
        let mut v = ViewState::new(Vec3::unit_z());
        assert_eq!(v.view, View::Iso);
        assert!((v.fov - FOV).abs() < f32::EPSILON, "fov {}", v.fov);
        assert!(v.axes && !v.grid && !v.ortho && !v.moved && !v.orbit_point);
        assert_eq!(v.up, Vec3::unit_z());
        assert_eq!(v.display.size_step, 0);
        assert_eq!(v.display.color, ColorMode::Auto);
        assert_eq!(v.cam.viewport(), Viewport::new_at_origo(1, 1));
        let vp = Viewport::new_at_origo(1600, 900);
        v.set_window(vp, 2.0, (800.0, 450.0));
        assert_eq!(v.viewport, vp);
        assert!((v.dpr - 2.0).abs() < f32::EPSILON);
        assert_eq!(v.logical, (800.0, 450.0));
        assert_eq!(v.cam.viewport(), vp);
    }

    // a hidden file still counts in the bounds: R and the views frame as
    // with it shown
    #[test]
    fn hidden_files_still_frame() {
        let mut doc = Document::new();
        let ids = [0.0_f32, 2.0].map(|at| {
            let id = doc.add(format!("{at}"), format!("{at}"));
            let corners = [vec3(at, at, at), vec3(at + 1.0, at + 1.0, at + 1.0)];
            doc.get_mut(id).unwrap().bounds = AxisAlignedBoundingBox::new_with_positions(&corners);
            id
        });
        let framed = |doc: &Document| {
            let mut v = ViewState::new(Vec3::unit_z());
            v.set_window(Viewport::new_at_origo(800, 600), 1.0, (800.0, 600.0));
            v.frame(&doc.bounds());
            (v.cam.position(), v.cam.target(), v.cam.z_near(), v.cam.z_far())
        };
        let shown = framed(&doc);
        doc.get_mut(ids[1]).unwrap().visible = false;
        let bb = doc.bounds();
        assert_eq!((bb.min(), bb.max()), (vec3(0.0, 0.0, 0.0), vec3(3.0, 3.0, 3.0)));
        assert_eq!(framed(&doc), shown);
    }
}

// }}}
