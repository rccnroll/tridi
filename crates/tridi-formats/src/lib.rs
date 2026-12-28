//! Point cloud readers: PCD (ascii, binary, `binary_compressed`), PLY with or
//! without faces, OFF/COFF, and the text formats xyz, xyzrgb, pts. Every byte
//! is untrusted: the readers are fuzzed (`fuzz/` in the repository) and never
//! panic.
//!
//! A file is read as a stream, a record at a time (OFF, small, whole): what
//! stays in memory is the cloud kept, not the file. That cloud is bounded by
//! the file's size, a byte per point at least, with one exception: LZF
//! (`binary_compressed` PCD) unpacks up to 88 bytes per byte. A budgeted
//! read ([`ReadOptions::points`], [`ReadOptions::bytes`]) bounds it in
//! every case.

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

mod cloud;
mod header;
mod mesh;
mod off;
mod pcd;
mod ply;
mod read;
mod sample;
mod scalar;
#[cfg(test)]
mod test_support;
mod text;
mod weld;

pub use cloud::{Cloud, ScalarField, color_byte};
pub use read::{ReadOptions, load_cloud, load_cloud_with_fields, open_file, parse_cloud, parse_cloud_with_fields};
// for tridi's own mesh readers; not part of the semver promise
#[doc(hidden)]
pub use mesh::{Obj, Stl, load_obj, load_stl, parse_obj, parse_stl};
#[doc(hidden)]
pub use weld::{Weld, Welded};

// what the readers share
pub(crate) use header::{Field, Lines, key, read_header};
pub(crate) use read::{Source, named_fields};
pub(crate) use scalar::{Scalar, narrow, unpack_rgb};

// }}}

// ========================================== Imports ========================================== {{{

use std::io::{self, ErrorKind};

// }}}

// ========================================== Errors =========================================== {{{

/// Why a file isn't a cloud we can read.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum FormatError {
    #[error("cannot read the file")]
    Io(#[source] io::Error),
    #[error("unsupported format: .{ext}")]
    Unsupported { ext: String },
    /// The file is the format its extension says, but broken or using a
    /// part of the format we don't read.
    #[error("not a valid {format} file: {reason}")]
    Invalid { format: &'static str, reason: String },
    #[error("no points read")]
    Empty,
}

pub type FormatResult<T> = Result<T, FormatError>;

/// Why a reader stopped: the stream failed, or the file is invalid (the
/// reason). A file that ends too soon is invalid: "truncated file".
#[derive(Debug)]
pub(crate) enum ReadError {
    Io(io::Error),
    Invalid(String),
}

impl ReadError {
    /// The error of a reader of `format`.
    pub(crate) fn of(self, format: &'static str) -> FormatError {
        match self {
            Self::Io(e) => FormatError::Io(e),
            Self::Invalid(reason) => FormatError::Invalid { format, reason },
        }
    }
}

impl From<io::Error> for ReadError {
    fn from(e: io::Error) -> Self {
        if e.kind() == ErrorKind::UnexpectedEof {
            Self::Invalid("truncated file".into())
        } else {
            Self::Io(e)
        }
    }
}

impl From<String> for ReadError {
    fn from(reason: String) -> Self {
        Self::Invalid(reason)
    }
}

impl From<&str> for ReadError {
    fn from(reason: &str) -> Self {
        Self::Invalid(reason.to_owned())
    }
}

// }}}
