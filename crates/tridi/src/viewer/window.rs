//! The event loop and the window, with the surface drawn in it.

// ========================================== Imports ========================================== {{{

use std::{
    cell::RefCell,
    sync::atomic::{AtomicBool, Ordering},
};
use winit::{
    error::EventLoopError,
    event_loop::{ActiveEventLoop, EventLoop},
    platform::wayland::{EventLoopBuilderExtWayland, WindowAttributesExtWayland},
    window::Window,
};

use super::{ViewError, ViewResult, load::UserEvent};
use crate::{
    Theme,
    math::{Vec3, Viewport},
    render::Surface,
};

// }}}

// ======================================== Event loop ========================================= {{{

thread_local! {
    /// winit makes one event loop per process; it lives with the thread that
    /// first showed a window, and every later window reuses it.
    static EVENTS: RefCell<Option<EventLoop<UserEvent>>> = const { RefCell::new(None) };
}

/// The first build failed for want of a display. winit counts it as made all
/// the same, and answers every later build `RecreationAttempt`: that's still
/// no display, not another thread.
static NO_DISPLAY: AtomicBool = AtomicBool::new(false);

/// Runs `f` on this thread's event loop, made on first use; another thread
/// than the one that made it gets [`ViewError::OtherThread`].
pub(crate) fn with_event_loop<T, F: FnOnce(&mut EventLoop<UserEvent>) -> ViewResult<T>>(f: F) -> ViewResult<T> {
    EVENTS.with_borrow_mut(|slot| {
        let events = if let Some(e) = slot {
            e
        } else {
            let mut b = EventLoop::<UserEvent>::with_user_event();
            // a library may be called off the main thread (a test is): Linux allows it
            EventLoopBuilderExtWayland::with_any_thread(&mut b, true);
            slot.insert(b.build().map_err(|e| match e {
                EventLoopError::RecreationAttempt if NO_DISPLAY.load(Ordering::Relaxed) => ViewError::NoDisplay(e),
                EventLoopError::RecreationAttempt => ViewError::OtherThread,
                e @ (EventLoopError::NotSupported(_) | EventLoopError::Os(_) | EventLoopError::ExitFailure(_)) => {
                    NO_DISPLAY.store(true, Ordering::Relaxed);
                    ViewError::NoDisplay(e)
                }
            })?)
        };
        f(events)
    })
}

// }}}

// ========================================== Window =========================================== {{{

/// The window and the surface drawn in it: made once the event loop starts,
/// as winit 0.30 wants.
pub(crate) struct Screen {
    /// before `window`: fields drop in order, and the GL surface must go
    /// before its window
    pub(crate) surface: Surface,
    pub(crate) window: Window,
}

impl Screen {
    /// Opens the window on an empty scene, titled by the files' `names`.
    pub(crate) fn open(event_loop: &ActiveEventLoop, names: &[&str], app_id: &str, theme: &Theme, up: Vec3) -> ViewResult<Self> {
        let attrs = Window::default_attributes()
            .with_title(format!("tridi — {}", names.join(", ")))
            // the app_id the dock groups the window by, matching the .desktop
            .with_name(app_id, app_id);
        let (window, surface) = Surface::open(event_loop, attrs, up, theme.ramp, theme.scale(), theme.is_dark())?;
        Ok(Self { surface, window })
    }
}

// }}}

// ========================================== Helpers ========================================== {{{

/// The window's scale factor, for GL's float math.
pub(crate) fn scale(w: &Window) -> f32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "a scale factor is a small number"
    )]
    let s = w.scale_factor() as f32;
    s
}

pub(crate) fn viewport(w: &Window) -> Viewport {
    let s = w.inner_size();
    Viewport::new_at_origo(s.width.max(1), s.height.max(1))
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    // 7. the dock's app_id is a constant matching the .desktop and the
    //    metainfo: if it follows the title or the file name, the dock goes
    //    back to "unknown"; the title says tridi, not the app id
    #[test]
    fn app_id_is_fixed() {
        assert_eq!(crate::APP_ID, "io.github.rccnroll.tridi");
        let src = include_str!("window.rs");
        assert!(src.contains(".with_name(app_id, app_id)"), "the window's app_id");
        assert!(src.contains(r#".with_title(format!("tridi — {}""#), "the title");
        let meta = include_str!("../../../../share/metainfo/io.github.rccnroll.tridi.metainfo.xml");
        assert!(meta.contains("<id>io.github.rccnroll.tridi</id>"), "the metainfo id");
        assert!(
            meta.contains(r#"<launchable type="desktop-id">io.github.rccnroll.tridi.desktop</launchable>"#),
            "the metainfo's desktop entry"
        );
    }
}

// }}}
