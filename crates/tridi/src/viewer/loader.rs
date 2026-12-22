//! The files read on loader threads and sent to the event loop as they
//! come, each piece made ready for the scene.

// ========================================== Imports ========================================== {{{

use std::{
    fs,
    num::NonZeroUsize,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    thread,
};
use winit::event_loop::EventLoopProxy;

use crate::{
    Cloud,
    document::Piece,
    file_id::FileId,
    load::{Item, LoadResult, Purpose, load},
};

// }}}

// ========================================= Constants ========================================= {{{

/// A file this big is millions of points (a 100 MiB binary PCD, about 6M),
/// its read peaking at a few hundred MB. Opening several such scans used to
/// read one per core at once, the peaks adding up.
const BIG_FILE: u64 = 100 << 20;

/// How many big files are read at once: two keep a second core busy while
/// the first file goes up to the GPU.
const BIG_AT_ONCE: usize = 2;

// }}}

// ========================================== Loading ========================================== {{{

/// What a window shows, in legend order.
pub(crate) enum Source {
    File(PathBuf),
    Cloud { name: String, cloud: Cloud },
}

impl Source {
    /// Its name in the legend, the title and the lines on stdout.
    pub(crate) fn name(&self) -> String {
        match self {
            Self::File(p) => label(p),
            Self::Cloud { name, .. } => name.clone(),
        }
    }

    /// What a pick line names: the path as given, or the cloud's name.
    pub(crate) fn given(&self) -> String {
        match self {
            Self::File(p) => p.to_string_lossy().into_owned(),
            Self::Cloud { name, .. } => name.clone(),
        }
    }
}

/// Which `show()` a loader thread works for: the event loop outlives a
/// window, and a slow STEP file may still send pieces after it closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Generation(u64);

impl Generation {
    /// A new one for each window, never seen before in this process.
    pub(crate) fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// What other threads send the event loop: the loaders' pieces, the desktop's scheme.
pub(crate) enum UserEvent {
    /// the file `id`, or one of its solids if it's STEP; boxed, as it's
    /// much bigger than `Done`
    Part {
        generation: Generation,
        id: FileId,
        piece: Box<Piece>,
    },
    /// the file `id` is all in: how many solids were given up on, or why
    /// nothing came
    Done {
        generation: Generation,
        id: FileId,
        result: LoadResult<usize>,
    },
    /// the portal's new `color-scheme`, for every window: one that follows
    /// the desktop switches to its theme
    Scheme(u32),
}

impl UserEvent {
    /// Whether it was sent for the window of generation `g`.
    pub(crate) fn is_for(&self, g: Generation) -> bool {
        match self {
            Self::Part { generation, .. } | Self::Done { generation, .. } => *generation == g,
            Self::Scheme(_) => true,
        }
    }
}

/// A file to read: its id, its base tint, its path.
type Job = (FileId, [f32; 3], PathBuf);

/// The files split among the threads that read them, each group with how
/// many threads it gets, none for an empty one: those over `BIG_FILE`
/// (`size` says) on `BIG_AT_ONCE`, the others on one per core.
fn pools(files: Vec<Job>, cores: usize, size: &dyn Fn(&Path) -> u64) -> Vec<(Vec<Job>, usize)> {
    let (big, small): (Vec<Job>, Vec<Job>) = files.into_iter().partition(|(.., p)| size(p) > BIG_FILE);
    [(big, BIG_AT_ONCE), (small, cores)]
        .into_iter()
        .filter(|(jobs, _)| !jobs.is_empty())
        .map(|(jobs, most)| {
            let n = most.min(jobs.len());
            (jobs, n)
        })
        .collect()
}

/// Hands the clouds to the event loop at once and reads the files on as many
/// threads as there are cores, the big ones `BIG_AT_ONCE` at a time, each
/// sent to the event loop as it's ready.
/// `jobs` are each file's id, its base tint (the caller's, so it doesn't
/// change with the order they finish in) and where it comes from. Once
/// `stop` is set (the window closed) each thread ends: before its next
/// file, or within a STEP file, whose helper is killed.
pub(crate) fn load_all(
    jobs: Vec<(FileId, [f32; 3], Source)>,
    generation: Generation,
    stop: &Arc<AtomicBool>,
    proxy: &EventLoopProxy<UserEvent>,
) {
    let several = jobs.len() > 1;
    let mut files = vec![];
    for (id, tint, source) in jobs {
        match source {
            Source::File(p) => files.push((id, tint, p)),
            Source::Cloud { cloud, .. } => {
                let piece = Box::new(Piece::read(Item::Cloud(cloud, vec![]), tint, several));
                // the event loop is gone: nobody to show it to
                if proxy.send_event(UserEvent::Part { generation, id, piece }).is_err() {
                    return;
                }
                let done = UserEvent::Done {
                    generation,
                    id,
                    result: Ok(0),
                };
                if proxy.send_event(done).is_err() {
                    return;
                }
            }
        }
    }
    let cores = thread::available_parallelism().map_or(1, NonZeroUsize::get);
    // a file that can't be measured is read as a small one: it fails at once
    let size = |p: &Path| fs::metadata(p).map_or(0, |m| m.len());
    for (files, workers) in pools(files, cores, &size) {
        read_on(&files.into(), workers, generation, several, stop, proxy);
    }
}

/// Reads `files` on `workers` threads, each taking the next file not taken,
/// and sends what it reads to the event loop.
fn read_on(
    files: &Arc<[Job]>,
    workers: usize,
    generation: Generation,
    several: bool,
    stop: &Arc<AtomicBool>,
    proxy: &EventLoopProxy<UserEvent>,
) {
    let next = Arc::new(AtomicUsize::new(0));
    for _ in 0..workers {
        let (files, next, stop, proxy) = (Arc::clone(files), Arc::clone(&next), Arc::clone(stop), proxy.clone());
        thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let Some((id, tint, p)) = files.get(next.fetch_add(1, Ordering::Relaxed)) else {
                    break;
                };
                let (id, tint) = (*id, *tint);
                let result = load(p, crate::MESH, Purpose::View, &|| stop.load(Ordering::Relaxed), &mut |item| {
                    // the window closed, the helper not killed yet: nobody to show it to
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    #[expect(clippy::let_underscore_must_use, reason = "a closed window is found out below")]
                    let _ = proxy.send_event(UserEvent::Part {
                        generation,
                        id,
                        piece: Box::new(Piece::read(item, tint, several)),
                    });
                });
                // the window is gone (a STEP load says Cancelled): nobody to tell
                if stop.load(Ordering::Relaxed) {
                    debug!("{}: window closed, not shown", label(p));
                    break;
                }
                // the event loop is gone (the thread that ran it ended)
                if proxy.send_event(UserEvent::Done { generation, id, result }).is_err() {
                    break;
                }
            }
        });
    }
}

