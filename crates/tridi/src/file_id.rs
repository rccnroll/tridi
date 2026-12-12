//! A file's id in a window: what the viewer's document, its picks and the
//! GPU scene name a file by, so none of them hangs on its place in a list.

/// A file's id, minted by the viewer's document and never reused in a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct FileId(pub(crate) u32);
