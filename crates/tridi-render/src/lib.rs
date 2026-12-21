//! tridi's renderer: the scene, a window's surface and its frames, and for
//! thumbnails the headless GL context and the offscreen render.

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

mod bounds;
#[cfg(all(test, feature = "headless"))]
mod fixtures;
mod guides;
#[cfg(feature = "headless")]
mod headless;
mod layer;
mod mesh;
#[cfg(feature = "headless")]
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
#[cfg(feature = "headless")]
#[doc(hidden)]
pub use headless::pin_llvmpipe;
pub use layer::{Input, LayerId, PointsIn, Shade, Style};
#[cfg(feature = "headless")]
pub use offscreen::Offscreen;
pub use scene::Scene;
pub use surface::{Frame, Surface, UiEvent};

// }}}

// ========================================== Imports ========================================== {{{

#[macro_use]
extern crate tracing;

use std::{
    env,
    error::Error,
    sync::{Mutex, MutexGuard, PoisonError},
};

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

/// Held for the whole swap: a second one meanwhile would save /dev/null as the stderr to put back.
static STDERR: Mutex<()> = Mutex::new(());

/// Runs `f` with stderr closed. Mesa prints `pci id for fd N: 10de:…, driver
/// (null)` for every GPU node it has no driver for (the NVIDIA one) while
/// EGL starts, before any of its log settings apply. Real failures still come
/// back through `f`'s result.
fn quiet_stderr<T, F: FnOnce() -> T>(f: F) -> T {
    if env::var_os("TRIDI_DEBUG").is_some() {
        return f();
    }
    let _quiet = Quiet::new();
    f()
}

/// Stderr on /dev/null until dropped, by a panic too.
struct Quiet {
    /// where stderr was
    saved: libc::c_int,
    /// a field, so let go only after `drop` has put stderr back
    _swap: MutexGuard<'static, ()>,
}

impl Quiet {
    /// None, and stderr as it was, without a free fd or a /dev/null.
    fn new() -> Option<Self> {
        let swap = STDERR.lock().unwrap_or_else(PoisonError::into_inner);
        // SAFETY: plain fd juggling on 2; `drop` restores and closes the saved copy
        unsafe {
            let saved = libc::dup(2);
            let null = libc::open(c"/dev/null".as_ptr(), libc::O_WRONLY);
            if saved < 0 || null < 0 {
                return None;
            }
            libc::dup2(null, 2);
            libc::close(null);
            Some(Self { saved, _swap: swap })
        }
    }
}

impl Drop for Quiet {
    fn drop(&mut self) {
        // SAFETY: the copy `new` made, used nowhere else
        unsafe {
            libc::dup2(self.saved, 2);
            libc::close(self.saved);
        }
    }
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use glutin::error::{Error as GlutinError, ErrorKind};
    use std::{fs, iter, panic, path::PathBuf};

    // read under the lock: the GL tests swap fd 2 too
    #[test]
    fn stderr_comes_back_after_a_panic() {
        let stderr = || -> PathBuf {
            let _swap = STDERR.lock().unwrap_or_else(PoisonError::into_inner);
            fs::read_link("/proc/self/fd/2").unwrap()
        };
        let before = stderr();
        let r = panic::catch_unwind(|| quiet_stderr(|| panic::resume_unwind(Box::new(()))));
        assert!(r.is_err(), "the panic goes on");
        assert_eq!(stderr(), before);
    }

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
