//! The desktop side: `tridi theme`, which switches the viewer and the
//! thumbnails together, and the thumbnail cache.
//!
//! The thumbnailer runs in Nautilus's sandbox, which sees neither `$HOME` nor
//! the session bus and clears the environment: the only way in is the `Exec=`
//! line of a `.thumbnailer` file, read outside the sandbox. So the theme is a
//! copy of the package's entry in `~/.local/share/thumbnailers/`, with
//! `--theme dark` for the dark one. The copy is written for light too: next
//! to f3d's entries in /usr/share, which also claim glb, stl and obj, which
//! one wins is down to directory order; the user's directory comes first.

// ========================================== Imports ========================================== {{{

use eyre::{OptionExt, WrapErr};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};
use tridi::{LIGHT, Theme};

use crate::{dolphin, tell, yazi};

// }}}

// ========================================= Constants ========================================= {{{

/// The package's thumbnailer entry, the one installed under /usr/share.
const ENTRY: &str = include_str!("../share/thumbnailers/tridi.thumbnailer");

/// The package's desktop entry: its `MimeType`= line is what we open.
const DESKTOP: &str = include_str!("../share/applications/io.github.rccnroll.tridi.desktop");

/// Our extensions: those whose cached thumbnails a theme switch (or an
/// install) throws away, and yazi's previews. Everything we draw, STEP
/// included, whose 1.0 thumbnails would otherwise stay forever.
const EXTS: [&str; 12] = [
    "pcd", "ply", "xyz", "xyzrgb", "pts", "glb", "gltf", "obj", "stl", "off", "step", "stp",
];

// }}}

// =========================================== Theme =========================================== {{{

/// `tridi theme [light|dark]`: without a name, prints the current one to
/// `out`.
pub fn command(name: Option<&str>, out: &mut dyn Write) -> eyre::Result<()> {
    let Some(name) = name else {
        tell(out, format_args!("{}", current().name));
        return Ok(());
    };
    let theme = Theme::by_name(name).ok_or_else(|| eyre::eyre!("unknown theme {name}: light or dark"))?;
    let cfg = config_file().ok_or_eyre("no $HOME")?;
    write(&cfg, &format!("{}\n", theme.name))?;
    install(theme)?;
    let cache = xdg("XDG_CACHE_HOME", ".cache").ok_or_eyre("no $HOME")?.join("thumbnails");
    let n = clear_thumbnails(&cache);
    tell(
        out,
        format_args!(
            "theme {}: viewer and thumbnails; {n} cached thumbnails cleared, Nautilus redraws them",
            theme.name
        ),
    );
    Ok(())
}

/// The viewer's theme: the one `tridi theme` saved, else light.
pub fn current() -> &'static Theme {
    config_file()
        .and_then(|p| fs::read_to_string(p).ok())
        .and_then(|s| Theme::by_name(s.trim()))
        .unwrap_or(&LIGHT)
}

/// After a package upgrade that changed our types, the user's copy of the
/// entry is stale: the viewer redoes the install when it sees that. Only for
/// users who ran `tridi theme`; an error is reported and the viewer opens
/// anyway.
/// The cached thumbnails go too: until now the new types were drawn by the
/// package's entry, which is the light theme.
/// Only the tridi the entry would run does it: pip's in a venv (a script
/// that runs the wheel's binary) or a build being worked on leave it alone.
/// yazi's and Dolphin's previews follow too, set up here when yazi came, or
/// Dolphin's list was saved, after `tridi theme`.
pub fn refresh() {
    let theme = current();
    let program = program();
    if !env::current_exe().is_ok_and(|exe| is_on_path(&program, &exe)) {
        debug!("not the tridi on PATH ({}): the thumbnailer entry stays", program.display());
        return;
    }
    // no copy of the entry: the user never ran `tridi theme`
    let Some(old) = override_file().and_then(|ovr| fs::read_to_string(ovr).ok()) else {
        return;
    };
    if old == entry(theme, &program) {
        file_managers(theme);
        return;
    }
    if let Err(e) = install(theme) {
        warn!("cannot update the thumbnailer entry: {e:#}");
    }
    if let Some(cache) = xdg("XDG_CACHE_HOME", ".cache") {
        clear_thumbnails(&cache.join("thumbnails"));
    }
}

/// The per-user half of the install, which the package can't do: our copy of
/// the thumbnailer entry, tridi as the default app for our types, and the
/// other file managers' previews.
fn install(theme: &Theme) -> eyre::Result<()> {
    let ovr = override_file().ok_or_eyre("no $HOME")?;
    write(&ovr, &entry(theme, &program()))?;
    file_managers(theme);
    let types = DESKTOP.lines().find_map(|l| l.strip_prefix("MimeType=")).unwrap_or("");
    let ok = Command::new("xdg-mime")
        .args(["default", "io.github.rccnroll.tridi.desktop"])
        .args(types.split(';').filter(|t| !t.is_empty()))
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        warn!("xdg-mime failed: tridi isn't the default app for our types");
    }
    Ok(())
}

