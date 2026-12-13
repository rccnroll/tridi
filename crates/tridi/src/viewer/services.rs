//! What the window asks of the OS: the clipboard, the screenshot's file and
//! the local time it's named by, and the note that says how they went.

// ========================================== Imports ========================================== {{{

use std::{
    env, mem,
    path::{Path, PathBuf},
    ptr,
    time::{Duration, Instant},
};

// }}}

// ========================================= Constants ========================================= {{{

/// How long the note of a copy, a paste or a screenshot stays.
const COPIED_FOR: Duration = Duration::from_secs(2);

// }}}

// ========================================== Services ========================================= {{{

/// The clipboard, made at the first use and kept, and the note of the last
/// copy, paste or screenshot.
#[derive(Default)]
pub(crate) struct Services {
    /// made at the first copy, and kept: on X11 what's copied goes with it
    clipboard: Option<arboard::Clipboard>,
    /// when the last note was set, and what it says
    note: Option<(Instant, String)>,
}

impl Services {
    /// `text` to the clipboard; the note says `done` for a while, or why not.
    pub(crate) fn copy(&mut self, text: String, done: String) {
        let said = match self.clipboard().map(|c| c.set_text(text)) {
            Some(Ok(())) => done,
            Some(Err(e)) => {
                warn!("cannot copy: {e}");
                "cannot copy".to_owned()
            }
            None => "no clipboard".to_owned(),
        };
        self.note(said);
    }

    /// The clipboard's text; `None`, and a note that says so, if there is
    /// no clipboard or no text in it.
    pub(crate) fn paste(&mut self) -> Option<String> {
        match self.clipboard().map(arboard::Clipboard::get_text) {
            Some(Ok(text)) => Some(text),
            Some(Err(_)) => {
                self.note("not a view".to_owned());
                None
            }
            None => {
                self.note("no clipboard".to_owned());
                None
            }
        }
    }

    /// `s` shown from now, for a while.
    pub(crate) fn note(&mut self, s: String) {
        self.note = Some((Instant::now(), s));
    }

    /// The note, if it's still up, and when it goes.
    pub(crate) fn current(&mut self) -> Option<(Instant, &str)> {
        self.note = self.note.take().filter(|(t, _)| t.elapsed() < COPIED_FOR);
        self.note.as_ref().map(|(t, s)| (*t + COPIED_FOR, s.as_str()))
    }

    /// F12's picture, `width` by `height` pixels top row first, saved as a
    /// PNG where `screenshot_path` says: its path, and a note.
    pub(crate) fn save_shot(&mut self, pixels: &[[u8; 4]], width: u32, height: u32) -> Option<PathBuf> {
        let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        let pictures = env::var_os("XDG_PICTURES_DIR").or_else(|| env::var_os("HOME")).map(PathBuf::from);
        let path = screenshot_path(&cwd, pictures.as_deref(), local_now());
        // the window is opaque: no alpha
        let rgb: Vec<u8> = pixels.iter().flat_map(|&[r, g, b, _]| [r, g, b]).collect();
        let saved = image::save_buffer_with_format(&path, &rgb, width, height, image::ExtendedColorType::Rgb8, image::ImageFormat::Png);
        match saved {
            Ok(()) => {
                let name = path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                self.note(format!("saved {name}"));
                Some(path)
            }
            Err(e) => {
                warn!("cannot save {}: {e}", path.display());
                self.note("cannot save the screenshot".to_owned());
                None
            }
        }
    }

    /// The clipboard, made the first time: on X11 what's copied goes with it.
    fn clipboard(&mut self) -> Option<&mut arboard::Clipboard> {
        if self.clipboard.is_none() {
            self.clipboard = arboard::Clipboard::new().map_err(|e| warn!("no clipboard: {e}")).ok();
        }
        self.clipboard.as_mut()
    }
}

// }}}

// ========================================== Helpers ========================================== {{{

/// Where F12 saves: `tridi-YYYYMMDD-HHMMSS.png` at `now` (local time: year,
/// month, day, hours, minutes, seconds), in `cwd`; in `pictures` when `cwd`
/// is `/` (a launcher's), where nobody looks and nobody may write.
pub(crate) fn screenshot_path(cwd: &Path, pictures: Option<&Path>, now: (i32, u32, u32, u32, u32, u32)) -> PathBuf {
    let (year, month, day, hour, min, sec) = now;
    let dir = match pictures {
        Some(pictures) if cwd == Path::new("/") => pictures,
        _ => cwd,
    };
    dir.join(format!("tridi-{year:04}{month:02}{day:02}-{hour:02}{min:02}{sec:02}.png"))
}

/// The local time now: year, month, day, hours, minutes, seconds; zeros if
/// the C library can't tell.
fn local_now() -> (i32, u32, u32, u32, u32, u32) {
    // SAFETY: time(NULL) only returns the time; localtime_r writes into our
    // own tm (a plain C struct, all zeros a valid value) and keeps no pointer
    let tm = unsafe {
        let t = libc::time(ptr::null_mut());
        let mut tm: libc::tm = mem::zeroed();
        if libc::localtime_r(&raw const t, &raw mut tm).is_null() {
            return (0, 0, 0, 0, 0, 0);
        }
        tm
    };
    let u = |v: libc::c_int| u32::try_from(v).unwrap_or(0);
    (
        tm.tm_year + 1900,
        u(tm.tm_mon + 1),
        u(tm.tm_mday),
        u(tm.tm_hour),
        u(tm.tm_min),
        u(tm.tm_sec),
    )
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;

    // F12's file: in the current directory, or the pictures' from `/`
    #[test]
    fn screenshot_name_and_place() {
        let t = (2026, 12, 10, 9, 5, 3);
        assert_eq!(
            screenshot_path(Path::new("/home/r/scans"), None, t),
            Path::new("/home/r/scans/tridi-20261210-090503.png")
        );
        assert_eq!(
            screenshot_path(Path::new("/"), Some(Path::new("/home/r/Pictures")), t),
            Path::new("/home/r/Pictures/tridi-20261210-090503.png")
        );
    }
}

// }}}
