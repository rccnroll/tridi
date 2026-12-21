//! A GL context with no window and no display, on the right GPU.

// ========================================== Imports ========================================== {{{

use glutin::{
    api::egl::{context::PossiblyCurrentContext, device::Device, display::Display},
    config::{ConfigSurfaceTypes, ConfigTemplateBuilder},
    context::{ContextApi, ContextAttributesBuilder, Version},
    prelude::*,
};
use std::{
    env, ptr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use three_d::{Context, context};

use super::{RenderError, RenderResult, quiet_stderr};

// }}}

// ========================================= Constants ========================================= {{{

/// Set by `pin_llvmpipe`: headless GL is on llvmpipe, whatever the
/// environment says.
static LLVMPIPE: AtomicBool = AtomicBool::new(false);

// }}}

// ========================================= Headless ========================================== {{{

/// What keeps a headless GL context alive.
pub(super) type KeepAlive = (PossiblyCurrentContext, Display);

/// GL context with no window and no display: EGL device + surfaceless.
/// The second value keeps the EGL context and display alive.
pub(super) fn headless() -> RenderResult<(Context, KeepAlive)> {
    quiet_stderr(open_headless)
}

fn open_headless() -> RenderResult<(Context, KeepAlive)> {
    let devs: Vec<Device> = devices()?.collect();
    // a GPU with a name that isn't NVIDIA (waking the dGPU costs ~2.7 s),
    // else llvmpipe; a device without a name is a node Mesa has no driver for
    let gpu = |d: &Device| {
        d.vendor().is_some_and(|v| !v.to_ascii_lowercase().contains("nvidia"))
            && !software(d)
            && !d.extensions().contains("EGL_NV_device_cuda")
    };
    let llvmpipe = || devs.iter().find(|d| software(d));
    let dev = if LLVMPIPE.load(Ordering::Relaxed) {
        llvmpipe()
    } else {
        match env::var("TRIDI_EGL_DEVICE").ok().and_then(|s| s.parse::<usize>().ok()) {
            Some(i) => devs.get(i),
            None => devs.iter().find(|d| gpu(d)).or_else(llvmpipe),
        }
    }
    .ok_or(RenderError::NoDevice)?;
    for (i, d) in devs.iter().enumerate() {
        let (vendor, name) = (d.vendor().unwrap_or("-"), d.name().unwrap_or("-"));
        debug!(used = ptr::eq(d, dev), software = software(d), "egl device {i}: {vendor} {name}");
    }
    // SAFETY: a device EGL itself listed, no native display
    let display = unsafe { Display::with_device(dev, None) }.map_err(|e| RenderError::Egl {
        step: "open the display",
        source: e.into(),
    })?;
    let tmpl = ConfigTemplateBuilder::new().with_surface_type(ConfigSurfaceTypes::empty()).build();
    // SAFETY: the display opened above
    let config = unsafe { display.find_configs(tmpl) }
        .map_err(|e| RenderError::Egl {
            step: "list the configs",
            source: e.into(),
        })?
        .next()
        .ok_or(RenderError::NoConfig)?;
    let attrs = ContextAttributesBuilder::new()
        .with_context_api(ContextApi::OpenGl(Some(Version::new(3, 3))))
        .build(None);
    // SAFETY: a config of this display, no window
    let gl_ctx = unsafe { display.create_context(&config, &attrs) }
        .map_err(|e| RenderError::Egl {
            step: "create a context",
            source: e.into(),
        })?
        .make_current_surfaceless()
        .map_err(|e| RenderError::Egl {
            step: "make the context current",
            source: e.into(),
        })?;
    // SAFETY: the context made current above, whose functions EGL returns
    let gl = unsafe { context::Context::from_loader_function_cstr(|s| display.get_proc_address(s)) };
    let ctx = Context::from_gl_context(Arc::new(gl)).map_err(|e| RenderError::Gl {
        step: "load GL",
        source: e.into(),
    })?;
    Ok((ctx, (gl_ctx, display)))
}

/// The machine's EGL devices.
fn devices() -> RenderResult<impl Iterator<Item = Device>> {
    Device::query_devices().map_err(|e| RenderError::Egl {
        step: "list the devices",
        source: e.into(),
    })
}

/// Whether `d` is Mesa's llvmpipe.
fn software(d: &Device) -> bool {
    d.extensions().contains("EGL_MESA_device_software")
}

// }}}

// ========================================= llvmpipe ========================================== {{{

/// For tests: headless GL on Mesa's llvmpipe from here on, GPU or not, the
/// same pixels everywhere, as in CI; `NoDevice` without it.
#[cfg_attr(not(test), expect(dead_code, reason = "the thumbnail tests'"))]
pub fn pin_llvmpipe() -> RenderResult<()> {
    if LLVMPIPE.load(Ordering::Relaxed) {
        return Ok(());
    }
    if !quiet_stderr(|| Ok(devices()?.any(|d| software(&d))))? {
        return Err(RenderError::NoDevice);
    }
    LLVMPIPE.store(true, Ordering::Relaxed);
    Ok(())
}

// }}}
