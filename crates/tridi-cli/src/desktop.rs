//! The desktop side: `tridi theme`, the viewer's theme (`auto` follows the
//! desktop), and the thumbnail cache.
//!
//! The thumbnailer runs in Nautilus's sandbox, which sees neither `$HOME` nor
//! the session bus and clears the environment: the only way in is the `Exec=`
//! line of a `.thumbnailer` file, read outside the sandbox. Thumbnails are
//! transparent and the same on any theme, so the entry carries none. The
//! user's copy of it in `~/.local/share/thumbnailers/` exists for one reason:
//! next to f3d's entries in /usr/share, which also claim glb, stl and obj,
//! which one wins is down to directory order; the user's directory comes
//! first.

// ========================================== Imports ========================================== {{{

use eyre::{OptionExt, WrapErr};
use std::{
    env,
    ffi::OsStr,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
};
use tridi::{Folder, Theme};

use crate::{dolphin, tell, yazi};

// }}}

// ========================================= Constants ========================================= {{{

/// The package's thumbnailer entry, the one installed under /usr/share.
const ENTRY: &str = include_str!("../share/thumbnailers/tridi.thumbnailer");

/// The package's desktop entry: its `MimeType`= line is what we open.
const DESKTOP: &str = include_str!("../share/applications/io.github.rccnroll.tridi.desktop");

/// Our extensions: those whose cached thumbnails are ours to clear, and
/// yazi's previews. Everything we draw, STEP
/// included, whose 1.0 thumbnails would otherwise stay forever.
pub const EXTS: [&str; 12] = [
    "pcd", "ply", "xyz", "xyzrgb", "pts", "glb", "gltf", "obj", "stl", "off", "step", "stp",
];

/// How much of a cached thumbnail is read for its `Thumb::URI`: the text
/// chunks come before the image data, within the first few hundred bytes.
const THUMB_HEAD: u64 = 64 * 1024;

// }}}

// =========================================== Theme =========================================== {{{

/// `tridi theme [auto|light|dark]`: without a name, prints the current one to
/// `out`; `auto` also says what the desktop is now.
pub fn command(name: Option<&str>, out: &mut dyn Write) -> eyre::Result<()> {
    let Some(name) = name else {
        match current() {
            Some(theme) => tell(out, format_args!("{}", theme.name)),
            None => tell(out, format_args!("auto ({})", tridi::desktop_theme().name)),
        }
        return Ok(());
    };
    if name != "auto" && Theme::by_name(name).is_none() {
        eyre::bail!("unknown theme {name}: auto, light or dark");
    }
    let cfg = config_file().ok_or_eyre("no $HOME")?;
    write(&cfg, &format!("{name}\n"))?;
    install(&program())?;
    tell(
        out,
        format_args!(
            "theme {name}: {}",
            if name == "auto" {
                "the viewer follows the desktop"
            } else {
                "the viewer"
            }
        ),
    );
    Ok(())
}

/// The theme `tridi theme` saved: `None` is auto (no file, `auto`, or a file
/// that can't be read), which the viewer resolves from the desktop.
pub fn current() -> Option<&'static Theme> {
    let text = fs::read_to_string(config_file()?).ok()?;
    Theme::by_name(text.trim())
}

/// After a package upgrade that changed our types, or an old copy that still
/// carries a theme, the user's copy of the entry is stale: the viewer redoes
/// the install when it sees that. Only for users who ran `tridi theme`; an
/// error is reported and the viewer opens anyway.
/// The cached thumbnails go too: the old ones were drawn on a background.
/// Only the tridi the entry would run does it: pip's in a venv (a script
/// that runs the wheel's binary) or a build being worked on leave it alone.
/// yazi's and Dolphin's previews follow too, set up here when yazi came, or
/// Dolphin's list was saved, after `tridi theme`.
pub fn refresh() {
    let program = program();
    if !env::current_exe().is_ok_and(|exe| is_on_path(&program, &exe)) {
        debug!("not the tridi on PATH ({}): the thumbnailer entry stays", program.display());
        return;
    }
    refresh_for(&program);
}

/// `refresh` once `program` is known to be the tridi on PATH, running.
fn refresh_for(program: &Path) {
    // no copy of the entry: the user never ran `tridi theme`
    let Some(old) = override_file().and_then(|ovr| fs::read_to_string(ovr).ok()) else {
        return;
    };
    if old == entry(program) {
        file_managers();
        return;
    }
    if let Err(e) = install(program) {
        warn!("cannot update the thumbnailer entry: {e:#}");
    }
    if let Some(cache) = xdg("XDG_CACHE_HOME", ".cache") {
        clear_thumbnails(&cache.join("thumbnails"));
    }
}

