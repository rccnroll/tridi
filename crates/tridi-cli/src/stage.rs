//! `tridi generate --install-root ROOT`: the files every package installs,
//! staged under `ROOT/usr/share/` as they go on disk, so the packages copy one
//! tree instead of listing each file. Licenses, the `/etc` repository files
//! and the KDE plugin stay with each package: their paths differ per distro.

// ========================================== Imports ========================================== {{{

use clap::CommandFactory;
use clap_complete::Shell;
use eyre::WrapErr;
use std::{
    fs, io,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
};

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

/// Where each completion `write_docs` writes goes, under `usr/share/`.
const COMPLETIONS: [(&str, &str); 3] = [
    ("tridi.bash", "bash-completion/completions/tridi"),
    ("_tridi", "zsh/site-functions/_tridi"),
    ("tridi.fish", "fish/vendor_completions.d/tridi.fish"),
];

const MAN: &str = "man/man1";

// }}}

// ========================================== Staging ========================================== {{{

/// Writes the man pages, the completions, the desktop entry, the mime type,
/// the thumbnailer, the metainfo and the icons under `root/usr/share/`:
/// files 0644, the directories it creates 0755.
pub fn install_root(root: &Path) -> eyre::Result<()> {
    let share = root.join("usr/share");
    let man = share.join(MAN);
    mkdirs(root, &man)?;
    write_docs(&man)?;
    for (from, to) in COMPLETIONS {
        let to = share.join(to);
        mkdirs(root, parent(&to)?)?;
        fs::rename(man.join(from), &to).wrap_err_with(|| format!("cannot move {from} to {}", to.display()))?;
        chmod(&to, 0o644)?;
    }
    for e in fs::read_dir(&man).wrap_err_with(|| format!("cannot read {}", man.display()))? {
        let p = e?.path();
        if p.extension().is_some_and(|x| x == "1") {
            chmod(&p, 0o644)?;
        }
    }
    for (rel, bytes) in FILES {
        let p = share.join(rel);
        mkdirs(root, parent(&p)?)?;
        fs::write(&p, bytes).wrap_err_with(|| format!("cannot write {}", p.display()))?;
        chmod(&p, 0o644)?;
    }
    for (rel, target) in LINKS {
        let p = share.join(rel);
        mkdirs(root, parent(&p)?)?;
        // a second run replaces the link
        match fs::remove_file(&p) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e).wrap_err_with(|| format!("cannot replace {}", p.display())),
            _ => {}
        }
        symlink(target, &p).wrap_err_with(|| format!("cannot link {}", p.display()))?;
    }
    Ok(())
}

/// Creates `dir` and its missing parents, 0755 whatever the umask; leaves
/// alone those already there (`root` itself, a package's `usr/`).
fn mkdirs(root: &Path, dir: &Path) -> eyre::Result<()> {
    let missing: Vec<&Path> = dir.ancestors().take_while(|d| *d != root && !d.exists()).collect();
    fs::create_dir_all(dir).wrap_err_with(|| format!("cannot create {}", dir.display()))?;
    missing.into_iter().try_for_each(|d| chmod(d, 0o755))
}

fn chmod(p: &Path, mode: u32) -> eyre::Result<()> {
    fs::set_permissions(p, fs::Permissions::from_mode(mode)).wrap_err_with(|| format!("cannot set the mode of {}", p.display()))
}

fn parent(p: &Path) -> eyre::Result<&Path> {
    p.parent().ok_or_else(|| eyre::eyre!("{} has no parent", p.display()))
}

/// The man pages (tridi.1, one per subcommand), and tridi.bash, _tridi and
/// tridi.fish, all in `dir`.
fn write_docs(dir: &Path) -> eyre::Result<()> {
    let mut cmd = crate::Cli::command();
    fs::create_dir_all(dir).wrap_err_with(|| format!("cannot create {}", dir.display()))?;
    clap_mangen::generate_to(cmd.clone(), dir).wrap_err("cannot write the man pages")?;
    for sh in [Shell::Bash, Shell::Zsh, Shell::Fish] {
        clap_complete::generate_to(sh, &mut cmd, "tridi", dir).wrap_err_with(|| format!("cannot write the {sh} completions"))?;
    }
    Ok(())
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

    /// Every file and link under `top`, and every directory's and file's mode.
    fn walk(top: &Path, dir: &Path, nodes: &mut BTreeMap<PathBuf, Node>, modes: &mut BTreeMap<PathBuf, u32>) {
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            let rel = p.strip_prefix(top).unwrap().to_path_buf();
            let meta = fs::symlink_metadata(&p).unwrap();
            if meta.is_symlink() {
                nodes.insert(rel, Node::Link(fs::read_link(&p).unwrap()));
                continue;
            }
            modes.insert(rel.clone(), meta.permissions().mode() & 0o7777);
            if meta.is_dir() {
                walk(top, &p, nodes, modes);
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
        // twice: a package build may run it again over the same tree
        install_root(&root).unwrap();
        write_docs(&docs).unwrap();

        let mut want = BTreeMap::new();
        let share = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../share");
        walk(&share, &share, &mut want, &mut BTreeMap::new());
        assert_eq!(want.len(), FILES.len(), "the repo's share/: {want:?}");
        for (rel, target) in LINKS {
            want.insert(PathBuf::from(rel), Node::Link(PathBuf::from(target)));
        }
        let (mut generated, mut ignore) = (BTreeMap::new(), BTreeMap::new());
        walk(&docs, &docs, &mut generated, &mut ignore);
        for (name, node) in generated {
            let name = name.to_str().unwrap();
            let at = COMPLETIONS
                .iter()
                .find(|(from, _)| *from == name)
                .map_or_else(|| Path::new(MAN).join(name), |(_, to)| PathBuf::from(to));
            want.insert(at, node);
        }
        assert!(want.keys().any(|p| p.ends_with("man1/tridi-thumb.1")), "{want:?}");

        let usr = root.join("usr");
        let (mut got, mut modes) = (BTreeMap::new(), BTreeMap::new());
        walk(&root, &usr, &mut got, &mut modes);
        let got: BTreeMap<_, _> = got
            .into_iter()
            .map(|(p, n)| (p.strip_prefix("usr/share").unwrap().to_path_buf(), n))
            .collect();
        assert_eq!(got.keys().collect::<Vec<_>>(), want.keys().collect::<Vec<_>>(), "the staged paths");
        assert!(got == want, "the staged files' bytes and links' targets");
        for (rel, _) in LINKS {
            assert!(root.join("usr/share").join(rel).exists(), "{rel} points nowhere");
        }
        for (p, m) in modes {
            let mode = if root.join(&p).is_dir() { 0o755 } else { 0o644 };
            assert_eq!(m, mode, "{}", p.display());
        }
        fs::remove_dir_all(tmp).unwrap();
    }
}

// }}}
