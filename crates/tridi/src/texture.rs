//! A model's texture, at most as big as it is drawn: a 540 KB PNG can say
//! 16384 x 8192 pixels, half a GiB once decoded, and three-d-asset holds it
//! twice before the GPU takes its own copy. A file's size says nothing of
//! that, so its pixels are counted from its header, before it is decoded.
//!
//! Past what `purpose` draws (`Purpose::texture_side`), or what the model's
//! budget has left, the texture is reduced: a PNG streamed a row at a time
//! and averaged over k x k blocks, never held whole; a JPEG (or an
//! interlaced PNG, whose rows come in seven passes) decoded whole if the
//! budget can hold it, then scaled. One the budget can't decode is one white
//! pixel: the material's own color shows. The model always opens.

// ========================================== Imports ========================================== {{{

use image::{DynamicImage, ImageFormat, ImageReader, RgbaImage, imageops::FilterType};
use std::io::{self, Cursor};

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
    let (ow, oh) = (w.div_ceil(k), h.div_ceil(k));
    if k == 1 {
        *left = left.saturating_sub(cost(w, h));
        return bytes;
    }
    let small = png_blocks(&bytes, k)
        .or_else(|| {
            // decoded whole: only if what's left holds it too
            let whole = u64::from(w) * u64::from(h) * 4;
            (whole + cost(ow, oh) <= *left).then(|| decoded(&bytes, ow, oh)).flatten()
        })
        .unwrap_or_else(|| RgbaImage::from_pixel(1, 1, image::Rgba([255; 4])));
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

/// The image decoded whole, then scaled to `w` x `h`.
fn decoded(bytes: &[u8], w: u32, h: u32) -> Option<RgbaImage> {
    let img = reader(bytes).ok()?.decode().ok()?;
    Some(img.resize_exact(w, h, FilterType::Triangle).into_rgba8())
}

/// A non-interlaced PNG averaged over `k` x `k` blocks, a row at a time:
/// what it holds is a row in and a row of sums. None for anything else.
#[expect(clippy::integer_division, reason = "a pixel's block, and a block's mean rounded down")]
fn png_blocks(bytes: &[u8], k: u32) -> Option<RgbaImage> {
    let mut dec = png::Decoder::new(Cursor::new(bytes));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = dec.read_info().ok()?;
    let height = reader.info().height;
    if reader.info().interlaced {
        return None;
    }
    let channels = match reader.output_color_type().0 {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Indexed => return None,
    };
    let mut out = RgbaImage::new(reader.info().width.div_ceil(k), height.div_ceil(k));
    let block = usize::try_from(k).ok()?;
    // per block of the row: the sum of each channel, and how many pixels
    let mut sums = vec![([0_u64; 4], 0_u64); usize::try_from(out.width()).ok()?];
    let mut row_at = 0;
    while let Some(row) = reader.next_row().ok()? {
        for (x, px) in row.data().chunks_exact(channels).enumerate() {
            let rgba = match *px {
                [gray] => [gray, gray, gray, 255],
                [gray, alpha] => [gray, gray, gray, alpha],
                [red, green, blue] => [red, green, blue, 255],
                [red, green, blue, alpha] => [red, green, blue, alpha],
                _ => [0; 4],
            };
            if let Some((sum, count)) = sums.get_mut(x / block) {
                for (total, v) in sum.iter_mut().zip(rgba) {
                    *total += u64::from(v);
                }
                *count += 1;
            }
        }
        row_at += 1;
        // a block's last row, or the image's: the blocks are done
        if row_at % k == 0 || row_at == height {
            for (x, (sum, count)) in sums.iter_mut().enumerate() {
                let mean = sum.map(|total| u8::try_from(total / (*count).max(1)).unwrap_or(u8::MAX));
                out.put_pixel(u32::try_from(x).ok()?, (row_at - 1) / k, image::Rgba(mean));
                (*sum, *count) = ([0; 4], 0);
            }
        }
    }
    Some(out)
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;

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