/// The per-user half of the install, which the package can't do: our copy of
/// the thumbnailer entry, running `program`, tridi as the default app for our
/// types, and the other file managers' previews.
fn install(program: &Path) -> eyre::Result<()> {
    let ovr = override_file().ok_or_eyre("no $HOME")?;
    write(&ovr, &entry(program))?;
    file_managers();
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
fn file_managers() {
    set_up_yazi();
    if let Some(rc) = xdg("XDG_CONFIG_HOME", ".config").map(|c| c.join("dolphinrc"))
        && let Err(e) = dolphin::enable(&rc)
    {
        warn!("cannot turn on Dolphin's previews: {e:#}");
    }
}

/// yazi's previews of our formats, where yazi is installed or
/// configured: nobody without it gets a yazi.toml.
fn set_up_yazi() {
    let Some(dir) = yazi_config_dir() else {
        return;
    };
    if !dir.is_dir() && on_path("yazi").is_none() {
        return;
    }
    if let Err(e) = yazi::install(&dir, &EXTS) {
        warn!("cannot set up yazi's previews: {e:#}");
    }
}

/// Whether `program` (from `PATH`) is the running `exe`, links resolved.
fn is_on_path(program: &Path, exe: &Path) -> bool {
    matches!((fs::canonicalize(program), fs::canonicalize(exe)), (Ok(p), Ok(e)) if p == e)
}

/// The package's entry running `program`.
// ponytail: a path with spaces breaks Exec=; quote it if someone installs there
fn entry(program: &Path) -> String {
    ENTRY.replace("/usr/bin/tridi", &program.to_string_lossy())
}

// }}}

// ====================================== Thumbnail cache ====================================== {{{

/// Deletes the cached thumbnails of our formats under `dir` (a
/// `~/.cache/thumbnails`), failed attempts included; returns how many.
pub fn clear_thumbnails(dir: &Path) -> usize {
    let mut n = 0;
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(d) = dirs.pop() {
        let (Ok(rd), Ok(folder)) = (fs::read_dir(&d), Folder::open(&d)) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                dirs.push(p);
            } else if p.extension().is_some_and(|x| x == "png") && clear(&folder, &e.file_name()) {
                n += 1;
            }
        }
    }
    n
}

/// Deletes `name` in `folder` if it's our thumbnail. Checked and deleted
/// through the folder held, never by path: a user who swaps the folder for a
/// link in between can't point root's delete at someone else's files.
fn clear(folder: &Folder, name: &OsStr) -> bool {
    head(folder, name).and_then(|b| thumb_uri(&b)).is_some_and(|u| ours(&u)) && folder.remove(name).is_ok()
}

/// The first `THUMB_HEAD` bytes of `name` in `folder`, if it's a regular
/// file: not a link (root follows none of a user's), a device or a pipe,
/// which are looked at and never opened (`Folder::open_file`).
fn head(folder: &Folder, name: &OsStr) -> Option<Vec<u8>> {
    let f = folder.open_file(Path::new(name)).ok()?;
    let mut b = Vec::new();
    f.take(THUMB_HEAD).read_to_end(&mut b).ok()?;
    Some(b)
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

pub fn xdg(var: &str, fallback: &str) -> Option<PathBuf> {
    env::var_os(var)
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| Path::new(&h).join(fallback)))
}

