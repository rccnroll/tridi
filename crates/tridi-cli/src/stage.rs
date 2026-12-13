//! `tridi generate --install-root ROOT`: the files every package installs,
//! staged under `ROOT/usr/share/` as they go on disk, so the packages copy one
//! tree instead of listing each file. Licenses, the `/etc` repository files
//! and the KDE plugin stay with each package: their paths differ per distro.

// ========================================== Imports ========================================== {{{

use clap::CommandFactory;
use clap_complete::Shell;
use eyre::WrapErr;
use std::{fs, os::unix::fs::symlink, path::Path};

// }}}

// ========================================= Constants ========================================= {{{

/// The files under `usr/share/` that come from the repository's `share/`.
const FILES: [(&str, &[u8]); 5] = [
    (
        "applications/io.github.rccnroll.tridi.desktop",
        include_bytes!("../share/applications/io.github.rccnroll.tridi.desktop"),
    ),
    ("mime/packages/tridi.xml", include_bytes!("../share/mime/packages/tridi.xml")),
    (
        "thumbnailers/tridi.thumbnailer",
        include_bytes!("../share/thumbnailers/tridi.thumbnailer"),
    ),
    (
        "metainfo/io.github.rccnroll.tridi.metainfo.xml",
        include_bytes!("../share/metainfo/io.github.rccnroll.tridi.metainfo.xml"),
    ),
    (
        "icons/hicolor/scalable/apps/io.github.rccnroll.tridi.svg",
        include_bytes!("../share/icons/hicolor/scalable/apps/io.github.rccnroll.tridi.svg"),
    ),
];

/// The pcd icon: the app's, under the mimetype's name, in hicolor and in each
/// Papirus size. GTK looks for every name of a file's icon, generic ones
/// included, in the current theme before hicolor, so without the Papirus
/// links Papirus users get its generic file icon.
const LINKS: [(&str, &str); 7] = [
    (
        "icons/hicolor/scalable/mimetypes/application-x-pcd.svg",
        "../apps/io.github.rccnroll.tridi.svg",
    ),
    ("icons/Papirus/16x16/mimetypes/application-x-pcd.svg", PAPIRUS),
    ("icons/Papirus/22x22/mimetypes/application-x-pcd.svg", PAPIRUS),
    ("icons/Papirus/24x24/mimetypes/application-x-pcd.svg", PAPIRUS),
    ("icons/Papirus/32x32/mimetypes/application-x-pcd.svg", PAPIRUS),
    ("icons/Papirus/48x48/mimetypes/application-x-pcd.svg", PAPIRUS),
    ("icons/Papirus/64x64/mimetypes/application-x-pcd.svg", PAPIRUS),
];
const PAPIRUS: &str = "../../../hicolor/scalable/apps/io.github.rccnroll.tridi.svg";

/// Where each shell's completions go, under `usr/share/`.
const COMPLETIONS: [(Shell, &str); 3] = [
    (Shell::Bash, "bash-completion/completions/tridi"),
    (Shell::Zsh, "zsh/site-functions/_tridi"),
    (Shell::Fish, "fish/vendor_completions.d/tridi.fish"),
];

const MAN: &str = "man/man1";

// }}}

// ========================================== Staging ========================================== {{{

/// Writes the man pages, the completions, the desktop entry, the mime type,
/// the thumbnailer, the metainfo and the icons under `root/usr/share/`. Into
/// a new or emptied root: the links are not replaced.
pub fn install_root(root: &Path) -> eyre::Result<()> {
    let share = root.join("usr/share");
    let man = share.join(MAN);
    write_man(&man)?;
    let completions = COMPLETIONS.map(|(sh, rel)| (rel, completion(sh)));
    for (rel, bytes) in FILES.into_iter().chain(completions.iter().map(|(rel, b)| (*rel, b.as_slice()))) {
        let p = share.join(rel);
        mkdir(parent(&p)?)?;
        fs::write(&p, bytes).wrap_err_with(|| format!("cannot write {}", p.display()))?;
    }
    for (rel, target) in LINKS {
        let p = share.join(rel);
        mkdir(parent(&p)?)?;
        symlink(target, &p).wrap_err_with(|| format!("cannot link {}", p.display()))?;
    }
    Ok(())
}

