//! A folder whose regular files are opened by a name someone else wrote:
//! a model's buffers and textures, named by the model, and a user's
//! thumbnail cache, walked by root.
//!
//! The rule: a name is a relative path of plain components, it resolves
//! beneath the folder through no link at all (not a linked subfolder, not a
//! link as the last component), and it ends at a regular file. Anything
//! else is refused, before it's opened for reading.
//!
//! How:
//! - `openat2(RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS)` resolves the name in
//!   the kernel, which refuses `..` out of the folder and every link on the
//!   way (Linux 5.6). An older kernel, or a sandbox that filters the call,
//!   gets the same rule by walking the components one `openat` at a time,
//!   each with `O_NOFOLLOW`.
//! - The file is opened for reading without blocking, then asked what it
//!   is: anything but a regular file is closed unread. A pipe opened so
//!   returns at once (waking, at most, a writer waiting in its own open); a
//!   socket can't be opened. A device can't be there unless root put it
//!   there: `mknod` needs a capability, a hard link can't come from /dev
//!   (another filesystem) nor, with `fs.protected_hardlinks`, from a node
//!   the user doesn't own, and removable media and FUSE are mounted `nodev`.

// ========================================== Imports ========================================== {{{

use std::{
    ffi::{CString, OsStr},
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind},
    mem,
    os::{
        fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd},
        unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    },
    path::{Component, Path},
};

// }}}

// ========================================== Folder =========================================== {{{

/// A folder, held open: what is opened in it stays in it, even if the
/// folder is renamed meanwhile.
#[derive(Debug)]
pub struct Folder(OwnedFd);

impl Folder {
    /// Holds `path` open. The path itself is trusted: links in it are
    /// followed.
    pub fn open(path: &Path) -> io::Result<Self> {
        let f = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_PATH | libc::O_DIRECTORY)
            .open(path)?;
        Ok(Self(f.into()))
    }

    /// The regular file `rel` beneath this folder, opened for reading.
    /// Refused (an error) if `rel` isn't a relative path of plain names, if
    /// a link is on its way, or if it isn't a regular file. The size isn't capped here: ask the file's
    /// `metadata` before reading it.
    pub fn open_file(&self, rel: &Path) -> io::Result<File> {
        plain(rel)?;
        let f = File::from(self.resolve(rel, libc::O_RDONLY | libc::O_NONBLOCK)?);
        if !f.metadata()?.is_file() {
            return Err(refused("not a regular file"));
        }
        Ok(f)
    }

    /// The folder `rel` beneath this one, held open. Refused as
    /// `open_file`'s names are: a link on the way, the last name included,
    /// is never followed.
    pub fn open_folder(&self, rel: &Path) -> io::Result<Self> {
        plain(rel)?;
        Ok(Self(self.resolve(rel, libc::O_PATH | libc::O_DIRECTORY)?))
    }

    /// The entries of the folder held, wherever its path leads now:
    /// `/proc/self/fd` reopens this very folder, not its path.
    pub fn entries(&self) -> io::Result<fs::ReadDir> {
        fs::read_dir(format!("/proc/self/fd/{}", self.0.as_raw_fd()))
    }

    /// Deletes the file `name` in this folder, not a folder and not
    /// through a link: in the folder held, whatever its path now leads to.
    pub fn remove(&self, name: &OsStr) -> io::Result<()> {
        let name = c_name(name)?;
        // SAFETY: a valid fd and a NUL-terminated name, alive for the call
        if unsafe { libc::unlinkat(self.0.as_raw_fd(), name.as_ptr(), 0) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// `rel` opened with `flags`, through no link: in the kernel, or a
    /// component at a time where `openat2` is missing (Linux < 5.6) or
    /// filtered (a seccomp sandbox answers EPERM).
    fn resolve(&self, rel: &Path, flags: libc::c_int) -> io::Result<OwnedFd> {
        match openat2(self.0.as_fd(), rel, flags) {
            Err(e) if matches!(e.raw_os_error(), Some(libc::ENOSYS | libc::EPERM)) => walk(self.0.as_fd(), rel, flags),
            r => r,
        }
    }
}

// }}}

// ========================================== Helpers ========================================== {{{

fn refused(why: &str) -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, why)
}

/// Refuses `rel` unless it's a relative path of plain names.
fn plain(rel: &Path) -> io::Result<()> {
    if !rel.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir)) {
        return Err(refused("not a relative path of plain names"));
    }
    Ok(())
}

fn c_name(name: &OsStr) -> io::Result<CString> {
    CString::new(name.as_bytes()).map_err(|_nul| refused("a name with a NUL byte"))
}

/// The fd a syscall returned, or its error.
fn owned(fd: libc::c_long) -> io::Result<OwnedFd> {
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let fd = libc::c_int::try_from(fd).map_err(io::Error::other)?;
    // SAFETY: a new fd the kernel just returned, owned by no one else
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// `openat2(2)` beneath `dir`, refusing every link. libc has no wrapper
/// for it before glibc 2.37 or so: the raw syscall.
fn openat2(dir: BorrowedFd, rel: &Path, flags: libc::c_int) -> io::Result<OwnedFd> {
    let rel = c_name(rel.as_os_str())?;
    // SAFETY: open_how is plain integers (its fields are non_exhaustive, so
    // no literal): all zero is a valid value, then set field by field
    let mut how: libc::open_how = unsafe { mem::zeroed() };
    how.flags = u64::from((flags | libc::O_CLOEXEC).cast_unsigned());
    how.resolve = libc::RESOLVE_BENEATH | libc::RESOLVE_NO_SYMLINKS;
    // SAFETY: a valid fd, a NUL-terminated name and an open_how of the size
    // given, all alive for the call
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            dir.as_raw_fd(),
            rel.as_ptr(),
            &raw const how,
            mem::size_of::<libc::open_how>(),
        )
    };
    owned(fd)
}

