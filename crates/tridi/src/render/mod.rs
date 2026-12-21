//! Drawing: the scene, a window's surface and its frames, and for
//! thumbnails the headless GL context and the offscreen render.

// ======================================== Sub-modules ======================================== {{{

mod bounds;
#[cfg(all(test, feature = "thumbnail"))]
mod fixtures;
mod guides;
#[cfg(feature = "thumbnail")]
mod headless;
mod layer;
mod mesh;
#[cfg(feature = "thumbnail")]
mod offscreen;
mod points;
mod readback;
mod scene;
mod smooth;
mod surface;

// }}}

// ======================================== Re-exports ========================================= {{{

pub use bounds::mesh_bounds;
pub use guides::view_height;
#[cfg(feature = "thumbnail")]
#[doc(hidden)]
#[cfg_attr(not(test), expect(unused_imports, reason = "for the thumbnail tests"))]
pub use headless::pin_llvmpipe;
pub use layer::{Input, LayerId, PointsIn, Shade, Style};
#[cfg(feature = "thumbnail")]
pub use offscreen::Offscreen;
pub use scene::Scene;
pub use surface::{Frame, Surface, UiEvent};

// }}}

// ========================================== Imports ========================================== {{{

use std::{env, error::Error};

// }}}

// ========================================== Errors =========================================== {{{

/// What went wrong as the backend tells it: its text and causes, its type hidden.
type BoxError = Box<dyn Error + Send + Sync>;

/// Why drawing couldn't start, or a frame couldn't be shown.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RenderError {
    #[error("no usable EGL device")]
    NoDevice,
    #[error("no EGL config")]
    NoConfig,
    #[error("cannot open the window: {message}")]
    Window { message: String },
    #[error("EGL: cannot {step}")]
    Egl {
        step: &'static str,
        #[source]
        source: BoxError,
    },
    #[error("GL: cannot {step}")]
    Gl {
        step: &'static str,
        #[source]
        source: BoxError,
    },
    #[error("cannot upload a mesh")]
    Mesh(#[source] BoxError),
    /// GL counts vertices in an i32.
    #[error("{count} points are more than GL can draw at once")]
    TooManyPoints { count: usize },
}

pub type RenderResult<T> = Result<T, RenderError>;

// }}}

// ========================================== Helpers ========================================== {{{

/// A pixel count as f32, for GL's float math.
fn px_f32(n: u32) -> f32 {
    #[expect(clippy::as_conversions, clippy::cast_precision_loss, reason = "image sizes are far below 2^24")]
    let n = n as f32;
    n
}

// }}}

// ======================================= Quiet stderr ======================================== {{{

/// Runs `f` with stderr closed. Mesa prints `pci id for fd N: 10de:…, driver
/// (null)` for every GPU node it has no driver for (the NVIDIA one) while
/// EGL starts, before any of its log settings apply. Real failures still come
/// back through `f`'s result.
fn quiet_stderr<T, F: FnOnce() -> T>(f: F) -> T {
    if env::var_os("TRIDI_DEBUG").is_some() {
        return f();
    }
    // SAFETY: plain fd juggling on 2; the saved copy is restored and closed
    unsafe {
        let saved = libc::dup(2);
        let null = libc::open(c"/dev/null".as_ptr(), libc::O_WRONLY);
        if saved < 0 || null < 0 {
            return f();
        }
        libc::dup2(null, 2);
        libc::close(null);
        let r = f();
        libc::dup2(saved, 2);
        libc::close(saved);
        r
    }
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use glutin::error::{Error as GlutinError, ErrorKind};
    use std::iter;

    // the binary prints the whole chain, "a: b: c"
    #[test]
    fn messages_and_their_causes() {
        let cases = [
            (RenderError::NoDevice, "no usable EGL device"),
            (RenderError::NoConfig, "no EGL config"),
            (
                RenderError::Window {
                    message: "no window was made".to_owned(),
                },
                "cannot open the window: no window was made",
            ),
            (
                RenderError::Egl {
                    step: "open the display",
                    source: GlutinError::from(ErrorKind::BadDisplay).into(),
                },
                "EGL: cannot open the display: argument does not name a valid display",
            ),
            (
                RenderError::Gl {
                    step: "load GL",
                    source: three_d::CoreError::ContextCreation("too old".to_owned()).into(),
                },
                "GL: cannot load GL: failed creating context with error: too old",
            ),
            (
                RenderError::Mesh(three_d::RendererError::CoreError(three_d::CoreError::ShaderLink("log".to_owned())).into()),
                "cannot upload a mesh: CoreError: failed to link shader program: log: failed to link shader program: log",
            ),
            (
                RenderError::TooManyPoints { count: 2_147_483_648 },
                "2147483648 points are more than GL can draw at once",
            ),
        ];
        for (e, want) in cases {
            let first: &dyn Error = &e;
            let chain: Vec<String> = iter::successors(Some(first), |&e| e.source()).map(ToString::to_string).collect();
            assert_eq!(chain.join(": "), want);
        }
    }
}

// }}}
