//! A file's id in a window: what the viewer's document and its picks name a
//! file by, and its layer in the GPU scene after it, so none of them hangs on
//! its place in a list.

use crate::render::LayerId;

/// A file's id, minted by the viewer's document and never reused in a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct FileId(pub(crate) u32);

impl FileId {
    /// The file's place in the theme's palette: ids come in order and are
    /// never reused, so a file taken out recolors no other.
    pub(crate) fn tint_index(self) -> usize {
        usize::try_from(self.0).unwrap_or(usize::MAX)
    }

    /// The file's layer in the scene.
    pub(crate) fn layer(self) -> LayerId {
        LayerId(self.0)
    }
}