/// The same rule as `openat2` above, a component at a time: every folder
/// on the way opened with `O_NOFOLLOW | O_DIRECTORY` (a link is not a
/// folder), the last one with `flags | O_NOFOLLOW`. `rel` has only plain
/// components, checked by the caller, so nothing climbs out.
fn walk(dir: BorrowedFd, rel: &Path, flags: libc::c_int) -> io::Result<OwnedFd> {
    let names: Vec<&OsStr> = rel
        .components()
        .filter_map(|c| match c {
            Component::Normal(n) => Some(n),
            Component::Prefix(_) | Component::RootDir | Component::CurDir | Component::ParentDir => None,
        })
        .collect();
    let Some((last, folders)) = names.split_last() else {
        return Err(refused("no file named"));
    };
    let mut at: Option<OwnedFd> = None;
    for name in folders {
        let fd = openat(at.as_ref().map_or(dir, AsFd::as_fd), name, libc::O_PATH | libc::O_DIRECTORY)?;
        at = Some(fd);
    }
    openat(at.as_ref().map_or(dir, AsFd::as_fd), last, flags)
}

/// `openat(2)` of one name in `dir`, not following it if it's a link.
fn openat(dir: BorrowedFd, name: &OsStr, flags: libc::c_int) -> io::Result<OwnedFd> {
    let name = c_name(name)?;
    // SAFETY: a valid fd and a NUL-terminated name, alive for the call
    let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
    owned(fd.into())
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use std::{env, io::Read, os::unix::fs::symlink, path::PathBuf, process};

    type Resolver = fn(BorrowedFd, &Path, libc::c_int) -> io::Result<OwnedFd>;

    /// A folder `d` with `a.bin` and `sub/b.bin`, and beside it `out/c.bin`;
    /// in `d`, links to `out`, to /dev, to `a.bin` and to `d` itself.
    fn tree(name: &str) -> PathBuf {
        let root = env::temp_dir().join(format!("tridi-folder-{}-{name}", process::id()));
        if root.exists() {
            fs::remove_dir_all(&root).unwrap();
        }
        let d = root.join("d");
        fs::create_dir_all(d.join("sub")).unwrap();
        fs::create_dir_all(root.join("out")).unwrap();
        fs::write(d.join("a.bin"), "a").unwrap();
        fs::write(d.join("sub/b.bin"), "b").unwrap();
        fs::write(root.join("out/c.bin"), "c").unwrap();
        symlink(root.join("out"), d.join("out")).unwrap();
        symlink("/dev", d.join("dev")).unwrap();
        symlink("a.bin", d.join("alias.bin")).unwrap();
        symlink(".", d.join("l")).unwrap();
        root
    }

    fn read(r: Resolver, dir: &Folder, rel: &str) -> io::Result<String> {
        let mut s = String::new();
        File::from(r(dir.0.as_fd(), Path::new(rel), libc::O_RDONLY | libc::O_NONBLOCK)?).read_to_string(&mut s)?;
        Ok(s)
    }

    // the kernel's resolution and the walk that stands in for it on an
    // older kernel follow the same rule
    #[test]
    fn both_resolutions_refuse_every_link() {
        let root = tree("rule");
        let dir = Folder::open(&root.join("d")).unwrap();
        let resolvers: [(Resolver, &str); 2] = [(openat2, "openat2"), (walk, "walk")];
        for (r, how) in resolvers {
            assert_eq!(read(r, &dir, "a.bin").unwrap(), "a", "{how}");
            assert_eq!(read(r, &dir, "./sub/b.bin").unwrap(), "b", "{how}");
            for rel in ["out/c.bin", "dev/zero", "alias.bin", "l/a.bin", "l/l/sub/b.bin"] {
                assert!(read(r, &dir, rel).is_err(), "{how}: {rel} was read");
            }
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn only_a_regular_file_beneath_opens() {
        let root = tree("open");
        let dir = Folder::open(&root.join("d")).unwrap();
        let text = |rel: &str| {
            let mut s = String::new();
            dir.open_file(Path::new(rel))?.read_to_string(&mut s)?;
            Ok::<_, io::Error>(s)
        };
        assert_eq!(text("sub/b.bin").unwrap(), "b");
        for rel in [
            "",
            ".",
            "sub",
            "../out/c.bin",
            "/etc/passwd",
            "sub/../a.bin",
            "out/c.bin",
            "alias.bin",
            "dev/null",
        ] {
            assert!(text(rel).is_err(), "{rel:?} was opened");
        }
        let dev = Folder::open(Path::new("/dev")).unwrap();
        assert!(dev.open_file(Path::new("null")).is_err(), "a device was read");
        fs::remove_dir_all(root).unwrap();
    }

    // a folder swapped for a link (to another user's files) is not entered
    #[test]
    fn only_a_folder_beneath_opens() {
        let root = tree("folder");
        let dir = Folder::open(&root.join("d")).unwrap();
        let mut s = String::new();
        let sub = dir.open_folder(Path::new("sub")).unwrap();
        sub.open_file(Path::new("b.bin")).unwrap().read_to_string(&mut s).unwrap();
        assert_eq!(s, "b");
        for rel in ["out", "l", "dev", "l/sub", "a.bin", "..", "/tmp"] {
            assert!(dir.open_folder(Path::new(rel)).is_err(), "{rel:?} was entered");
        }
        let names: Vec<_> = dir.entries().unwrap().map(|e| e.unwrap().file_name()).collect();
        assert!(names.iter().any(|n| n == "sub") && names.len() == 6, "{names:?}");
        fs::remove_dir_all(root).unwrap();
    }
}

// }}}