// }}}

// =========================================== Label =========================================== {{{

/// A file's name in the legend, the title and the lines on stdout: the last
/// component, or the whole path if it has none; lossy if not UTF-8.
pub(crate) fn label(p: &Path) -> String {
    p.file_name()
        .map_or_else(|| p.to_string_lossy(), |n| n.to_string_lossy())
        .into_owned()
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;

    // a window's late pieces never reach the next one
    #[test]
    fn stale_events_are_dropped() {
        let ours = Generation::next();
        let old = Generation::next();
        assert_ne!(ours, old);
        assert!(
            UserEvent::Done {
                generation: ours,
                id: FileId(0),
                result: Ok(0)
            }
            .is_for(ours)
        );
        assert!(
            !UserEvent::Done {
                generation: old,
                id: FileId(0),
                result: Ok(0)
            }
            .is_for(ours)
        );
    }

    // big files read two at a time, so their peaks don't add up; the
    // others on every core
    #[test]
    fn at_most_two_big_files_at_once() {
        let job = |i: u32, mb: u64| (FileId(i), [0.0; 3], PathBuf::from(format!("{mb}")));
        let files: Vec<Job> = [5, 500, 2000, 50, 300, 1].iter().zip(0..).map(|(&mb, i)| job(i, mb)).collect();
        let size = |p: &Path| p.to_str().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0) << 20;
        let ids = |jobs: &[Job]| jobs.iter().map(|j| j.0.0).collect::<Vec<_>>();
        let got: Vec<_> = pools(files, 16, &size).into_iter().map(|(jobs, n)| (ids(&jobs), n)).collect();
        assert_eq!(got, [(vec![1, 2, 4], 2), (vec![0, 3, 5], 3)]);
        // one big file: one thread for it; no small ones: no pool for them
        let got: Vec<_> = pools(vec![job(0, 500)], 16, &size)
            .into_iter()
            .map(|(jobs, n)| (ids(&jobs), n))
            .collect();
        assert_eq!(got, [(vec![0], 1)]);
    }
}

// }}}
