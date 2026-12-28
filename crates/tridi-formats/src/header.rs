//! A header's fields and lines, and a text body's lines.

// ========================================== Imports ========================================== {{{

use std::{
    borrow::Cow,
    io::{BufRead, Read},
};

use crate::{ReadError, Scalar};

// }}}

// ========================================= Constants ========================================= {{{

/// The longest line a text reader takes, its newline aside. The longest
/// real ones are ascii records: a PCD of PCL's largest descriptor (shape
/// context, 1980 floats, about 24 KB) or a PLY face of a thousand-sided
/// polygon (about 8 KB); a header line is shorter still. 1 MiB is forty
/// times the longest, and what a reader holds at most for a line.
const MAX_LINE: usize = 1 << 20;

// }}}

// ========================================== Header =========================================== {{{

/// One field of a point, as the header declares it.
pub(crate) struct Field {
    pub(crate) name: String,
    pub(crate) kind: Scalar,
    pub(crate) count: usize,
    /// byte offset within a point (binary) and first column (ascii)
    pub(crate) off: usize,
    pub(crate) col: usize,
}

/// The first word of a header line.
pub(crate) fn key(line: &[String]) -> &str {
    line.first().map_or("", String::as_str)
}

/// The header lines of `r` up to the one that starts with `last`, comments
/// dropped, and how many lines that took; `r` is left at the body.
pub(crate) fn read_header(r: &mut dyn BufRead, last: &str) -> Result<(Vec<Vec<String>>, usize), ReadError> {
    const MAX_HEADER: u64 = 64 * 1024;
    let mut lines = vec![];
    let mut line = vec![];
    let (mut off, mut read) = (0, 0);
    while off <= MAX_HEADER {
        line.clear();
        let got = (&mut *r).take(MAX_HEADER + 1 - off).read_until(b'\n', &mut line)?;
        if got == 0 {
            break;
        }
        off += u64::try_from(got).unwrap_or(u64::MAX);
        read += 1;
        // cut by the cap, not ended by the file: the rest of the line, a
        // keyword's tail, would be lost
        if off > MAX_HEADER && !line.ends_with(b"\n") {
            return Err(format!("header longer than {MAX_HEADER} bytes").into());
        }
        let words: Vec<String> = String::from_utf8_lossy(&line).split_whitespace().map(str::to_owned).collect();
        let k = key(&words);
        if k.is_empty() || k.starts_with('#') || k == "comment" || k == "obj_info" {
            continue;
        }
        let done = k == last;
        lines.push(words);
        if done {
            return Ok((lines, read));
        }
    }
    Err(format!("no {last} line: not a valid header").into())
}

/// The non-blank lines of a stream, one at a time in a buffer of its own.
pub(crate) struct Lines<'a> {
    r: &'a mut dyn BufRead,
    buf: Vec<u8>,
    /// lines read so far, the header's included: the last one's number
    line: usize,
}

impl<'a> Lines<'a> {
    /// The lines of `r`, `header` lines into the file.
    pub(crate) fn new(r: &'a mut dyn BufRead, header: usize) -> Self {
        Self {
            r,
            buf: vec![],
            line: header,
        }
    }

    /// The number of the last line read, the header's included.
    pub(crate) fn line(&self) -> usize {
        self.line
    }

    /// The next line that isn't blank (as text: invalid UTF-8 replaced, as
    /// `String::from_utf8_lossy` does), None at the end. A line longer than
    /// `MAX_LINE` is an error: a file without newlines would otherwise be
    /// held whole as one line.
    pub(crate) fn next_line(&mut self) -> Result<Option<Cow<'_, str>>, ReadError> {
        let max = u64::try_from(MAX_LINE).unwrap_or(u64::MAX);
        loop {
            self.buf.clear();
            if (&mut *self.r).take(max + 1).read_until(b'\n', &mut self.buf)? == 0 {
                return Ok(None);
            }
            self.line += 1;
            if self.buf.len() > MAX_LINE && !self.buf.ends_with(b"\n") {
                return Err(format!("line {} is longer than {} bytes", self.line, MAX_LINE).into());
            }
            if !String::from_utf8_lossy(&self.buf).trim().is_empty() {
                break;
            }
        }
        Ok(Some(String::from_utf8_lossy(&self.buf)))
    }
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use crate::parse_cloud;

    // a header line cut by the header's cap is not a shorter line: `DATA
    // binary_compressed` cut to `DATA binary` would pick the wrong decoder
    #[test]
    fn a_header_line_cut_at_the_cap_is_an_error() {
        let mut head = "FIELDS x y z\nSIZE 4 4 4\nTYPE F F F\nPOINTS 1\n".to_owned();
        let cut_at = 64 * 1024 + 1 - "DATA binary".len();
        while head.len() < cut_at {
            let pad = (cut_at - head.len()).clamp(3, 1000);
            head += &["#", &"a".repeat(pad - 2), "\n"].concat();
        }
        assert_eq!(head.len(), cut_at);
        let mut b = (head + "DATA binary_compressed\n").into_bytes();
        b.extend([0_u8; 12]);
        let e = parse_cloud(&b, "pcd").unwrap_err();
        assert!(e.to_string().contains("header"), "{e}");
    }
}

// }}}