/// The tridi the user's entry runs: the first on `PATH`, a path that
/// survives upgrades (/usr/bin/tridi, NixOS's /run/current-system/sw/bin/tridi)
/// where `current_exe` would give a versioned one under /nix/store.
fn program() -> PathBuf {
    on_path("tridi")
        .or_else(|| env::current_exe().ok())
        .unwrap_or_else(|| PathBuf::from("/usr/bin/tridi"))
}

/// The first `name` on `PATH`.
fn on_path(name: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    env::split_paths(&path).map(|d| d.join(name)).find(|f| f.is_file())
}

/// The previews of the file managers that don't read our thumbnailer entry
/// as it is: yazi's (`yazi.rs`), and Dolphin's list of thumbnailers
/// (`dolphin.rs`). A failure (a file that isn't what it should be, or a
/// read-only one from home-manager) is reported and changes nothing else.
fn file_managers(theme: &Theme) {
    set_up_yazi(theme);
    if let Some(rc) = xdg("XDG_CONFIG_HOME", ".config").map(|c| c.join("dolphinrc"))
        && let Err(e) = dolphin::enable(&rc)
    {
        warn!("cannot turn on Dolphin's previews: {e:#}");
    }
}

/// yazi's previews of our formats for `theme`, where yazi is installed or
/// configured: nobody without it gets a yazi.toml.
fn set_up_yazi(theme: &Theme) {
    let Some(dir) = env::var_os("YAZI_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(xdg("XDG_CONFIG_HOME", ".config")?.join("yazi")))
    else {
        return;
    };
    if !dir.is_dir() && on_path("yazi").is_none() {
        return;
    }
    if let Err(e) = yazi::install(&dir, theme, &EXTS) {
        warn!("cannot set up yazi's previews: {e:#}");
    }
}

/// Whether `program` (from `PATH`) is the running `exe`, links resolved.
fn is_on_path(program: &Path, exe: &Path) -> bool {
    matches!((fs::canonicalize(program), fs::canonicalize(exe)), (Ok(p), Ok(e)) if p == e)
}

/// The package's entry running `program`, with `--theme dark` added for the
/// dark theme.
// ponytail: a path with spaces breaks Exec=; quote it if someone installs there
fn entry(theme: &Theme, program: &Path) -> String {
    let e = ENTRY.replace("/usr/bin/tridi", &program.to_string_lossy());
    if theme.name == "dark" {
        e.replace(" thumb %i", " thumb --theme dark %i")
    } else {
        e
    }
}

// }}}

// ====================================== Thumbnail cache ====================================== {{{

/// Deletes the cached thumbnails of our formats under `dir` (a
/// `~/.cache/thumbnails`), failed attempts included; returns how many.
pub fn clear_thumbnails(dir: &Path) -> usize {
    let mut n = 0;
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(d) = dirs.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                dirs.push(p);
            } else if p.extension().is_some_and(|x| x == "png")
                && fs::read(&p).ok().and_then(|b| thumb_uri(&b)).is_some_and(|u| ours(&u))
                && fs::remove_file(&p).is_ok()
            {
                n += 1;
            }
        }
    }
    n
}

fn ours(uri: &str) -> bool {
    let ext = uri.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    EXTS.contains(&ext.as_str())
}

/// The `Thumb::URI` text chunk of a thumbnail PNG (freedesktop thumbnail spec).
fn thumb_uri(png: &[u8]) -> Option<String> {
    // after the signature, chunks: length, kind, data, CRC
    let mut rest = png.get(8..)?;
    while let Some((head, tail)) = rest.split_at_checked(8) {
        let (len, kind) = head.split_at_checked(4)?;
        let len = usize::try_from(u32::from_be_bytes(len.try_into().ok()?)).ok()?;
        let (data, tail) = tail.split_at_checked(len)?;
        if kind == b"tEXt"
            && let Some(uri) = data.strip_prefix(b"Thumb::URI\0")
        {
            return Some(String::from_utf8_lossy(uri).into_owned());
        }
        if kind == b"IEND" {
            break;
        }
        rest = tail.get(4..)?;
    }
    None
}

// }}}

// ========================================== Helpers ========================================== {{{

fn xdg(var: &str, fallback: &str) -> Option<PathBuf> {
    env::var_os(var)
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| Path::new(&h).join(fallback)))
}

fn config_file() -> Option<PathBuf> {
    Some(xdg("XDG_CONFIG_HOME", ".config")?.join("tridi/theme"))
}

fn override_file() -> Option<PathBuf> {
    Some(xdg("XDG_DATA_HOME", ".local/share")?.join("thumbnailers/tridi.thumbnailer"))
}

