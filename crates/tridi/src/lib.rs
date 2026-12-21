//! tridi's viewer as a library: point clouds, meshes and STEP files in a
//! window, with [`show`] or a [`Viewer`]. The `tridi` command (the
//! `tridi-cli` crate) is this window plus the thumbnailer and the desktop
//! integration.

// ======================================= Lint Settings ======================================= {{{

#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        reason = "a test may panic: that is its failure"
    )
)]

// }}}

// ======================================== Sub-modules ======================================== {{{

mod camera;
mod color;
mod count;
mod display;
mod file_id;
mod folder;
mod math;
mod model;
mod pick;
mod render;
mod scheme;
mod streamed;
#[cfg(test)]
mod test_support;
mod texture;
mod theme;
#[cfg(feature = "thumbnail")]
mod thumbnail;
mod viewer;

// }}}

// ======================================== Re-exports ========================================= {{{

// for tridi-cli's thumbnail cache; not part of the semver promise
#[doc(hidden)]
pub use folder::Folder;
pub use model::LoadError;
pub use render::RenderError;
pub use scheme::desktop_theme;
pub use theme::{DARK, LIGHT, MESH, THEMES, Theme};
#[cfg(feature = "thumbnail")]
#[doc(hidden)]
pub use thumbnail::{Thumbnail, ThumbnailError, ThumbnailResult, thumbnail};
pub use tridi_formats::{Cloud, FormatError, FormatResult, load_cloud, parse_cloud};
#[cfg(feature = "step")]
pub use tridi_step::{StepError, StepResult};
pub use viewer::{APP_ID, KEYS, Shown, ViewError, ViewResult, Viewer, show};

// }}}

// ========================================== Imports ========================================== {{{

#[macro_use]
extern crate tracing;

// }}}
