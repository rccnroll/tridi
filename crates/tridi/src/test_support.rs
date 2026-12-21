//! Fixtures shared by the tests of several modules.

// ========================================== Imports ========================================== {{{

#[cfg(feature = "thumbnail")]
use glutin::api::egl::device::Device;
#[cfg(feature = "thumbnail")]
use std::sync::Once;
use std::{env, fs, path::PathBuf, process};

use crate::Cloud;

#[cfg(feature = "thumbnail")]
use crate::{
    math::{Camera, Viewport},
    render::{Scene, quiet_stderr},
};

// what render's tests take from camera/, which render/ itself never imports
#[cfg(feature = "thumbnail")]
pub(crate) use crate::camera::{
    project::unproject,
    views::{FOV, iso, set_ortho},
};

// }}}

// ========================================= Fixtures ========================================== {{{

pub fn tmp(name: &str, data: &[u8]) -> PathBuf {
    let dir = env::temp_dir().join(format!("tridi-test-{}", process::id()));
    fs::create_dir_all(&dir).unwrap();
    let p = dir.join(name);
    fs::write(&p, data).unwrap();
    p
}

/// A cloud of `points` alone, as a file without colors gives it.
pub fn cloud(points: Vec<[f32; 3]>) -> Cloud {
    let mut c = Cloud::default();
    c.points = points;
    c
}

pub fn close(a: [f32; 3], b: [f32; 3]) -> bool {
    a.iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum::<f32>().sqrt() < 1e-3
}

/// `scene` framed as its thumbnail is.
#[cfg(feature = "thumbnail")]
pub fn framed(scene: &Scene) -> impl Fn(Viewport) -> Camera + '_ {
    |vp| iso(&scene.bounds(), scene.up(), vp)
}

/// Headless GL on Mesa's llvmpipe from here on, GPU or not: the same
/// pixels everywhere, as in CI. Once, before any test opens EGL, which reads
/// the environment from C.
#[cfg(feature = "thumbnail")]
pub fn llvmpipe() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let software = quiet_stderr(Device::query_devices)
            .unwrap()
            .position(|d| d.extensions().contains("EGL_MESA_device_software"))
            .expect("no llvmpipe EGL device");
        // SAFETY: under the Once, before the tests that read it start EGL
        unsafe { env::set_var("TRIDI_EGL_DEVICE", software.to_string()) };
    });
}

// }}}