fn mkdir(dir: &Path) -> eyre::Result<()> {
    fs::create_dir_all(dir).wrap_err_with(|| format!("cannot create {}", dir.display()))
}

fn parent(p: &Path) -> eyre::Result<&Path> {
    p.parent().ok_or_else(|| eyre::eyre!("{} has no parent", p.display()))
}

/// The man pages, tridi.1 and one per subcommand, in `dir`.
fn write_man(dir: &Path) -> eyre::Result<()> {
    mkdir(dir)?;
    clap_mangen::generate_to(crate::Cli::command(), dir).wrap_err("cannot write the man pages")
}

/// `sh`'s completions for tridi.
fn completion(sh: Shell) -> Vec<u8> {
    let mut out = Vec::new();
    clap_complete::generate(sh, &mut crate::Cli::command(), "tridi", &mut out);
    out
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::BTreeMap, env, path::PathBuf, process};

    /// What a tree holds, by path under `top`: a file's bytes or a link's target.
    #[derive(Debug, PartialEq, Eq)]
    enum Node {
        File(Vec<u8>),
        Link(PathBuf),
    }

    /// Every file and link under `top`.
    fn walk(top: &Path, dir: &Path, nodes: &mut BTreeMap<PathBuf, Node>) {
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            let rel = p.strip_prefix(top).unwrap().to_path_buf();
            let meta = fs::symlink_metadata(&p).unwrap();
            if meta.is_symlink() {
                nodes.insert(rel, Node::Link(fs::read_link(&p).unwrap()));
                continue;
            }
            if meta.is_dir() {
                walk(top, &p, nodes);
            } else {
                nodes.insert(rel, Node::File(fs::read(&p).unwrap()));
            }
        }
    }

    #[test]
    fn install_root_mirrors_share() {
        let tmp = env::temp_dir().join(format!("tridi-stage-{}", process::id()));
        let root = tmp.join("root");
        let docs = tmp.join("docs");
        if tmp.exists() {
            fs::remove_dir_all(&tmp).unwrap(); // a failed run's
        }
        fs::create_dir_all(&root).unwrap();
        install_root(&root).unwrap();
        write_man(&docs).unwrap();

        let mut want = BTreeMap::new();
        let share = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../share");
        walk(&share, &share, &mut want);
        assert_eq!(want.len(), FILES.len(), "the repo's share/: {want:?}");
        for (rel, target) in LINKS {
            want.insert(PathBuf::from(rel), Node::Link(PathBuf::from(target)));
        }
        let mut generated = BTreeMap::new();
        walk(&docs, &docs, &mut generated);
        for (name, node) in generated {
            want.insert(Path::new(MAN).join(name), node);
        }
        for (sh, rel) in COMPLETIONS {
            want.insert(PathBuf::from(rel), Node::File(completion(sh)));
        }
        assert!(want.keys().any(|p| p.ends_with("man1/tridi-thumb.1")), "{want:?}");

        let usr = root.join("usr");
        let mut got = BTreeMap::new();
        walk(&root, &usr, &mut got);
        let got: BTreeMap<_, _> = got
            .into_iter()
            .map(|(p, n)| (p.strip_prefix("usr/share").unwrap().to_path_buf(), n))
            .collect();
        assert_eq!(got.keys().collect::<Vec<_>>(), want.keys().collect::<Vec<_>>(), "the staged paths");
        assert!(got == want, "the staged files' bytes and links' targets");
        for (rel, _) in LINKS {
            assert!(root.join("usr/share").join(rel).exists(), "{rel} points nowhere");
        }
        fs::remove_dir_all(tmp).unwrap();
    }
}

// }}}
