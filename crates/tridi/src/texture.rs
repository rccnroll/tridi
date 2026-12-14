//! A model's texture, at most as big as it is drawn: a 540 KB PNG can say
//! 16384 x 8192 pixels, half a GiB once decoded, and three-d-asset holds it
//! twice before the GPU takes its own copy. A file's size says nothing of
//! that, so its pixels are counted from its header, before it is decoded.
//!
//! Past what `purpose` draws (`Purpose::texture_side`), or what the model's
//! budget has left, the texture is reduced, never decoded whole: a PNG read
//! a row at a time and averaged over k x k blocks (an interlaced one from
//! its first Adam7 pass, every 8th pixel of every 8th row: the image an
//! eighth as wide); a JPEG decoded at an eighth, a quarter or a half of its
//! size by its own DCT (`jpeg-decoder`'s `scale`), then averaged likewise.
//! The reduction holds one image at a time, bounded by `TRANSIENT`, not by
//! the budget. One white pixel, the material's own color showing, is left
//! only for bytes that don't decode and for a progressive JPEG too big for
//! `TRANSIENT` (it holds its coefficients whole: 2 bytes a pixel and
//! channel, past about 6000 x 6000 in color). The model always opens.

// ========================================== Imports ========================================== {{{

use image::{DynamicImage, ImageFormat, ImageReader, RgbaImage};
use jpeg_decoder::{CodingProcess, PixelFormat};
use std::io::{self, Cursor};

// }}}

// ========================================= Constants ========================================= {{{

/// The most one reduction may hold while it decodes: an 8192 x 8192 JPEG
/// at an eighth of its size is 3 MB, one at 65535 x 65535 (JPEG's most)
/// 200 MB. Under a thumbnail's 1.5 GiB with the rest of the model.
const TRANSIENT: u64 = 256 << 20;

// }}}

// ========================================= Texture =========================================== {{{

/// The image `bytes` as three-d-asset will be given it: as it is if it fits
/// `side` and what `left` holds (decoded, and three-d-asset's copy: 8 bytes
/// a pixel, taken from `left`), else reduced to fit, as a PNG. Bytes that
/// aren't an image it knows are left for three-d-asset to refuse.
pub fn reduced(bytes: Vec<u8>, side: u32, left: &mut u64) -> Vec<u8> {
    let Ok((w, h)) = reader(&bytes).and_then(|r| r.into_dimensions().map_err(io::Error::other)) else {
        return bytes;
    };
    // 1 when it fits, else the factor that brings it under both bounds
    let mut k = w.max(h).div_ceil(side.max(1)).max(1);
    while k < w.max(h) && cost(w.div_ceil(k), h.div_ceil(k)) > *left {
        k *= 2;
    }
    if k == 1 {
        *left = left.saturating_sub(cost(w, h));
        return bytes;
    }
    let small = png_blocks(&bytes, k)
        .or_else(|| jpeg_blocks(&bytes, w.div_ceil(k), h.div_ceil(k)))
        .unwrap_or_else(|| {
            warn!("a {w} x {h} texture that can't be reduced in {TRANSIENT} bytes: left out");
            RgbaImage::from_pixel(1, 1, image::Rgba([255; 4]))
        });
    *left = left.saturating_sub(cost(small.width(), small.height()));
    let mut out = Vec::new();
    match DynamicImage::ImageRgba8(small).write_to(&mut Cursor::new(&mut out), ImageFormat::Png) {
        Ok(()) => out,
        Err(_) => bytes,
    }
}

/// What three-d-asset takes for a `w` x `h` image: the decoded RGBA and its
/// copy into texels.
fn cost(w: u32, h: u32) -> u64 {
    u64::from(w) * u64::from(h) * 8
}

fn reader(bytes: &[u8]) -> io::Result<ImageReader<Cursor<&[u8]>>> {
    ImageReader::new(Cursor::new(bytes)).with_guessed_format()
}

