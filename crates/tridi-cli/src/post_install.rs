//! `tridi post-install`: what every package runs once it installed or
//! upgraded tridi. Old thumbnails of our formats (1.0's, or an older look)
//! never get redrawn on their own: they're dropped for every user. Then the
//! note for the user, the same on every distro.

// ========================================== Imports ========================================== {{{

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use tridi::Folder;

use crate::desktop;

// }}}

// ========================================= Constants ========================================= {{{

/// After a first install.
const WELCOME: &str = concat!(
    "==> tridi: turn on thumbnails and the default app, once per user:\n",
    "      tridi theme auto     (or light, or dark, for the viewer)\n",
    "    File managers skip big files (Nautilus over 50 MB); to raise the limit:\n",
    "      https://github.com/rccnroll/tridi#file-managers\n",
);

/// After an upgrade from before 2.6.0, which renamed the .desktop: a default
/// app set by `tridi theme` points to the old name until the user runs it
/// again.
const RENAMED: &str = concat!(
    "==> tridi: the app id is now io.github.rccnroll.tridi: run\n",
    "      tridi theme auto     (or light, or dark, for the viewer)\n",
    "    once per user, or double click stops opening tridi\n",
);

// }}}

// ======================================== Post-install ======================================= {{{

/// What the package manager did.
pub enum Install {
    First,
    /// From that version, if the package manager tells it (RPM doesn't).
    Upgrade(Option<String>),
}

/// Clears our thumbnails in every cache in `caches`, without a word, then
/// prints on `out` the note `how` calls for. A failure is logged, never
/// fails the package's install.
pub fn run(out: &mut dyn Write, how: &Install, caches: Vec<Folder>) {
    for c in caches {
        desktop::clear_cache(c);
    }
    let note = match how {
        Install::First => WELCOME,
        Install::Upgrade(Some(v)) if before_2_6(v) => RENAMED,
        Install::Upgrade(_) => return,
    };
    if let Err(e) = out.write_all(note.as_bytes()).and_then(|()| out.flush()) {
        warn!("cannot print the post-install note: {e}");
    }
}

/// Every user's thumbnail cache that exists, `/home/*/.cache/thumbnails`
/// and root's, held open.
pub fn caches() -> Vec<Folder> {
    let homes = fs::read_dir("/home").into_iter().flatten().flatten();
    // as the shell's `/home/*`: no dot entries
    let users = homes
        .filter(|e| !e.file_name().as_encoded_bytes().starts_with(b"."))
        .map(|e| e.path());
    caches_of(users.chain([PathBuf::from("/root")]).collect())
}

/// The thumbnail caches in `homes`. A home's own path is root's (`/home`
/// is), what is beneath it the user's: `.cache` and `thumbnails` are opened
/// through no link, so a user can't point root at someone else's folder.
fn caches_of(mut homes: Vec<PathBuf>) -> Vec<Folder> {
    homes.sort();
    let cache = Path::new(".cache/thumbnails");
    homes
        .iter()
        .filter_map(|h| Folder::open(h).and_then(|h| h.open_folder(cache)).ok())
        .collect()
}

/// Whether the package version `v` (`2.5.9.r3.gabc1234-1`, as pacman or
/// dpkg pass it) is older than 2.6.0, by its leading dotted numbers;
/// nothing readable is not.
fn before_2_6(v: &str) -> bool {
    let end = v.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(v.len());
    let nums: Option<Vec<u64>> = v
        .get(..end)
        .unwrap_or("")
        .split('.')
        .filter(|n| !n.is_empty())
        .map(|n| n.parse().ok())
        .collect();
    nums.is_some_and(|n| !n.is_empty() && n.as_slice() < [2, 6].as_slice())
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::tests::png;
    use std::{env, os::unix::fs::symlink, process};

    fn says(how: &Install) -> String {
        let mut out = Vec::new();
        run(&mut out, how, Vec::new());
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn first_install_says_welcome() {
        assert_eq!(says(&Install::First), WELCOME);
    }

    // versions as pacman and dpkg pass them
    #[test]
    fn old_upgrades_say_renamed() {
        for v in ["2.5.0-1", "2.5.9.r3.gabc1234-1", "2.0.0"] {
            assert_eq!(says(&Install::Upgrade(Some(v.into()))), RENAMED, "{v}");
        }
    }

    #[test]
    fn new_or_unreadable_upgrades_say_nothing() {
        for v in ["2.6.0-1", "3.2.0-1", "2.6.0.r1.g1234567-1", "", "garbage"] {
            assert_eq!(says(&Install::Upgrade(Some(v.into()))), "", "{v:?}");
        }
        assert_eq!(says(&Install::Upgrade(None)), "", "rpm");
    }

    #[test]
    fn every_cache_is_cleared() {
        let tmp = env::temp_dir().join(format!("tridi-post-install-{}", process::id()));
        if tmp.exists() {
            fs::remove_dir_all(&tmp).unwrap(); // a failed run's
        }
        let homes = [tmp.join("a"), tmp.join("b")];
        let caches: Vec<PathBuf> = homes.iter().map(|h| h.join(".cache/thumbnails")).collect();
        for c in &caches {
            fs::create_dir_all(c.join("normal")).unwrap();
            fs::write(c.join("normal/scan.png"), png("file:///home/x/scan.pcd")).unwrap();
            fs::write(c.join("normal/photo.png"), png("file:///home/x/photo.png")).unwrap();
        }
        run(&mut Vec::new(), &Install::Upgrade(None), caches_of(homes.to_vec()));
        for c in &caches {
            assert!(!c.join("normal/scan.png").exists(), "{}", c.display());
            assert!(c.join("normal/photo.png").exists(), "{}", c.display());
        }
        fs::remove_dir_all(tmp).unwrap();
    }

    // root clears every home: a user's `.cache` that is a link to someone
    // else's folder is not entered
    #[test]
    fn a_linked_cache_is_not_entered() {
        let tmp = env::temp_dir().join(format!("tridi-post-install-link-{}", process::id()));
        if tmp.exists() {
            fs::remove_dir_all(&tmp).unwrap();
        }
        let (home, other) = (tmp.join("mallory"), tmp.join("bob/.cache"));
        fs::create_dir_all(other.join("thumbnails/normal")).unwrap();
        fs::create_dir_all(&home).unwrap();
        fs::write(other.join("thumbnails/normal/scan.png"), png("file:///home/bob/scan.pcd")).unwrap();
        symlink(&other, home.join(".cache")).unwrap();
        run(&mut Vec::new(), &Install::Upgrade(None), caches_of(vec![home]));
        assert!(other.join("thumbnails/normal/scan.png").exists(), "root followed the link");
        fs::remove_dir_all(tmp).unwrap();
    }
}

// }}}