/// Writes `text` to `path`, making its directory first.
pub fn write(path: &Path, text: &str) -> eyre::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).wrap_err_with(|| format!("cannot create {}", dir.display()))?;
    }
    fs::write(path, text).wrap_err_with(|| format!("cannot write {}", path.display()))
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::unix::fs::symlink, process};
    use tridi::DARK;

    fn png(uri: &str) -> Vec<u8> {
        let mut b = b"\x89PNG\r\n\x1a\n".to_vec();
        let text = [b"Thumb::URI\0".as_slice(), uri.as_bytes()].concat();
        b.extend(u32::try_from(text.len()).unwrap().to_be_bytes());
        b.extend(b"tEXt");
        b.extend(&text);
        b.extend([0_u8; 4]); // CRC, not checked
        b.extend([0, 0, 0, 0]);
        b.extend(b"IEND");
        b.extend([0_u8; 4]);
        b
    }

    #[test]
    fn clears_only_our_thumbnails() {
        let dir = env::temp_dir().join(format!("tridi-thumbs-{}", process::id()));
        if dir.exists() {
            fs::remove_dir_all(&dir).unwrap();
        }
        for (sub, name, uri) in [
            ("normal", "a.png", "file:///home/x/scan.pcd"),
            ("large", "b.png", "file:///home/x/car%20body.GLB"),
            ("fail/gnome-thumbnail-factory", "c.png", "file:///home/x/part.step"),
            ("normal", "d.png", "file:///home/x/photo.jpg"),
        ] {
            fs::create_dir_all(dir.join(sub)).unwrap();
            fs::write(dir.join(sub).join(name), png(uri)).unwrap();
        }
        assert_eq!(clear_thumbnails(&dir), 3);
        assert!(dir.join("normal/d.png").exists(), "a photo's thumbnail must stay");
    }

    // pip's tridi in a venv (a script that execs the bundled binary) or a
    // cargo run must not take the thumbnailer over; NixOS's link to the
    // store must
    #[test]
    fn only_the_tridi_on_path_updates_the_entry() {
        let dir = env::temp_dir().join(format!("tridi-on-path-{}", process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (bin, script, link) = (dir.join("bin"), dir.join("script"), dir.join("link"));
        fs::write(&bin, b"").unwrap();
        fs::write(&script, b"").unwrap();
        if !link.exists() {
            symlink(&bin, &link).unwrap();
        }
        assert!(is_on_path(&link, &bin), "the link on PATH is this program");
        assert!(!is_on_path(&script, &bin), "another file on PATH");
        assert!(!is_on_path(&dir.join("gone"), &bin), "nothing there");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn dark_entry_only_adds_the_theme() {
        let usr = Path::new("/usr/bin/tridi");
        assert_eq!(entry(&LIGHT, usr), ENTRY);
        let d = entry(&DARK, usr);
        assert!(d.contains("Exec=/usr/bin/tridi thumb --theme dark %i %o %s"), "{d}");
        let mime = |s: &str| s.lines().find(|l| l.starts_with("MimeType=")).map(str::to_owned);
        assert_eq!(mime(&d), mime(ENTRY));
    }

    // NixOS: the package's /usr/bin path doesn't exist there
    #[test]
    fn entry_runs_the_installed_tridi() {
        let d = entry(&DARK, Path::new("/run/current-system/sw/bin/tridi"));
        assert!(d.contains("TryExec=/run/current-system/sw/bin/tridi\n"), "{d}");
        assert!(
            d.contains("Exec=/run/current-system/sw/bin/tridi thumb --theme dark %i %o %s"),
            "{d}"
        );
        assert!(!d.contains("/usr/bin"), "{d}");
    }

    // a type no package defines matches no file: Debian 12, Ubuntu 24.04 and
    // Fedora define only these, and ply, pts and off came from f3d's package
    #[test]
    fn every_type_has_a_definition() {
        let xml = include_str!("../share/mime/packages/tridi.xml");
        let system = ["model/gltf-binary", "model/gltf+json", "model/obj", "model/stl"];
        let types = ENTRY.lines().find_map(|l| l.strip_prefix("MimeType=")).unwrap();
        for t in types.split(';').filter(|t| !t.is_empty()) {
            assert!(
                system.contains(&t) || xml.contains(&format!(r#"<mime-type type="{t}">"#)),
                "{t} isn't in tridi.xml"
            );
        }
    }

    // the icons' symlinks point at the app icon: renaming it once left
    // them dangling, and the packages shipped them so
    #[test]
    fn share_has_no_dangling_link() {
        fn walk(dir: &Path) {
            for e in fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_symlink() {
                    assert!(p.exists(), "{} points nowhere", p.display());
                } else if p.is_dir() {
                    walk(&p);
                }
            }
        }
        walk(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../share")));
    }
}

// }}}
