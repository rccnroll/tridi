//! `tridi thumb IN OUT SIZE`: what Nautilus runs, inside its sandbox.

// ========================================== Imports ========================================== {{{

use eyre::WrapErr;
use std::{env, path::Path, time::Instant};

// }}}

// ========================================= Thumbnail ========================================= {{{

/// Draws `inp` into the PNG `out`, `size` pixels square, transparent where
/// nothing is drawn.
#[instrument]
pub fn thumb(inp: &Path, out: &Path, size: u32) -> eyre::Result<()> {
    let t0 = Instant::now();
    // Nautilus's sandbox clears the environment: without this glvnd would
    // also load NVIDIA's EGL, even for a user who limited it to Mesa.
    // NixOS keeps Mesa's entry under /run/opengl-driver
    let mesa = [
        "/usr/share/glvnd/egl_vendor.d/50_mesa.json",
        "/run/opengl-driver/share/glvnd/egl_vendor.d/50_mesa.json",
    ]
    .into_iter()
    .find(|m| Path::new(m).exists());
    if env::var_os("__EGL_VENDOR_LIBRARY_FILENAMES").is_none()
        && let Some(mesa) = mesa
    {
        // SAFETY: single-threaded, and before EGL is loaded
        unsafe { env::set_var("__EGL_VENDOR_LIBRARY_FILENAMES", mesa) };
    }
    let t = tridi::thumbnail(inp, size).wrap_err_with(|| inp.display().to_string())?;
    if t.skipped > 0 {
        warn!("{}: {} solids skipped", inp.display(), t.skipped);
    }
    // PNG whatever `out` is called: yazi's cache files have no extension
    image::save_buffer_with_format(out, &t.rgba, size, size, image::ExtendedColorType::Rgba8, image::ImageFormat::Png)
        .wrap_err_with(|| format!("cannot write {}", out.display()))?;
    let elapsed_ms = u64::try_from(t0.elapsed().as_millis()).unwrap_or(u64::MAX);
    info!(elapsed_ms, "thumbnail written");
    Ok(())
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, process};

    // yazi's cache paths have no extension
    #[test]
    fn writes_png_without_extension() {
        let dir = env::temp_dir().join(format!("tridi-thumb-{}", process::id()));
        fs::create_dir_all(&dir).unwrap();
        let out = dir.join("cache-entry");
        let inp = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/data/rgb_ascii.pcd"));
        thumb(inp, &out, 64).unwrap();
        assert_eq!(&fs::read(&out).unwrap()[..8], b"\x89PNG\r\n\x1a\n");
    }
}

// }}}
