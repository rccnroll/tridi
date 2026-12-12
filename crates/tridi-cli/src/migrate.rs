//! The one-time move to 3.3: the theme follows the desktop, and thumbnails
//! are transparent. Runs at viewer start and in `tridi theme`, never in
//! `tridi thumb` (which runs in a sandbox, for every file a manager lists).

// ========================================== Imports ========================================== {{{

use std::io::Write;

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
/// is logged and never stops the viewer. yazi's previews aren't deleted: its
/// plugin keys the cache differently (`yazi/main.lua`), so the old ones are
/// never read.
pub fn once(err: &mut dyn Write) {
    let Some(config) = desktop::xdg("XDG_CONFIG_HOME", ".config") else {
        return;
    };
    let marker = config.join(MARKER);
    if marker.exists() {
        return;
    }
    // first, so a config that can't be written to doesn't redo (and say) it
    // on every start
    if let Err(e) = desktop::write(&marker, "") {
        debug!("cannot write {}, the move to 3.3 is skipped: {e:#}", marker.display());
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
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::tests::{png, with_config};
    use std::fs;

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
    fn a_config_that_cant_be_written_changes_nothing() {
        use std::os::unix::fs::PermissionsExt;
        with_config(|dir| {
            desktop::write(&dir.join("tridi/theme"), "dark\n").unwrap();
            let normal = dir.join("cache/thumbnails/normal");
            fs::create_dir_all(&normal).unwrap();
            fs::write(normal.join("a.png"), png("file:///home/x/scan.pcd")).unwrap();
            let tridi = dir.join("tridi");
            fs::set_permissions(&tridi, fs::Permissions::from_mode(0o555)).unwrap();
            let mut err = Vec::new();
            once(&mut err);
            fs::set_permissions(&tridi, fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(String::from_utf8(err).unwrap(), "");
            assert!(normal.join("a.png").exists());
            assert_eq!(fs::read_to_string(dir.join("tridi/theme")).unwrap(), "dark\n");
        });
    }
}

// }}}
