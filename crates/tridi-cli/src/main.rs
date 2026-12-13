//! tridi - minimal viewer for point clouds (pcd, ply, xyz, xyzrgb, pts) and
//! meshes (glb, gltf, obj, stl, off, ply with faces, step/stp).
//!
//!     tridi [--theme T] FILE [FILE ...]        window
//!     tridi thumb IN OUT SIZE                  PNG thumbnail, no window (for the file manager)
//!     tridi theme [auto|light|dark]            show or switch the viewer's theme
//!     tridi clear-thumbnails [DIR ...]         drop cached thumbnails of our formats
//!
//! T is `light` or `dark`, both Nord. The viewer uses the one `tridi theme`
//! saved; `auto`, the default, follows the desktop's light or dark setting.
//! Thumbnails are transparent and have no theme: `thumb` ignores `--theme`.
//!
//! In the window: left drag orbits, right or middle drag (or shift + left)
//! pans, the wheel zooms; R resets the view and the field of view, 1 3 7 9
//! set the front, right, top and iso views, + and - change the point size, a
//! click on a legend row turns its file off and on, ? or F1 lists the rest,
//! Q or Esc quits.
//!
//! With several files each cloud gets its own color, to tell them apart at a
//! glance; with a single file the cloud is colored by Z height. In both cases
//! only if the cloud doesn't already carry its own colors. Meshes keep their
//! materials.

// ======================================= Lint Settings ======================================= {{{

#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        reason = "a test may panic: that is its failure"
    )
)]

// }}}

// ======================================== Sub-modules ======================================== {{{

mod desktop;
mod dolphin;
mod migrate;
mod post_install;
mod stage;
mod thumb;
mod yazi;

// }}}

// ========================================== Imports ========================================== {{{

#[macro_use]
extern crate tracing;

use clap::{Args, CommandFactory, FromArgMatches, Parser};
use post_install::Install;
use std::{
    env,
    ffi::OsString,
    fmt,
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};
use tracing_subscriber::EnvFilter;
use tridi::Theme;

// }}}

// ========================================= Constants ========================================= {{{

const EXAMPLES: &str = "\
Examples:
  tridi scan.pcd                   open a point cloud
  tridi a.pcd b.pcd part.step      open several files, one color each
  tridi --theme dark model.glb     dark theme for this run only
  tridi theme dark                 keep the viewer dark (the default is auto: the desktop's)";

const FORMATS: &str = "\
Formats:
  point clouds  pcd, ply (no faces), xyz, xyzrgb, pts
  meshes        glb, gltf, obj, stl, off, ply (with faces)
  CAD           step, stp";

/// Environment, Files and Bugs: the end of the help.
const ENVIRONMENT: &str = "\
Environment:
  TRIDI_DEBUG=1    debug output: which GPU renders, how long things take
  TRIDI_LOG=info   a log filter instead (warnings only by default)

Files:
  ~/.config/tridi/theme
      the theme `tridi theme` saved (auto: the desktop's)
  ~/.local/share/thumbnailers/tridi.thumbnailer
      our thumbnailer entry, which wins over f3d's

Bugs: https://github.com/rccnroll/tridi/issues";

// }}}

// ======================================= Command line ======================================== {{{

#[derive(Parser)]
#[command(
    // the binary, not the package (tridi-cli): man pages, completions, --help
    name = "tridi",
    version,
    disable_help_subcommand = true,
    override_usage = "tridi [OPTIONS] FILE...\n       tridi [OPTIONS] <COMMAND>",
    about = "Viewer for point clouds and meshes, and their thumbnails in the file manager",
    after_help = after_help()
)]
struct Cli {
    /// Files to open together in one window
    #[arg(value_name = "FILE")]
    files: Vec<String>,
    /// Theme for this run, instead of the one `tridi theme` saved (`thumb` ignores it)
    #[arg(long, global = true, value_name = "THEME", value_parser = ["light", "dark"])]
    theme: Option<String>,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(clap::Subcommand)]
enum Cmd {
    /// Write a PNG thumbnail of IN to OUT, without a window (what the file manager runs)
    Thumb {
        /// The file to draw
        #[arg(value_name = "IN")]
        input: String,
        /// The PNG to write
        #[arg(value_name = "OUT")]
        output: String,
        /// Width and height in pixels
        #[arg(value_name = "SIZE", value_parser = clap::value_parser!(u32).range(1..=4096))]
        size: u32,
    },
    /// Show the viewer's theme, or switch it: auto follows the desktop
    Theme {
        /// The theme to switch to; without it, prints the current one
        #[arg(value_parser = ["auto", "light", "dark"])]
        name: Option<String>,
    },
    /// Drop the cached thumbnails of our formats (default ~/.cache/thumbnails)
    ClearThumbnails {
        /// Thumbnail cache directories
        dirs: Vec<PathBuf>,
    },
    /// Packaging: stage every file the packages install under ROOT/usr/share
    #[command(hide = true)]
    Generate {
        #[arg(long, value_name = "ROOT")]
        install_root: PathBuf,
    },
}

