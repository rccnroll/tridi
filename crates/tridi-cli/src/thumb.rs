//! `tridi thumb IN OUT SIZE`: what Nautilus runs, inside its sandbox.

// ========================================== Imports ========================================== {{{

use eyre::WrapErr;
use std::{env, io, path::Path, time::Instant};

// }}}

// ========================================= Constants ========================================= {{{

/// The most a thumbnail may take: its heap and private maps (`RLIMIT_DATA`),
/// Mesa's included. The STEP helper inherits the same limit as its own (a
/// limit counts one process), so the two may take twice this together, and
/// can't raise it. Past it an allocation fails and that process dies, a
/// failed thumbnail; the desktop is unaffected.
///
/// Measured on a 16-core laptop at 512 pixels, Mesa iris and llvmpipe: a
/// thumbnail reads a budget of any model (a cloud's sample, a mesh welded,
/// a texture reduced), so its need doesn't grow with the file. STL, OBJ
/// and GLB of 5M and 20M triangles, a 50M-point cloud, a glTF with a
/// 16384 x 8192 texture and an 84 MB STEP assembly all render under 896
/// MiB; under 768 MiB llvmpipe (its threads and JIT, most of what is
/// reserved) fails some. 1.5 GiB leaves room for a machine with more cores.
const MEMORY_MAX: u64 = 3 << 29;

// }}}

// ========================================= Thumbnail ========================================= {{{

/// Draws `inp` into the PNG `out`, `size` pixels square, transparent where
/// nothing is drawn.
#[instrument]
pub fn thumb(inp: &Path, out: &Path, size: u32) -> eyre::Result<()> {
    let t0 = Instant::now();
    if let Err(e) = limit_memory() {
        warn!("cannot limit the thumbnailer's memory: {e}");
    }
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

/// `MEMORY_MAX` on this process and its children, and no core dump: a file
/// manager runs one thumbnailer per file, and an allocation that fails
/// aborts the process, which would otherwise dump its memory each time.
fn limit_memory() -> io::Result<()> {
    limit(libc::RLIMIT_CORE, 0)?;
    limit(libc::RLIMIT_DATA, MEMORY_MAX)
}

/// Lowers `resource` to `max`, for good: soft and hard limit both, never
/// above a hard limit already lower.
fn limit(resource: libc::__rlimit_resource_t, max: u64) -> io::Result<()> {
    let mut r = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: a valid rlimit to write
    if unsafe { libc::getrlimit(resource, &raw mut r) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let max = max.min(r.rlim_max);
    let r = libc::rlimit {
        rlim_cur: max,
        rlim_max: max,
    };
    // SAFETY: a valid rlimit to read
    if unsafe { libc::setrlimit(resource, &raw const r) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, process};

    // in a child: the limits are the whole process's
    #[test]
    fn past_the_limit_an_allocation_fails_and_nothing_is_dumped() {
        // SAFETY: the child only calls setrlimit/getrlimit, allocates and
        // leaves with _exit, all of it on its own copy of the memory
        let pid = unsafe { libc::fork() };
        if pid == 0 {
            let mut big: Vec<u8> = Vec::new();
            let refused = limit_memory().is_ok() && big.try_reserve(usize::try_from(MEMORY_MAX).unwrap()).is_err();
            let mut core = libc::rlimit { rlim_cur: 1, rlim_max: 1 };
            // SAFETY: a valid rlimit to write
            let no_core = unsafe { libc::getrlimit(libc::RLIMIT_CORE, &raw mut core) } == 0 && core.rlim_cur == 0;
            // SAFETY: leaves the child without running the parent's destructors
            unsafe { libc::_exit(i32::from(!(refused && no_core))) };
        }
        let mut status = 0;
        // SAFETY: the child just forked, a valid status to write
        assert_eq!(unsafe { libc::waitpid(pid, &raw mut status, 0) }, pid, "waitpid");
        assert!(
            libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0,
            "the limits are not set: {status}"
        );
    }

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