/// A PNG averaged over `k` x `k` blocks, a row at a time: what it holds is
/// a row in and a row of sums. An interlaced one from its first pass, an
/// eighth as wide, over blocks an eighth as wide (at least 1). None for
/// anything else.
fn png_blocks(bytes: &[u8], k: u32) -> Option<RgbaImage> {
    let mut dec = png::Decoder::new(Cursor::new(bytes));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = dec.read_info().ok()?;
    let (mut w, mut h, mut k) = (reader.info().width, reader.info().height, k);
    // Adam7's first pass comes first, ceil(h / 8) rows of ceil(w / 8)
    if reader.info().interlaced {
        (w, h, k) = (w.div_ceil(8), h.div_ceil(8), k.div_euclid(8).max(1));
    }
    let channels = match reader.output_color_type().0 {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Indexed => return None,
    };
    let mut blocks = Blocks::new(w, h, k)?;
    for _ in 0..h {
        let row = reader.next_row().ok()??;
        blocks.row(row.data().chunks_exact(channels).map(|px| match *px {
            [gray] => [gray, gray, gray, 255],
            [gray, alpha] => [gray, gray, gray, alpha],
            [red, green, blue] => [red, green, blue, 255],
            [red, green, blue, alpha] => [red, green, blue, alpha],
            _ => [0; 4],
        }))?;
    }
    Some(blocks.out)
}

/// A JPEG reduced to about `w` x `h`: decoded by its DCT at the smallest of
/// 1/8, 1/4, 1/2 or 1 of its size still at least that, then averaged over
/// blocks. None for anything else, or past `TRANSIENT`.
fn jpeg_blocks(bytes: &[u8], w: u32, h: u32) -> Option<RgbaImage> {
    let mut dec = jpeg_decoder::Decoder::new(Cursor::new(bytes));
    dec.read_info().ok()?;
    let info = dec.info()?;
    let channels = info.pixel_format.pixel_bytes();
    // a progressive JPEG holds its coefficients whole: 2 bytes a pixel and channel
    let coefficients = u64::from(info.width) * u64::from(info.height) * u64::try_from(2 * channels).ok()?;
    if info.coding_process == CodingProcess::DctProgressive && coefficients > TRANSIENT {
        return None;
    }
    let (sw, sh) = dec.scale(u16::try_from(w).ok()?, u16::try_from(h).ok()?).ok()?;
    dec.set_max_decoding_buffer_size(usize::try_from(TRANSIENT).ok()?);
    let pixels = dec.decode().ok()?;
    let (sw, sh) = (u32::from(sw), u32::from(sh));
    let mut blocks = Blocks::new(sw, sh, sw.div_ceil(w).max(sh.div_ceil(h)).max(1))?;
    let rgba = |px: &[u8]| match (info.pixel_format, px) {
        (PixelFormat::L8, &[gray]) => [gray, gray, gray, 255],
        // in the machine's byte order (jpeg-decoder's lossless.rs)
        (PixelFormat::L16, &[a, b]) => {
            let [gray, _] = u16::from_ne_bytes([a, b]).to_be_bytes();
            [gray, gray, gray, 255]
        }
        (PixelFormat::RGB24, &[red, green, blue]) => [red, green, blue, 255],
        // ink to light: each channel's ink and the black's both darken it
        (PixelFormat::CMYK32, &[cyan, magenta, yellow, black]) => {
            let light = |ink: u8| u8::try_from((u16::from(255 - ink) * u16::from(255 - black)).div_euclid(255)).unwrap_or(0);
            [light(cyan), light(magenta), light(yellow), 255]
        }
        _ => [0, 0, 0, 255],
    };
    for row in pixels.chunks_exact(usize::try_from(sw).ok()? * channels) {
        blocks.row(row.chunks_exact(channels).map(rgba))?;
    }
    Some(blocks.out)
}

/// An image averaged over `k` x `k` blocks as its rows come, top to bottom:
/// a row of sums held, each block's mean written once its last row is in.
struct Blocks {
    k: u32,
    height: u32,
    /// rows in so far
    at: u32,
    /// per block of the row: the sum of each channel, and how many pixels
    sums: Vec<([u64; 4], u64)>,
    out: RgbaImage,
}