// Not in `Cmd`: clap_complete lists hidden subcommands, and the completions
// must not show this one.
/// Packaging: what the package hooks run once tridi is installed or upgraded
#[derive(clap::Args)]
struct PostInstall {
    /// The version upgraded from, as pacman or dpkg pass it
    #[arg(long, value_name = "VERSION")]
    upgrade_from: Option<String>,
    /// An upgrade from a version the package manager doesn't tell (RPM)
    #[arg(long, conflicts_with = "upgrade_from")]
    upgrade: bool,
}

impl PostInstall {
    const NAME: &str = "post-install";

    fn how(self) -> Install {
        match (self.upgrade_from, self.upgrade) {
            (Some(v), _) => Install::Upgrade(Some(v)),
            (None, true) => Install::Upgrade(None),
            (None, false) => Install::First,
        }
    }
}

/// What the command line asks: tridi's own commands, or the packages'.
enum Run {
    Cli(Cli),
    PostInstall(PostInstall),
}

/// `Cli` plus the hidden `post-install`, which the man pages and the
/// completions (made from `Cli` alone) don't know.
fn parse<I, T>(args: I) -> Result<Run, clap::Error>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let post_install = PostInstall::augment_args(clap::Command::new(PostInstall::NAME)).hide(true);
    let mut cmd = Cli::command().subcommand(post_install);
    let m = cmd.try_get_matches_from_mut(args)?;
    let run = match m.subcommand_matches(PostInstall::NAME) {
        Some(sub) => PostInstall::from_arg_matches(sub).map(Run::PostInstall),
        None => Cli::from_arg_matches(&m).map(Run::Cli),
    };
    run.map_err(|e| e.format(&mut cmd))
}

// }}}

// =========================================== Main ============================================ {{{

fn main() -> ExitCode {
    let run = parse(env::args_os()).unwrap_or_else(|e| e.exit());
    init_logging();
    let mut out = io::stdout();
    let cli = match run {
        Run::Cli(cli) => cli,
        Run::PostInstall(p) => {
            // never fails the package's install: errors are only logged
            post_install::run(&mut out, &p.how(), &post_install::caches());
            return ExitCode::SUCCESS;
        }
    };
    let r = match cli.cmd {
        Some(Cmd::Generate { install_root }) => stage::install_root(&install_root),
        // transparent, the same on any theme: an old entry's or yazi rule's
        // `--theme` still parses (it's global) and goes unused
        Some(Cmd::Thumb { input, output, size }) => thumb::thumb(&input, &output, size),
        Some(Cmd::Theme { name }) => {
            migrate::once(&mut io::stderr());
            desktop::command(name.as_deref(), &mut out)
        }
        Some(Cmd::ClearThumbnails { dirs }) => {
            let home = env::var_os("HOME").map(|h| Path::new(&h).join(".cache/thumbnails"));
            let dirs = if dirs.is_empty() { home.into_iter().collect() } else { dirs };
            let n: usize = dirs.iter().map(|d| desktop::clear_thumbnails(d)).sum();
            tell(&mut out, format_args!("{n} cached thumbnails cleared"));
            Ok(())
        }
        None if cli.files.is_empty() => {
            tell(&mut out, format_args!("{}", Cli::command().render_help()));
            return ExitCode::from(2);
        }
        None => {
            migrate::once(&mut io::stderr());
            desktop::refresh();
            // each file that failed was logged by the viewer
            let mut viewer = tridi::Viewer::new().files(&cli.files).output(Box::new(io::stdout()));
            // none: the viewer follows the desktop
            if let Some(t) = cli.theme.as_deref().and_then(Theme::by_name).or_else(desktop::current) {
                viewer = viewer.theme(t);
            }
            viewer.show().map(|_shown| ()).map_err(eyre::Report::new)
        }
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            // the whole chain on one line: "a.step: gave up tessellating after 15 s"
            eprintln!("[tridi] {e:#}");
            ExitCode::FAILURE
        }
    }
}

/// Logs to stderr, stdout being the user's: warnings by default,
/// `TRIDI_DEBUG=1` for debug, or a filter in `TRIDI_LOG` (`info`,
/// `tridi=debug`, ...).
fn init_logging() {
    let default = if env::var_os("TRIDI_DEBUG").is_some() { "debug" } else { "warn" };
    let filter = EnvFilter::try_from_env("TRIDI_LOG").unwrap_or_else(|_err| EnvFilter::new(default));
    tracing_subscriber::fmt()
        .with_writer(io::stderr)
        .with_env_filter(filter)
        .without_time()
        .with_target(false)
        .init();
}

// }}}

// ========================================== Helpers ========================================== {{{

/// The help's end: examples, formats, the window's keys, the environment.
fn after_help() -> String {
    format!("{EXAMPLES}\n\n{FORMATS}\n\n{}\n\n{ENVIRONMENT}", tridi::KEYS)
}

