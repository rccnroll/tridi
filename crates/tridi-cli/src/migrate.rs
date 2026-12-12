//! The one-time move to 3.3: the theme follows the desktop, and thumbnails
//! are transparent. Runs at viewer start and in `tridi theme`, never in
//! `tridi thumb` (which runs in a sandbox, for every file a manager lists).

// ========================================== Imports ========================================== {{{

use std::{fs, io::Write, path::PathBuf};

use crate::desktop;

// }}}

// ========================================= Constants ========================================= {{{

/// Its presence says the move was done.
const MARKER: &str = "tridi/migrated-3.3";

// }}}

// ========================================== Migrate ========================================== {{{

/// If the marker is missing: a saved `light|dark` becomes `auto` (said once
/// on `err`), the cached thumbnails and yazi's previews of our formats,
/// drawn on a background, are cleared, and the marker is written. A failure
/// is logged and never stops the viewer.
pub fn once(err: &mut dyn Write) {
    let Some(config) = desktop::xdg("XDG_CONFIG_HOME", ".config") else {
        return;
    };
    let marker = config.join(MARKER);
    if marker.exists() {
        return;
    }
    if let Some(theme) = desktop::current()
        && let Some(file) = desktop::config_file()
    {
        match desktop::write(&file, "auto\n") {
            Ok(()) => crate::tell(
                err,
                format_args!("tridi: the theme now follows the desktop; tridi theme {0} to keep {0}", theme.name),
            ),
            Err(e) => warn!("cannot move the saved theme to auto: {e:#}"),
        }
    }
    if let Some(cache) = desktop::xdg("XDG_CACHE_HOME", ".cache") {
        let n = desktop::clear_thumbnails(&cache.join("thumbnails"));
        debug!("{n} old thumbnails cleared");
    }
    clear_yazi();
    if let Err(e) = desktop::write(&marker, "") {
        warn!("cannot write {}: {e:#}", marker.display());
    }
}

/// Empties yazi's preview cache: its files are named by hash, so ours can't
/// be told from the rest, and it only holds previews yazi redraws.
fn clear_yazi() {
    let Some(dir) = yazi_cache_dir() else { return };
    let Ok(rd) = fs::read_dir(&dir) else { return };
    debug!(
        "clearing the whole yazi preview cache, {}: its files can't be told apart",
        dir.display()
    );
    for e in rd.flatten() {
        let p = e.path();
        let gone = if e.file_type().is_ok_and(|t| t.is_dir()) {
            fs::remove_dir_all(&p)
        } else {
            fs::remove_file(&p)
        };
        if let Err(e) = gone {
            warn!("cannot remove {}: {e}", p.display());
        }
    }
}

/// yazi's cache dir: `[preview] cache_dir` of its yazi.toml when set, else
/// `yazi` in the user's cache.
fn yazi_cache_dir() -> Option<PathBuf> {
    let set = desktop::yazi_config_dir()
        .and_then(|d| fs::read_to_string(d.join("yazi.toml")).ok())
        .and_then(|t| t.parse::<toml_edit::DocumentMut>().ok())
        .and_then(|doc| doc.get("preview")?.get("cache_dir")?.as_str().map(PathBuf::from))
        .filter(|p| !p.as_os_str().is_empty());
    set.or_else(|| Some(desktop::xdg("XDG_CACHE_HOME", ".cache")?.join("yazi")))
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::tests::{png, with_config};

    #[test]
    fn migrates_saved_dark_once() {
        with_config(|dir| {
            let theme = dir.join("tridi/theme");
            desktop::write(&theme, "dark\n").unwrap();
            let mut err = Vec::new();
            once(&mut err);
            assert_eq!(
                String::from_utf8(err).unwrap(),
                "tridi: the theme now follows the desktop; tridi theme dark to keep dark\n"
            );
            assert_eq!(fs::read_to_string(&theme).unwrap(), "auto\n");
            assert!(dir.join(MARKER).exists());
            // the user picks dark again: the second call leaves it alone
            desktop::write(&theme, "dark\n").unwrap();
            let mut err = Vec::new();
            once(&mut err);
            assert_eq!(String::from_utf8(err).unwrap(), "");
            assert_eq!(fs::read_to_string(&theme).unwrap(), "dark\n");
        });
    }

    #[test]
    fn keeps_auto_quietly() {
        with_config(|dir| {
            let mut err = Vec::new();
            once(&mut err);
            assert_eq!(String::from_utf8(err).unwrap(), "");
            assert!(!dir.join("tridi/theme").exists());
            assert!(dir.join(MARKER).exists());
        });
    }

    #[test]
    fn clears_old_thumbnails() {
        with_config(|dir| {
            let normal = dir.join("cache/thumbnails/normal");
            fs::create_dir_all(&normal).unwrap();
            fs::write(normal.join("a.png"), png("file:///home/x/scan.pcd")).unwrap();
            fs::write(normal.join("b.png"), png("file:///home/x/photo.png")).unwrap();
            once(&mut Vec::new());
            assert!(!normal.join("a.png").exists());
            assert!(normal.join("b.png").exists());
        });
    }

    #[test]
    fn clears_yazis_cache_where_its_config_says() {
        with_config(|dir| {
            let default = dir.join("cache/yazi");
            fs::create_dir_all(&default).unwrap();
            fs::write(default.join("hash1"), b"x").unwrap();
            once(&mut Vec::new());
            assert!(!default.join("hash1").exists());
            assert!(default.is_dir());

            fs::remove_file(dir.join(MARKER)).unwrap();
            let custom = dir.join("elsewhere");
            fs::create_dir_all(&custom).unwrap();
            fs::write(custom.join("hash2"), b"x").unwrap();
            fs::write(default.join("hash3"), b"x").unwrap();
            desktop::write(
                &dir.join("yazi/yazi.toml"),
                &format!("[preview]\ncache_dir = \"{}\"\n", custom.display()),
            )
            .unwrap();
            once(&mut Vec::new());
            assert!(!custom.join("hash2").exists());
            assert!(default.join("hash3").exists(), "the configured dir only");
        });
    }
}

// }}}
