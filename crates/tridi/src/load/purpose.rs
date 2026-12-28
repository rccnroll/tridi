//! What a file is read for, and the budgets that go with it.

// ========================================== Imports ========================================== {{{

use tridi_formats::ReadOptions;

// }}}

// ========================================= Constants ========================================= {{{

/// The most the window holds of one cloud, in bytes of what it keeps of
/// each point (`ReadOptions::bytes`): 12 of position, 3 of color, 4 a field
/// (normals included). The GPU takes about as much again: 12 + 4 (RGBA),
/// and 4 a field. 40M points with colors fill it: 600 MB here, about 1.2 GB
/// with the GPU's copy, what a laptop with 8 GB can still give one window.
/// A cloud over it shows an even sample, and says so: one whose points
/// carry 64 fields shows 2.2M of them, in the same memory.
const VIEW_BYTES: usize = 40_000_000 * 15;

// }}}

// ========================================== Purpose ========================================== {{{

/// What a file is read for: it sets how a STEP file is tessellated, and how
/// much of a cloud is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Purpose {
    /// the window: a fine pass, then a coarse one for what it missed; every
    /// field, and every point up to `VIEW_BYTES`, past which a sample
    View,
    /// a thumbnail `size` pixels square: coarse, and what came in 60 s; a
    /// sample of the points, no fields
    #[cfg_attr(
        not(any(feature = "thumbnail", test)),
        expect(dead_code, reason = "only the thumbnailer and the tests read for one")
    )]
    Thumbnail { size: u32 },
}

impl Purpose {
    /// The most a glb, gltf or obj and the files it names may hold
    /// together, and the window's STL. three-d-asset keeps the bytes, copies
    /// them into vertex vectors, and the renderer copies those to the GPU:
    /// about three times this at the peak (an OBJ, through `wavefront_obj`'s
    /// f64 vertices, six: a 189 MB OBJ took 1.2 GB). The window: what a
    /// laptop still has. A thumbnail reads a model whole, textures and all,
    /// up to 64 MiB; past it, streamed and welded (`streamed.rs`), without its
    /// textures, in about 200 MB whatever its size.
    pub(super) fn model_bytes(self) -> u64 {
        match self {
            Self::View => 2 << 30,
            Self::Thumbnail { .. } => 64 << 20,
        }
    }

    /// What of a cloud or a PLY/OFF mesh is read. A thumbnail draws a
    /// sample: rendered against the whole cloud of a 10M-point scan, 1M
    /// points looked the same at 256 pixels and 2M at 512: a million points
    /// per 256 pixels of side, started. A mesh is welded (`triangles`). The
    /// window holds at most `VIEW_BYTES` of a cloud, an even sample of a
    /// bigger one, and every triangle.
    pub(super) fn read_options(self) -> ReadOptions {
        const POINTS_PER_256_PX: usize = 1_000_000;
        let mut opts = ReadOptions::ALL;
        match self {
            Self::View => opts.bytes = Some(VIEW_BYTES),
            Self::Thumbnail { .. } => {
                opts.points = Some(self.per_256_px(POINTS_PER_256_PX));
                opts.fields = false;
                opts.triangles = self.triangles();
            }
        }
        opts
    }

    /// Of a mesh, how many triangles: all for the window; for a thumbnail,
    /// past this many a mesh is welded to a quarter to all of this many
    /// (`weld.rs`).
    /// Rendered against the whole of a 5M-triangle mesh (STL, OBJ and GLB,
    /// iris and llvmpipe), a mesh welded to 250k triangles differed in no
    /// pixel's coverage and by under 0.1 in mean color at 256 and 512
    /// pixels; twice that, per 256 pixels of side, for margin.
    pub(super) fn triangles(self) -> Option<usize> {
        const TRIANGLES_PER_256_PX: usize = 500_000;
        match self {
            Self::View => None,
            Self::Thumbnail { .. } => Some(self.per_256_px(TRIANGLES_PER_256_PX)),
        }
    }

    /// The widest a texture is kept: what a window shows of it on a 4K
    /// screen (and what any GPU takes); what a thumbnail's 512 pixels at
    /// most could show of it, twice.
    pub(super) fn texture_side(self) -> u32 {
        match self {
            Self::View => 8192,
            Self::Thumbnail { .. } => 1024,
        }
    }

    /// `n` per 256 pixels of a thumbnail's side, started; `n` for the window.
    fn per_256_px(self, n: usize) -> usize {
        let Self::Thumbnail { size } = self else {
            return n;
        };
        usize::try_from(size.div_ceil(256).max(1)).unwrap_or(1).saturating_mul(n)
    }
}

// }}}
