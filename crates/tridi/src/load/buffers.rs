//! A glTF's bytes where they lie in its files, read a few at a time: its
//! buffers, their accessors' elements, and its JSON without the data URIs.

// ========================================== Imports ========================================== {{{

use std::{
    fs::File,
    io::{self, BufRead, BufReader, ErrorKind, Read},
    os::unix::fs::FileExt,
};

// }}}

// ========================================= Constants ========================================= {{{

const BUFFER: usize = 1 << 16;

// }}}

// ========================================== Errors =========================================== {{{

/// Why a glTF couldn't be read.
#[derive(Debug)]
pub(super) enum Error {
    Io(io::Error),
    Invalid(String),
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<&str> for Error {
    fn from(reason: &str) -> Self {
        Self::Invalid(reason.to_owned())
    }
}

// }}}

// ========================================== Buffers ========================================== {{{

/// Where bytes lie in a file: offset, length.
pub(super) type Span = (u64, u64);

/// Where a buffer's bytes lie: in a file from an offset, as they are or as
/// base64 text; with its length there (bytes, or base64 characters).
pub(super) enum Bytes {
    File(File, u64, u64),
    Base64(File, u64, u64),
}

impl Bytes {
    /// The decoded bytes from `from` on.
    fn read_from(&self, from: u64) -> io::Result<Box<dyn Read + '_>> {
        Ok(match self {
            Self::File(f, at, len) => Box::new(BufReader::with_capacity(
                BUFFER,
                At {
                    file: f,
                    pos: at + from,
                    end: at + len,
                },
            )),
            Self::Base64(f, at, len) => {
                // 4 characters a 3-byte group: from `from`'s group, its
                // bytes before `from` dropped
                let text = BufReader::with_capacity(
                    BUFFER,
                    At {
                        file: f,
                        pos: at + from.div_euclid(3) * 4,
                        end: at + len,
                    },
                );
                let mut r = Base64 {
                    text,
                    out: [0; 3],
                    have: 0,
                    used: 0,
                };
                io::copy(&mut (&mut r).take(from.rem_euclid(3)), &mut io::sink())?;
                Box::new(r)
            }
        })
    }
}

/// A file read from `pos` up to `end`, by offset: no shared file position.
struct At<'a> {
    file: &'a File,
    pos: u64,
    end: u64,
}

impl Read for At<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = usize::try_from(self.end.saturating_sub(self.pos)).unwrap_or(usize::MAX);
        let buf = buf.get_mut(..left.min(buf.len())).unwrap_or_default();
        let n = self.file.read_at(buf, self.pos)?;
        self.pos += u64::try_from(n).unwrap_or(0);
        Ok(n)
    }
}

/// Base64 text decoded as it is read, 4 characters to 3 bytes.
struct Base64<R> {
    text: R,
    out: [u8; 3],
    have: usize,
    used: usize,
}

impl<R: BufRead> Read for Base64<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.used == self.have {
            let mut quad = [0; 4];
            let got = read_up_to(&mut self.text, &mut quad)?;
            if got == 0 {
                return Ok(0);
            }
            let mut bits = 0_u32;
            let mut n = 0_u32;
            for &c in quad.get(..got).unwrap_or_default() {
                let v = match c {
                    b'A'..=b'Z' => c - b'A',
                    b'a'..=b'z' => c - b'a' + 26,
                    b'0'..=b'9' => c - b'0' + 52,
                    b'+' | b'-' => 62,
                    b'/' | b'_' => 63,
                    b'=' => break,
                    _ => return Err(io::Error::new(ErrorKind::InvalidData, "not base64")),
                };
                bits = bits << 6 | u32::from(v);
                n += 1;
            }
            bits <<= 6 * (4 - n);
            let [_, a, b, c] = bits.to_be_bytes();
            self.out = [a, b, c];
            // 6 bits a character: 2 make a byte, 3 two, 4 three
            self.have = usize::try_from(n.saturating_sub(1)).unwrap_or(0);
            self.used = 0;
        }
        let n = (self.have - self.used).min(buf.len());
        buf.get_mut(..n)
            .unwrap_or_default()
            .copy_from_slice(self.out.get(self.used..self.used + n).unwrap_or_default());
        self.used += n;
        Ok(n)
    }
}

/// Fills `buf` from `r` as far as `r` goes; how many bytes.
fn read_up_to(r: &mut dyn Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut got = 0;
    while got < buf.len() {
        match r.read(buf.get_mut(got..).unwrap_or_default())? {
            0 => break,
            n => got += n,
        }
    }
    Ok(got)
}