/// A line for the user on `out` (stdout): what tridi read, what it did.
pub fn tell(out: &mut dyn Write, line: fmt::Arguments) {
    #[expect(clippy::let_underscore_must_use, reason = "a closed stdout (a pipe to head) is no reason to stop")]
    let _ = writeln!(out, "{line}");
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, process};

    // old Nautilus entries and yazi rules still pass a theme to `thumb`
    #[test]
    fn thumb_accepts_old_theme_flag() {
        for a in [
            &["tridi", "thumb", "--theme", "dark", "a.pcd", "b.png", "64"][..],
            &["tridi", "thumb", "--theme=dark", "a.pcd", "b.png", "64"],
        ] {
            let cli = Cli::try_parse_from(a);
            assert!(
                matches!(
                    cli,
                    Ok(Cli {
                        cmd: Some(Cmd::Thumb { size: 64, .. }),
                        ..
                    })
                ),
                "{a:?}"
            );
        }
    }

    #[test]
    fn command_line() {
        Cli::command().debug_assert();
        // the thumbnailer entries' Exec lines, light and dark
        for a in [
            &["tridi", "thumb", "i", "o", "256"][..],
            &["tridi", "thumb", "--theme", "dark", "i", "o", "256"],
        ] {
            assert!(matches!(Cli::parse_from(a).cmd, Some(Cmd::Thumb { size: 256, .. })));
        }
        let c = Cli::parse_from(["tridi", "--theme", "dark", "a.pcd", "b.step"]);
        assert_eq!((c.files.len(), c.theme.as_deref()), (2, Some("dark")));
        assert!(Cli::try_parse_from(["tridi", "--help"]).is_err_and(|e| e.exit_code() == 0));
        assert!(Cli::try_parse_from(["tridi", "-x"]).is_err_and(|e| e.exit_code() == 2));
        // the help lists the keys ? and F1 show in the window
        assert!(
            Cli::command().render_long_help().to_string().contains(tridi::KEYS),
            "the keys in the help"
        );
    }

    #[test]
    fn generate_takes_only_install_root() {
        let g = |a: &[&str]| Cli::try_parse_from(["tridi", "generate"].iter().chain(a)).map(|c| c.cmd);
        assert!(matches!(g(&["--install-root", "r"]), Ok(Some(Cmd::Generate { .. }))));
        assert!(g(&[]).is_err(), "the root is required");
        assert!(g(&["d"]).is_err(), "no DIR form");
    }

    #[test]
    fn post_install_parses() {
        let how = |a: &[&str]| match parse(["tridi", "post-install"].iter().chain(a)) {
            Ok(Run::PostInstall(p)) => Some(p.how()),
            _ => None,
        };
        assert!(matches!(how(&[]), Some(Install::First)));
        assert!(matches!(how(&["--upgrade-from", "2.5.0-1"]), Some(Install::Upgrade(Some(v))) if v == "2.5.0-1"));
        assert!(matches!(how(&["--upgrade"]), Some(Install::Upgrade(None))));
        assert!(how(&["--upgrade", "--upgrade-from", "2.5.0-1"]).is_none(), "one or the other");
        assert!(matches!(parse(["tridi", "a.pcd"]), Ok(Run::Cli(c)) if c.files == ["a.pcd"]));
        assert!(matches!(
            parse(["tridi", "theme"]),
            Ok(Run::Cli(Cli {
                cmd: Some(Cmd::Theme { .. }),
                ..
            }))
        ));
    }

    #[test]
    fn post_install_is_hidden() {
        let dir = env::temp_dir().join(format!("tridi-hidden-{}", process::id()));
        stage::install_root(&dir).unwrap();
        let share = dir.join("usr/share");
        for f in [
            "bash-completion/completions/tridi",
            "zsh/site-functions/_tridi",
            "fish/vendor_completions.d/tridi.fish",
            "man/man1/tridi.1",
        ] {
            assert!(!fs::read_to_string(share.join(f)).unwrap().contains("post-install"), "{f}");
        }
        assert!(!share.join("man/man1/tridi-post-install.1").exists());
        assert!(!Cli::command().render_long_help().to_string().contains("post-install"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn generate_writes_what_the_packages_install() {
        let dir = env::temp_dir().join(format!("tridi-generate-{}", process::id()));
        let cli = Cli::parse_from(["tridi".as_ref(), "generate".as_ref(), "--install-root".as_ref(), dir.as_os_str()]);
        let root = match cli.cmd {
            Some(Cmd::Generate { install_root }) => Some(install_root),
            _ => None,
        };
        stage::install_root(&root.expect("generate")).unwrap();
        for f in [
            "man/man1/tridi.1",
            "man/man1/tridi-thumb.1",
            "man/man1/tridi-theme.1",
            "man/man1/tridi-clear-thumbnails.1",
            "bash-completion/completions/tridi",
            "zsh/site-functions/_tridi",
            "fish/vendor_completions.d/tridi.fish",
            "thumbnailers/tridi.thumbnailer",
            "applications/io.github.rccnroll.tridi.desktop",
        ] {
            assert!(dir.join("usr/share").join(f).is_file(), "{f}");
        }
        fs::remove_dir_all(dir).unwrap();
    }
}

// }}}