impl Blocks {
    fn new(width: u32, height: u32, k: u32) -> Option<Self> {
        let out = RgbaImage::new(width.div_ceil(k), height.div_ceil(k));
        Some(Self {
            k,
            height,
            at: 0,
            sums: vec![([0; 4], 0); usize::try_from(out.width()).ok()?],
            out,
        })
    }

    /// Adds the next row's pixels, left to right.
    #[expect(clippy::integer_division, reason = "a pixel's block, and a block's mean rounded down")]
    fn row(&mut self, pixels: impl Iterator<Item = [u8; 4]>) -> Option<()> {
        let block = usize::try_from(self.k).ok()?;
        for (x, rgba) in pixels.enumerate() {
            if let Some((sum, count)) = self.sums.get_mut(x / block) {
                for (total, v) in sum.iter_mut().zip(rgba) {
                    *total += u64::from(v);
                }
                *count += 1;
            }
        }
        self.at += 1;
        // a block's last row, or the image's: the blocks are done
        if self.at.is_multiple_of(self.k) || self.at == self.height {
            for (x, (sum, count)) in self.sums.iter_mut().enumerate() {
                let mean = sum.map(|total| u8::try_from(total / (*count).max(1)).unwrap_or(u8::MAX));
                self.out
                    .put_pixel(u32::try_from(x).ok()?, (self.at - 1) / self.k, image::Rgba(mean));
                (*sum, *count) = ([0; 4], 0);
            }
        }
        Some(())
    }
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    // a PNG over the side is averaged over blocks; each block its mean
    #[test]
    fn a_png_is_averaged_over_blocks() {
        let img = RgbaImage::from_fn(64, 32, |x, _| image::Rgba([if x < 32 { 0 } else { 200 }, 0, 0, 255]));
        let mut png = Vec::new();
        DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();
        let small = png_blocks(&png, 16).unwrap();
        assert_eq!(small.dimensions(), (4, 2));
        assert_eq!(small.get_pixel(3, 1).0, [200, 0, 0, 255]);
    }

    /// The fixture `name` in tests/data.
    fn fixture(name: &str) -> Vec<u8> {
        fs::read(format!("{}/../../tests/data/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    // a texture over what the budget could decode whole is still reduced,
    // never white: a JPEG decoded at a fraction of its size (baseline and
    // progressive), an interlaced PNG from its first pass
    #[test]
    fn a_texture_is_reduced_without_its_whole_decode() {
        for (name, side, rgb) in [
            ("red256.jpg", 64, [200, 30, 30]),
            ("red256_progressive.jpg", 64, [200, 30, 30]),
            ("interlaced.png", 4, [200, 0, 0]),
        ] {
            let bytes = fixture(name);
            let (w, h) = reader(&bytes).unwrap().into_dimensions().unwrap();
            let (ow, oh) = (w.div_ceil(w.div_ceil(side)), h.div_ceil(w.div_ceil(side)));
            // what the reduced texture costs: not what a whole decode would
            let mut left = cost(ow, oh);
            let small = reduced(bytes, side, &mut left);
            let img = image::load_from_memory(&small).unwrap().into_rgba8();
            assert_eq!(img.dimensions(), (ow, oh), "{name}");
            let px = img.get_pixel(ow - 1, oh - 1).0;
            let near = px.iter().zip(rgb).all(|(&a, b)| a.abs_diff(b) <= 3);
            assert!(near && px[3] == 255, "{name}: {px:?}, not {rgb:?}");
        }
    }

    // what the budget has left bounds a texture too: halved until it fits,
    // and one white pixel when not even that does
    #[test]
    fn a_texture_fits_what_is_left() {
        let mut png = Vec::new();
        DynamicImage::ImageRgba8(RgbaImage::new(64, 32))
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();
        let side = |bytes: &[u8]| reader(bytes).unwrap().into_dimensions().unwrap();
        let mut left = 16 * 8 * 8;
        assert_eq!(side(&reduced(png.clone(), 1024, &mut left)), (16, 8));
        assert_eq!(left, 0);
        assert_eq!(side(&reduced(png.clone(), 1024, &mut 0)), (1, 1));
        let mut plenty = u64::MAX;
        assert_eq!(reduced(png.clone(), 1024, &mut plenty), png);
    }
}

// }}}
