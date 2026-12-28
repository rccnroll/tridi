//! A layer of the scene: its id, the data it takes in, and the style it's
//! drawn with.

// ========================================== Imports ========================================== {{{

use std::borrow::Cow;
use three_d_asset::Model;

// }}}

// ============================================ Id ============================================= {{{

/// A layer's id: the caller's to choose, one for each opened file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LayerId(pub u32);

// }}}

// =========================================== Input =========================================== {{{

/// One opened file, ready for the GPU: a cloud or a mesh.
pub enum Input<'a> {
    Points(PointsIn<'a>),
    Mesh(Model),
}

/// A cloud as the scene takes it: what each color mode needs, uploaded once.
/// Colors, normals and every field run along `points`. The points and the
/// normals may be borrowed: the viewer keeps them, for picking and for N's
/// lines, and the upload reads them where they are.
pub struct PointsIn<'a> {
    pub points: Cow<'a, [[f32; 3]]>,
    /// sRGB bytes, as the files hold them
    pub colors: Option<Vec<[u8; 3]>>,
    pub normals: Option<Cow<'a, [[f32; 3]]>>,
    pub fields: Vec<Vec<f32>>,
}

// }}}

// =========================================== Style =========================================== {{{

/// Where a layer's color comes from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shade {
    /// the file's own colors (a mesh: its own colors or material)
    Rgb,
    /// one flat color, `Style::tint`
    Tint,
    /// the normal's direction, x y z as r g b
    Normals,
    /// the theme's scale along an axis, 0 x, 1 y, 2 z
    Axis(usize),
    /// the theme's scale over a field: its index in `PointsIn::fields`
    Field(usize),
    /// the theme's two-color ramp along z: a file's height at the start
    Height,
}

/// How a layer is drawn this frame.
#[derive(Debug, Clone, Copy, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent switches, any mix of them valid: no state to model"
)]
pub struct Style {
    /// point size, physical pixels
    pub size: f32,
    pub shade: Shade,
    pub tint: [f32; 3],
    pub wire: bool,
    /// S: a mesh in the other of its shadings, flat if read smooth, smooth
    /// if read flat (an STL); as read when false
    pub other_shading: bool,
    pub cull: bool,
    /// see-through mesh parts drawn opaque, writing depth: what a thumbnail
    /// on no background needs to know they're there
    pub solid: bool,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            size: 2.0,
            shade: Shade::Rgb,
            tint: [0.0; 3],
            wire: false,
            other_shading: false,
            cull: false,
            solid: false,
        }
    }
}

// }}}