/// yazi's config dir: `$YAZI_CONFIG_HOME`, else `yazi` in the user's config.
pub fn yazi_config_dir() -> Option<PathBuf> {
    env::var_os("YAZI_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(xdg("XDG_CONFIG_HOME", ".config")?.join("yazi")))
}

pub fn config_file() -> Option<PathBuf> {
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
pub mod tests {
    use super::*;
    use std::{
        ffi::OsString,
        fs::OpenOptions,
        iter::once,
        os::unix::fs::{PermissionsExt, symlink},
        process,
        sync::{Mutex, PoisonError, mpsc},
        thread,
        time::{Duration, SystemTime},
    };
    use tridi::DARK;

    pub fn png(uri: &str) -> Vec<u8> {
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

    // `post-install` runs this as root on every user's cache: a pipe there
    // must not block it (and the package manager's lock with it), nor may it
    // follow a link (to /dev/zero, or another user's files)
    #[test]
    fn clearing_skips_pipes_and_links() {
        let dir = env::temp_dir().join(format!("tridi-thumbs-fifo-{}", process::id()));
        if dir.exists() {
            fs::remove_dir_all(&dir).unwrap();
        }
        fs::create_dir_all(dir.join("normal")).unwrap();
        fs::write(dir.join("normal/ours.png"), png("file:///home/x/scan.pcd")).unwrap();
        let ok = Command::new("mkfifo").arg(dir.join("normal/pipe.png")).status().unwrap();
        assert!(ok.success(), "mkfifo");
        symlink(dir.join("normal/ours.png"), dir.join("normal/link.png")).unwrap();
        let (tx, rx) = mpsc::channel();
        let d = dir.clone();
        thread::spawn(move || tx.send(clear_thumbnails(&d)));
        let n = rx.recv_timeout(Duration::from_secs(5));
        assert_eq!(n, Ok(1), "only the regular file is cleared, without blocking");
        assert!(dir.join("normal/link.png").is_symlink(), "the link stays");
        fs::remove_dir_all(dir).unwrap();
    }

    // the file checked is the file deleted: once root has read a thumbnail
    // through the held folder, the user swapping that folder for a link
    // (to another user's files) can't redirect the delete
    #[test]
    fn clearing_deletes_in_the_folder_it_checked() {
        let dir = env::temp_dir().join(format!("tridi-thumbs-swap-{}", process::id()));
        if dir.exists() {
            fs::remove_dir_all(&dir).unwrap();
        }
        let (normal, moved, other) = (dir.join("normal"), dir.join("moved"), dir.join("other"));
        fs::create_dir_all(&normal).unwrap();
        fs::create_dir_all(&other).unwrap();
        fs::write(normal.join("secret.png"), png("file:///home/x/scan.stl")).unwrap();
        fs::write(other.join("secret.png"), "someone else's").unwrap();
        let folder = Folder::open(&normal).unwrap();
        fs::rename(&normal, &moved).unwrap();
        symlink(&other, &normal).unwrap();
        assert!(clear(&folder, OsStr::new("secret.png")), "ours, cleared");
        assert!(other.join("secret.png").exists(), "the delete followed the link");
        assert!(!moved.join("secret.png").exists(), "the file checked is deleted");
        fs::remove_dir_all(dir).unwrap();
    }

    // a pipe in a cache is looked at, never opened: the open alone would wake
    // whoever waits to write to it
    #[test]
    fn clearing_never_opens_a_pipe() {
        let dir = env::temp_dir().join(format!("tridi-thumbs-writer-{}", process::id()));
        if dir.exists() {
            fs::remove_dir_all(&dir).unwrap();
        }
        fs::create_dir_all(&dir).unwrap();
        let pipe = dir.join("pipe.png");
        assert!(Command::new("mkfifo").arg(&pipe).status().unwrap().success(), "mkfifo");
        // a writer waits in open() until the pipe has a reader
        let (tx, rx) = mpsc::channel();
        let p = pipe.clone();
        let writer = thread::spawn(move || {
            tx.send("ready").unwrap();
            let _w = OpenOptions::new().write(true).open(&p).unwrap();
            tx.send("woken").unwrap();
        });
        assert_eq!(rx.recv().unwrap(), "ready", "the writer started");
        thread::sleep(Duration::from_millis(200));
        assert_eq!(clear_thumbnails(&dir), 0, "nothing of ours");
        assert!(rx.recv_timeout(Duration::from_millis(500)).is_err(), "the pipe was opened");
        // let the writer go: a reader meets it in open()
        let _r = fs::File::open(&pipe).unwrap();
        writer.join().unwrap();
        fs::remove_dir_all(dir).unwrap();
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
    fn entry_has_no_theme() {
        let e = entry(Path::new("/usr/bin/tridi"));
        assert_eq!(e, ENTRY);
        assert!(!e.contains("--theme"), "{e}");
    }

    // NixOS: the package's /usr/bin path doesn't exist there
    #[test]
    fn entry_runs_the_installed_tridi() {
        let d = entry(Path::new("/run/current-system/sw/bin/tridi"));
        assert!(d.contains("TryExec=/run/current-system/sw/bin/tridi\n"), "{d}");
        assert!(d.contains("Exec=/run/current-system/sw/bin/tridi thumb %i %o %s"), "{d}");
        assert!(!d.contains("/usr/bin") && !d.contains("--theme"), "{d}");
    }

    /// Puts the environment back when dropped, a panic in the test included.
    struct Restore(Vec<(&'static str, Option<OsString>)>);

    impl Drop for Restore {
        fn drop(&mut self) {
            for (k, v) in self.0.drain(..) {
                // SAFETY: with_config holds LOCK while this guard lives
                unsafe {
                    match v {
                        Some(v) => env::set_var(k, v),
                        None => env::remove_var(k),
                    }
                }
            }
        }
    }

    /// Runs `f` with HOME, the XDG and yazi directories in a fresh temp dir,
    /// and a stub `xdg-mime` first on PATH that records its arguments in
    /// `xdg-mime.log` there: no test touches the real config or mime
    /// defaults. One test at a time: the environment is the process's.
    pub fn with_config<T>(f: impl FnOnce(&Path) -> T) -> T {
        static LOCK: Mutex<()> = Mutex::new(());
        let _guard = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let dir = env::temp_dir().join(format!("tridi-theme-cfg-{}", process::id()));
        if dir.exists() {
            fs::remove_dir_all(&dir).unwrap();
        }
        let bin = dir.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let stub = bin.join("xdg-mime");
        fs::write(
            &stub,
            format!("#!/bin/sh\necho \"$@\" >> '{}'\n", dir.join("xdg-mime.log").display()),
        )
        .unwrap();
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
        let path = env::join_paths(once(bin).chain(env::var_os("PATH").iter().flat_map(env::split_paths))).unwrap();
        let vars = [
            "HOME",
            "PATH",
            "XDG_CONFIG_HOME",
            "XDG_CACHE_HOME",
            "XDG_DATA_HOME",
            "YAZI_CONFIG_HOME",
        ];
        let _restore = Restore(vars.into_iter().map(|k| (k, env::var_os(k))).collect());
        // SAFETY: every test that touches the environment holds LOCK
        unsafe {
            env::set_var("HOME", &dir);
            env::set_var("PATH", path);
            env::set_var("XDG_CONFIG_HOME", &dir);
            env::set_var("XDG_CACHE_HOME", dir.join("cache"));
            env::set_var("XDG_DATA_HOME", dir.join("data"));
            env::set_var("YAZI_CONFIG_HOME", dir.join("yazi"));
        }
        let r = f(&dir);
        fs::remove_dir_all(&dir).unwrap();
        r
    }

    /// Every file under `dir`: its path, bytes and modification time.
    fn files(dir: &Path) -> Vec<(PathBuf, Vec<u8>, SystemTime)> {
        let mut all = vec![];
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                all.extend(files(&p));
            } else {
                all.push((p.clone(), fs::read(&p).unwrap(), fs::metadata(&p).unwrap().modified().unwrap()));
            }
        }
        all.sort();
        all
    }

    /// Back-dates every file under `dir`: a rewrite, same bytes or not, shows.
    fn backdate(dir: &Path) {
        for (p, ..) in files(dir) {
            let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
            fs::File::options().write(true).open(p).unwrap().set_modified(old).unwrap();
        }
    }

    // at every start of the viewer: a stale entry is rewritten and the old
    // thumbnails go; a current one, or none, leaves every file as it was
    #[test]
    fn refresh_rewrites_only_a_stale_entry() {
        with_config(|dir| {
            let program = Path::new("/usr/bin/tridi");
            let (ovr, thumb) = (override_file().unwrap(), dir.join("cache/thumbnails/normal/a.png"));
            write(&ovr, "stale\n").unwrap();
            write(&dir.join("dolphinrc"), "[PreviewSettings]\nPlugins=imagethumbnail\n").unwrap();
            fs::create_dir_all(dir.join("yazi")).unwrap();
            fs::create_dir_all(thumb.parent().unwrap()).unwrap();
            fs::write(&thumb, png("file:///home/x/scan.pcd")).unwrap();
            refresh_for(program);
            assert_eq!(fs::read_to_string(&ovr).unwrap(), entry(program), "the stale entry is rewritten");
            assert!(!thumb.exists(), "the old thumbnails go");
            assert!(
                fs::read_to_string(dir.join("dolphinrc")).unwrap().contains("tridi"),
                "Dolphin's list"
            );
            assert!(dir.join("yazi/yazi.toml").exists(), "yazi's rules");

            fs::write(&thumb, png("file:///home/x/scan.pcd")).unwrap();
            fs::remove_file(dir.join("xdg-mime.log")).unwrap();
            backdate(dir);
            let before = files(dir);
            refresh_for(program);
            assert_eq!(files(dir), before, "a current entry changes no file");

            fs::remove_file(&ovr).unwrap();
            let before = files(dir);
            refresh_for(program);
            assert_eq!(files(dir), before, "without an entry (no `tridi theme`) nothing is written");
        });
    }

    #[test]
    fn current_reads_auto() {
        with_config(|dir| {
            assert!(current().is_none(), "no file: auto");
            write(&dir.join("tridi/theme"), "auto\n").unwrap();
            assert!(current().is_none());
            write(&dir.join("tridi/theme"), "dark\n").unwrap();
            assert_eq!(current().map(|t| t.name), Some(DARK.name));
        });
    }

    #[test]
    fn theme_command_accepts_auto() {
        with_config(|dir| {
            let mut out = Vec::new();
            command(Some("auto"), &mut out).unwrap();
            assert!(String::from_utf8(out).unwrap().starts_with("theme auto"));
            assert_eq!(fs::read_to_string(dir.join("tridi/theme")).unwrap(), "auto\n");
            assert!(command(Some("blue"), &mut Vec::new()).is_err());
            // the stub ran, not the real xdg-mime
            assert!(
                fs::read_to_string(dir.join("xdg-mime.log"))
                    .unwrap()
                    .starts_with("default io.github.rccnroll.tridi.desktop")
            );
        });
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
