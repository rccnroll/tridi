//! A thumbnail without a window: what tridi-cli's `tridi thumb` draws.

// ========================================== Imports ========================================== {{{

use std::path::Path;

use crate::{
    LIGHT, LoadError, RenderError,
    color::{auto_shade, own_colors},
    model::{Item, Purpose, is_gltf, load, up_for},
    render::{Input, PointsIn, Scene, Shade, Style, headless, offscreen},
    theme::THUMB_RAMP,
};

// }}}

// ========================================== Errors =========================================== {{{

/// Why no thumbnail.
#[derive(Debug, thiserror::Error)]
pub enum ThumbnailError {
    #[error(transparent)]
    Load(#[from] LoadError),
    #[error(transparent)]
    Render(#[from] RenderError),
}

pub type ThumbnailResult<T> = Result<T, ThumbnailError>;

// }}}

// ========================================= Thumbnail ========================================= {{{

/// `size` x `size` RGBA pixels, top row first, and how many STEP solids
/// didn't make it in time.
#[derive(Debug)]
pub struct Thumbnail {
    pub rgba: Vec<u8>,
    pub skipped: usize,
}

/// Draws `path` the way the file manager shows it: coarse STEP, what came
/// in time, no axis triad, on no background. Its tones are mid ones, the same
/// for a light or a dark file manager.
pub fn thumbnail(path: &Path, size: u32) -> ThumbnailResult<Thumbnail> {
    // a STEP file's solids come one by one: the thumbnail is what came in time
    let (mut inputs, mut styles) = (vec![], vec![]);
    let skipped = load(path, crate::MESH, Purpose::Thumbnail { size }, &|| false, &mut |item| {
        let (input, shade) = match item {
            // one file: its own colors, else the Z ramp; no fields nor
            // normals, which it doesn't show, to upload
            Item::Cloud(c, _) => {
                let shade = auto_shade(own_colors(&c, None).is_some(), false);
                let points = PointsIn {
                    points: c.points.into(),
                    colors: c.colors,
                    normals: None,
                    fields: vec![],
                };
                (Input::Points(points), shade)
            }
            Item::Mesh(m) => (Input::Mesh(m), Shade::Rgb),
        };
        inputs.push(input);
        styles.push(Style { shade, ..Style::default() });
    })?;
    let (ctx, _keep) = headless()?;
    // no axis triad: at thumbnail size it's only noise. The scale is only
    // for fields, which a thumbnail doesn't show
    let scene = Scene::new(&ctx, inputs, false, up_for(is_gltf(path)), THUMB_RAMP, LIGHT.scale())?;
    Ok(Thumbnail {
        rgba: offscreen(&ctx, &scene, size, None, &styles),
        skipped,
    })
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::llvmpipe;
    use std::{env, fs, path::PathBuf};

    fn data(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/data").join(name)
    }

    // renders on llvmpipe without a display, as in CI
    #[test]
    fn draws_a_cloud() {
        llvmpipe();
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/data/rgb_ascii.pcd");
        let t = thumbnail(&p, 64).unwrap();
        assert_eq!((t.rgba.len(), t.skipped), (64 * 64 * 4, 0));
        let (pixels, _) = t.rgba.as_chunks::<4>();
        assert!(pixels.iter().any(|px| px[3] == 255), "something drawn");
        assert_eq!(pixels[0][3], 0, "a background in the corner");
    }

    /// Guards the thumbnails against the viewer's color rework: the pixels,
    /// alpha included, stay what they were. `TRIDI_WRITE_GOLDEN=1` rewrites
    /// the goldens.
    #[test]
    fn thumbnails_unchanged() {
        llvmpipe();
        for (file, golden) in [
            ("rgb_ascii.pcd", "rgb_ascii"),
            ("golden/ramp.pcd", "ramp"),
            ("open3d_box.glb", "open3d_box"),
        ] {
            let t = thumbnail(&data(file), 128).unwrap();
            let g = data(&format!("golden/{golden}.rgba"));
            if env::var_os("TRIDI_WRITE_GOLDEN").is_some() {
                fs::write(&g, &t.rgba).unwrap();
                continue;
            }
            let want = fs::read(&g).unwrap();
            assert_eq!(t.rgba.len(), want.len(), "{file}: size");
            let worst = t.rgba.iter().zip(&want).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            assert!(worst <= 3, "{file}: a pixel moved by {worst}");
        }
    }
}

// }}}