/// An accessor's elements, one at a time, from where its view puts them.
pub(super) struct Elements<'a> {
    r: Box<dyn Read + 'a>,
    elem: Vec<u8>,
    gap: u64,
    left: usize,
}

impl<'a> Elements<'a> {
    pub(super) fn of(buffers: &'a [Bytes], acc: &gltf::Accessor) -> Result<Self, Error> {
        let view = acc.view().ok_or("an accessor without a view (sparse)")?;
        let size = acc.size();
        let stride = view.stride().unwrap_or(size).max(size);
        let count = acc.count();
        let start = view.offset() + acc.offset();
        let span = count.checked_sub(1).map_or(Some(0), |c| c.checked_mul(stride)?.checked_add(size));
        let end = span.and_then(|s| start.checked_add(s)).ok_or("an accessor too long")?;
        if end > view.offset() + view.length() || end > view.buffer().length() {
            return Err("an accessor past its buffer".into());
        }
        let bytes = buffers.get(view.buffer().index()).ok_or("no such buffer")?;
        Ok(Self {
            r: bytes.read_from(u64::try_from(start).unwrap_or(u64::MAX))?,
            elem: vec![0; size],
            gap: u64::try_from(stride - size).unwrap_or(0),
            left: count,
        })
    }

    /// The next element's bytes; None after the last.
    pub(super) fn next(&mut self) -> Result<Option<&[u8]>, Error> {
        if self.left == 0 {
            return Ok(None);
        }
        self.left -= 1;
        self.r.read_exact(&mut self.elem)?;
        if self.left > 0 && self.gap > 0 {
            io::copy(&mut (&mut self.r).take(self.gap), &mut io::sink())?;
        }
        Ok(Some(&self.elem))
    }
}

/// The JSON at `at`, `len` bytes of `file`, with each data URI's text
/// replaced by `tridi-data:K`, and where the K-th one's base64 lies (None if
/// it isn't base64). Read once, a buffer at a time: the URIs are never held.
pub(super) fn without_data_uris(file: &File, at: u64, len: u64) -> Result<(String, Vec<Option<Span>>), Error> {
    let mut r = BufReader::with_capacity(
        BUFFER,
        At {
            file,
            pos: at,
            end: at + len,
        },
    );
    let (mut out, mut uris) = (Vec::new(), vec![]);
    let mut pos = at;
    let mut state = State::Out;
    // a data URI's media type, up to its comma
    let mut media = Vec::new();
    loop {
        let buf = r.fill_buf()?;
        if buf.is_empty() {
            break;
        }
        let n = buf.len();
        for &c in buf {
            state = match (state, c) {
                (State::Out, b'"') => {
                    out.push(c);
                    State::Head(0)
                }
                (State::Out, _) => {
                    out.push(c);
                    State::Out
                }
                // the first characters of a string: is it `data:`?
                (State::Head(k), _) if b"data:".get(k) == Some(&c) => {
                    media.clear();
                    if k + 1 == 5 { State::Media } else { State::Head(k + 1) }
                }
                (State::Head(k), _) => {
                    out.extend(b"data:".get(..k).unwrap_or_default());
                    string(&mut out, c)
                }
                (State::In, _) => string(&mut out, c),
                (State::Escape, _) => {
                    out.push(c);
                    State::In
                }
                (State::Media, b',') => State::Data(media.ends_with(b";base64"), pos + 1),
                (State::Media, b'"') => return Err("a data URI without data".into()),
                (State::Media, _) => {
                    if media.len() < 256 {
                        media.push(c);
                    }
                    State::Media
                }
                (State::Data(b64, start), b'"') => {
                    out.extend(format!("tridi-data:{}\"", uris.len()).bytes());
                    uris.push(b64.then_some((start, pos - start)));
                    State::Out
                }
                (State::Data(_, start), b'\\') => State::Data(false, start),
                (s @ State::Data(..), _) => s,
            };
            pos += 1;
        }
        r.consume(n);
    }
    let text = String::from_utf8(out).map_err(|_err| "a JSON that isn't UTF-8")?;
    Ok((text, uris))
}

/// Where `without_data_uris` is in the JSON.
#[derive(Clone, Copy)]
enum State {
    Out,
    /// in a string, after its first k characters, which are `data:`'s
    Head(usize),
    In,
    Escape,
    /// in a data URI's media type
    Media,
    /// in a data URI's data, from that offset; whether it's base64
    Data(bool, u64),
}

/// `c` in a string that isn't a data URI.
fn string(out: &mut Vec<u8>, c: u8) -> State {
    out.push(c);
    match c {
        b'\\' => State::Escape,
        b'"' => State::Out,
        _ => State::In,
    }
}

// }}}
