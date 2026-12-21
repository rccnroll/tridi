//! The thumbnail: the scene drawn into textures and read back.

// ========================================== Imports ========================================== {{{

use three_d::{ClearState, Context, DepthTexture2D, Interpolation, RenderTarget, Texture2D, Wrapping};
use three_d_asset::{Camera, Vec3, Viewport};

use super::{
    Input, LayerId, RenderResult, Scene, Style,
    headless::{KeepAlive, headless},
    px_f32,
};

// }}}

// ========================================= Offscreen ========================================= {{{

/// GL with no window and no display, to draw a thumbnail with. One per
/// thread: its context is the thread's current one, and another takes its
/// place. Its scenes must be dropped before it.
pub struct Offscreen {
    pub(super) ctx: Context,
    /// after `ctx`: fields drop in order, and GL's handles go before its context
    _keep: KeepAlive,
}

impl Offscreen {
    /// GL on the right GPU: the EGL device numbered `TRIDI_EGL_DEVICE` in the
    /// environment, if set, else one that isn't NVIDIA's, else llvmpipe.
    ///
    /// While EGL starts, the process's stderr (fd 2) is pointed at /dev/null,
    /// to silence what Mesa prints: what another thread writes there then is
    /// lost. `TRIDI_DEBUG` in the environment, to any value, leaves it alone.
    pub fn new() -> RenderResult<Self> {
        let (ctx, keep) = headless()?;
        Ok(Self { ctx, _keep: keep })
    }

    /// A scene of `inputs`, the i-th as the layer `LayerId(i)`, on their box;
    /// with `axes`, the triad at its min corner. `up` is its up axis, `ramp`
    /// and `scale` its colors.
    pub fn scene(&self, inputs: Vec<Input<'_>>, axes: bool, up: Vec3, ramp: [[f32; 3]; 2], scale: [[f32; 3]; 5]) -> RenderResult<Scene> {
        Scene::new(&self.ctx, inputs, axes, up, ramp, scale)
    }

    /// Renders `scene`, one of its own, to a size×size RGBA image, top row
    /// first, the layer `LayerId(i)` with `styles[i]` but for the point size,
    /// which is the thumbnail's. On `bg`, opaque; without one, alpha 0 where
    /// nothing is drawn, straight alpha as PNG wants. Drawn at twice the size
    /// and averaged down 2×2: anti-aliasing for points too, which MSAA doesn't
    /// smooth. `frame` gives the camera, for the viewport of that twice-size
    /// image.
    pub fn draw(&self, scene: &Scene, size: u32, bg: Option<[f32; 3]>, styles: &[Style], frame: &dyn Fn(Viewport) -> Camera) -> Vec<u8> {
        let big = size.saturating_mul(2);
        let color = Texture2D::new_empty::<[u8; 4]>(
            &self.ctx,
            big,
            big,
            Interpolation::Nearest,
            Interpolation::Nearest,
            None,
            Wrapping::ClampToEdge,
            Wrapping::ClampToEdge,
        );
        let depth = DepthTexture2D::new::<f32>(&self.ctx, big, big, Wrapping::ClampToEdge, Wrapping::ClampToEdge);
        let cam = frame(Viewport::new_at_origo(big, big));
        let target = RenderTarget::new(color.as_color_target(None), depth.as_depth_target());
        let [r, g, b, a] = bg.map_or([0.0; 4], |[r, g, b]| [r, g, b, 1.0]);
        target.clear(ClearState::color_and_depth(r, g, b, a, 1.0));
        // points 2 px wide in the final image: at 1 px sparse scans show the gaps
        // between points, and eye-dome lighting outlines each one
        let psize = (px_f32(big) / 128.0).max(2.0);
        let solid = bg.is_none();
        let styles: Vec<(LayerId, Style)> = (0..)
            .map(LayerId)
            .zip(styles)
            .map(|(id, s)| (id, Style { size: psize, solid, ..*s }))
            .collect();
        scene.render(&target, &cam, &styles);
        // three-d's read_color already returns the top row first: no flip
        let mut pixels = target.read_color::<[u8; 4]>();
        let row = usize::try_from(big).unwrap_or(usize::MAX);
        if solid {
            // opaque wherever something was drawn, a see-through part too: its
            // depth is there, its alpha may not be. read_depth is bottom row first
            let depth = target.read_depth();
            for (px, d) in pixels.chunks_exact_mut(row).zip(depth.chunks_exact(row).rev()) {
                for (p, &d) in px.iter_mut().zip(d) {
                    if d < 1.0 {
                        p[3] = u8::MAX;
                    }
                }
            }
        }
        let mut out = Vec::with_capacity(pixels.len());
        for rows in pixels.chunks_exact(row.saturating_mul(2)) {
            let (top, bottom) = rows.split_at(row);
            for (&[p0, p1], &[p2, p3]) in top.as_chunks::<2>().0.iter().zip(bottom.as_chunks::<2>().0) {
                out.extend(mean_2x2([p0, p1, p2, p3]));
            }
        }
        out
    }
}

// }}}

// ========================================== Helpers ========================================== {{{

/// The mean of four RGBA pixels, each color weighted by its alpha: a pixel
/// half covered keeps the object's color at half alpha, not a color mixed
/// with the transparent black around it. All opaque, the plain mean.
fn mean_2x2(quad: [[u8; 4]; 4]) -> [u8; 4] {
    let (mut weighted, mut alpha) = ([0_u32; 3], 0_u32);
    for &[r, g, b, a] in &quad {
        for (w, c) in weighted.iter_mut().zip([r, g, b]) {
            *w += u32::from(c) * u32::from(a);
        }
        alpha += u32::from(a);
    }
    // rounded, and at most 255: a weighted mean of bytes; nothing drawn, black
    let [r, g, b] = weighted.map(|w| {
        (w + (alpha >> 1))
            .checked_div(alpha)
            .map_or(0, |c| u8::try_from(c).unwrap_or(u8::MAX))
    });
    [r, g, b, u8::try_from((alpha + 2) >> 2).unwrap_or(u8::MAX)]
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{
        PointsIn, Shade,
        fixtures::{FOV, framed, iso, on_llvmpipe},
    };

    /// A red disc of points facing up, as the scene's camera frames it.
    fn red_disc(gl: &Offscreen) -> (Scene, Style) {
        let points: Vec<[f32; 3]> = (0..200_u16)
            .flat_map(|row| (0..200_u16).map(move |col| [f32::from(col) / 200.0 - 0.5, f32::from(row) / 200.0 - 0.5, 0.0]))
            .filter(|[x, y, _]| x * x + y * y < 0.25)
            .collect();
        let input = Input::Points(PointsIn {
            points: points.into(),
            colors: None,
            normals: None,
            fields: vec![],
        });
        let scene = gl.scene(vec![input], false, Vec3::unit_z(), [[1.0; 3]; 2], [[1.0; 3]; 5]).unwrap();
        let style = Style {
            shade: Shade::Tint,
            tint: [1.0, 0.0, 0.0],
            ..Style::default()
        };
        (scene, style)
    }

    // no background: alpha 0 where nothing is drawn, the object opaque
    #[test]
    fn transparent_background() {
        let gl = on_llvmpipe();
        let (scene, style) = red_disc(&gl);
        let img = gl.draw(&scene, 64, None, &[style], &framed(&scene));
        let (px, _) = img.as_chunks::<4>();
        for (col, row) in [(0, 0), (63, 0), (0, 63), (63, 63)] {
            assert_eq!(px[row * 64 + col][3], 0, "corner ({col}, {row}): {:?}", px[row * 64 + col]);
        }
        let center = px[32 * 64 + 32];
        assert!(center[3] == 255 && center[0] > 150, "center: {center:?}");
    }

    // the edge pixels the 2×2 downsample half covers keep the object's
    // color: no black halo from the transparent clear
    #[test]
    fn no_fringe_at_edges() {
        let gl = on_llvmpipe();
        let (scene, style) = red_disc(&gl);
        let img = gl.draw(&scene, 64, None, &[style], &framed(&scene));
        let (px, _) = img.as_chunks::<4>();
        let at = |col: usize, row: usize| px[row * 64 + col];
        let mut edges = 0;
        for (row, col) in (1..63).flat_map(|row| (1..63).map(move |col| (row, col))) {
            let p = at(col, row);
            if p[3] == 0 || p[3] == 255 {
                continue;
            }
            edges += 1;
            // eye-dome lighting shades the object unevenly: the color to
            // match is the closest of the opaque pixels around it, and there
            // is one. Straight
            // alpha, as PNG wants: the color needs no un-premultiplying
            let off = (row - 1..=row + 1)
                .flat_map(|r| (col - 1..=col + 1).map(move |c| (c, r)))
                .map(|(c, r)| at(c, r))
                .filter(|q| q[3] == 255)
                .map(|q| (0..3).map(|i| p[i].abs_diff(q[i])).max().unwrap_or(0))
                .min();
            assert!(
                off.is_some_and(|off| off <= 40),
                "edge pixel {p:?} at ({col}, {row}) is {off:?} off"
            );
        }
        assert!(edges > 20, "{edges} edge pixels");
    }

    // a see-through mesh over nothing still shows: three-d blends it keeping
    // the target's alpha, which over a transparent clear would stay 0
    #[test]
    fn translucent_mesh_shows() {
        use three_d::{CpuMaterial, CpuModel, Srgba};
        use three_d_asset::{Geometry, Positions, Primitive, TriMesh};
        let gl = on_llvmpipe();
        let mut quad = TriMesh {
            positions: Positions::F32(vec![
                Vec3::new(-0.5, -0.5, 0.0),
                Vec3::new(0.5, -0.5, 0.0),
                Vec3::new(0.5, 0.5, 0.0),
                Vec3::new(-0.5, 0.5, 0.0),
            ]),
            indices: three_d_asset::Indices::U32(vec![0, 1, 2, 0, 2, 3]),
            ..Default::default()
        };
        quad.compute_normals();
        let model = CpuModel {
            name: String::new(),
            geometries: vec![Primitive {
                name: String::new(),
                transformation: three_d::Mat4::from_scale(1.0),
                animations: vec![],
                geometry: Geometry::Triangles(quad),
                material_index: Some(0),
            }],
            materials: vec![CpuMaterial {
                albedo: Srgba::new(255, 0, 0, 128),
                ..Default::default()
            }],
        };
        let scene = gl
            .scene(vec![Input::Mesh(model)], false, Vec3::unit_z(), [[0.0; 3]; 2], [[0.0; 3]; 5])
            .unwrap();
        let img = gl.draw(&scene, 64, None, &[Style::default()], &framed(&scene));
        let center = img.as_chunks::<4>().0[32 * 64 + 32];
        assert!(center[3] > 200 && center[0] > 100 && center[1] < 60, "center: {center:?}");
    }

    // with a background, opaque everywhere, as before
    #[test]
    fn opaque_background_unchanged() {
        let gl = on_llvmpipe();
        let (scene, style) = red_disc(&gl);
        let img = gl.draw(&scene, 64, Some([0.925, 0.937, 0.957]), &[style], &framed(&scene));
        assert!(img.as_chunks::<4>().0.iter().all(|p| p[3] == 255), "a see-through pixel");
    }

    // a thumbnail on llvmpipe (no GPU needed): right size, not all
    // background, and not upside down (a heavy blob at the top, Z up)
    #[test]
    fn thumbnail_llvmpipe() {
        let gl = on_llvmpipe();
        let mut pts: Vec<[f32; 3]> = (0..50_u16)
            .flat_map(|row| (0..40_u16).map(move |col| [f32::from(col) / 40.0 - 0.5, f32::from(row) / 50.0 - 0.5, 1.0]))
            .collect();
        pts.extend((0..20_u16).map(|i| [0.0, 0.0, f32::from(i) / 20.0]));
        let cols = vec![[0; 3]; pts.len()];
        let input = Input::Points(PointsIn {
            points: pts.into(),
            colors: Some(cols),
            normals: None,
            fields: vec![],
        });
        let scene = gl.scene(vec![input], false, Vec3::unit_z(), [[0.0; 3]; 2], [[0.0; 3]; 5]).unwrap();
        let img = gl.draw(&scene, 64, Some([1.0, 1.0, 1.0]), &[Style::default()], &framed(&scene));
        assert_eq!(img.len(), 64 * 64 * 4);
        let dark = |rows: &[u8]| rows.chunks(4).filter(|p| p[0] < 128).count();
        let (top, bottom) = img.split_at(64 * 32 * 4);
        assert!(dark(top) > 50, "only {} dark pixels on top", dark(top));
        assert!(dark(top) > dark(bottom), "upside down: top {} bottom {}", dark(top), dark(bottom));
    }

    // one layer, each shade gives the color it should at the center: a
    // square of points on z = 0, normals up, a field 0..1 along x
    #[test]
    fn shades_on_llvmpipe() {
        let gl = on_llvmpipe();
        let points: Vec<[f32; 3]> = (0..200_u16)
            .flat_map(|row| (0..200_u16).map(move |col| [f32::from(col) / 200.0 - 0.5, f32::from(row) / 200.0 - 0.5, 0.0]))
            .collect();
        let n = points.len();
        let field = points.iter().map(|p| p[0] + 0.5).collect();
        let input = Input::Points(PointsIn {
            points: points.into(),
            colors: Some(vec![[0, 255, 0]; n]),
            normals: Some(vec![[0.0, 0.0, 1.0]; n].into()),
            fields: vec![field],
        });
        // the scale red, yellow, green, cyan, blue: not the ramp's red to blue
        let scale = [[1.0, 0.0, 0.0], [0.5, 0.5, 0.0], [0.0, 1.0, 0.0], [0.0, 0.5, 0.5], [0.0, 0.0, 1.0]];
        let scene = gl
            .scene(vec![input], false, Vec3::unit_z(), [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0]], scale)
            .unwrap();
        let center = |shade, tint| {
            let style = Style {
                shade,
                tint,
                ..Style::default()
            };
            let img = gl.draw(&scene, 64, Some([1.0, 1.0, 1.0]), &[style], &framed(&scene));
            let i = (32 * 64 + 32) * 4;
            [img[i], img[i + 1], img[i + 2]].map(i32::from)
        };
        let [r, g, b] = center(Shade::Tint, [1.0, 0.0, 0.0]);
        assert!(r > 180 && g < 30 && b < 30, "tint: {r} {g} {b}");
        let [r, g, b] = center(Shade::Rgb, [1.0, 0.0, 0.0]);
        assert!(g > 180 && r < 30 && b < 30, "rgb: {r} {g} {b}");
        // (0.5, 0.5, 1.0), darkened a little by the eye-dome lighting
        let [r, g, b] = center(Shade::Normals, [0.0; 3]);
        assert!(b > 180 && (r - g).abs() < 8 && (b - 2 * r).abs() < 16, "normals: {r} {g} {b}");
        // halfway along x: the scale's middle stop, green
        for shade in [Shade::Field(0), Shade::Axis(0)] {
            let [r, g, b] = center(shade, [0.0; 3]);
            assert!(g > 180 && r < 40 && b < 40, "{shade:?}: {r} {g} {b}");
        }
        // all at z = 0: the height ramp's low end, red
        let [r, g, b] = center(Shade::Height, [0.0; 3]);
        assert!(r > 180 && g < 30 && b < 30, "height: {r} {g} {b}");
    }

    /// `scene` through `cam` at `size` px, background `bg`, RGBA top row first.
    fn draw(ctx: &Context, scene: &Scene, cam: &Camera, size: u32, bg: [f32; 3], styles: &[Style]) -> Vec<u8> {
        let color = Texture2D::new_empty::<[u8; 4]>(
            ctx,
            size,
            size,
            Interpolation::Nearest,
            Interpolation::Nearest,
            None,
            Wrapping::ClampToEdge,
            Wrapping::ClampToEdge,
        );
        let depth = DepthTexture2D::new::<f32>(ctx, size, size, Wrapping::ClampToEdge, Wrapping::ClampToEdge);
        let target = RenderTarget::new(color.as_color_target(None), depth.as_depth_target());
        let [r, g, b] = bg;
        target.clear(ClearState::color_and_depth(r, g, b, 1.0, 1.0));
        let styles: Vec<(LayerId, Style)> = (0..).map(LayerId).zip(styles.iter().copied()).collect();
        scene.render(&target, cam, &styles);
        target.read_color::<[u8; 4]>().into_iter().flatten().collect()
    }

    // a sparse sphere: the far side, seen through gaps in the near one,
    // keeps at least half its color; no black specks
    #[test]
    fn edl_darkens_by_half_at_most() {
        let gl = on_llvmpipe();
        // points spread over a sphere on a golden-angle spiral
        let n = 1500_u16;
        let points: Vec<[f32; 3]> = (0..n)
            .map(|i| {
                let z = 1.0 - 2.0 * (f32::from(i) + 0.5) / f32::from(n);
                let (r, a) = ((1.0 - z * z).sqrt(), f32::from(i) * 2.399_963);
                [r * a.cos(), r * a.sin(), z]
            })
            .collect();
        let input = Input::Points(PointsIn {
            points: points.into(),
            colors: None,
            normals: None,
            fields: vec![],
        });
        let scene = gl.scene(vec![input], false, Vec3::unit_z(), [[1.0; 3]; 2], [[1.0; 3]; 5]).unwrap();
        let style = Style {
            shade: Shade::Tint,
            tint: [1.0, 0.0, 0.0],
            size: 4.0,
            ..Style::default()
        };
        // on blue: a pixel with no blue left is all points
        let img = gl.draw(&scene, 128, Some([0.0, 0.0, 1.0]), &[style], &framed(&scene));
        let (pixels, _) = img.as_chunks::<4>();
        let covered: Vec<u8> = pixels.iter().filter(|p| p[2] < 10).map(|p| p[0]).collect();
        assert!(covered.len() > 200, "{} covered pixels", covered.len());
        let darkest = covered.iter().min().copied().unwrap_or(0);
        assert!(darkest >= 120, "a point darkened to red {darkest}");
    }

    // eye-dome lighting outlines points in orthographic as in perspective:
    // a sparse grid of white points on blue, each point darkened at its edges
    #[test]
    fn edl_in_ortho() {
        let gl = on_llvmpipe();
        let points: Vec<[f32; 3]> = (0..40_u16)
            .flat_map(|row| (0..40_u16).map(move |col| [f32::from(col) / 40.0 - 0.5, f32::from(row) / 40.0 - 0.5, 0.0]))
            .collect();
        let input = Input::Points(PointsIn {
            points: points.into(),
            colors: None,
            normals: None,
            fields: vec![],
        });
        let scene = gl.scene(vec![input], false, Vec3::unit_z(), [[1.0; 3]; 2], [[1.0; 3]; 5]).unwrap();
        let style = Style {
            shade: Shade::Tint,
            tint: [1.0; 3],
            size: 3.0,
            ..Style::default()
        };
        // how dark the points' pixels went, all told: not the background's
        let darkness = |img: &[u8]| -> u64 {
            let (px, _) = img.as_chunks::<4>();
            px.iter().filter(|p| p[2] < 200 || p[0] > 60).map(|p| u64::from(255 - p[0])).sum()
        };
        let mut cam = iso(&scene.bounds(), scene.up(), Viewport::new_at_origo(256, 256));
        let persp = darkness(&draw(&gl.ctx, &scene, &cam, 256, [0.0, 0.0, 1.0], &[style]));
        let (near, far) = (cam.z_near(), cam.z_far());
        cam.set_orthographic_projection(2.0 * (FOV.to_radians() / 2.0).tan(), near, far);
        let ortho = darkness(&draw(&gl.ctx, &scene, &cam, 256, [0.0, 0.0, 1.0], &[style]));
        assert!(persp > 1000, "perspective outlines nothing: {persp}");
        assert!(ortho * 2 > persp, "ortho outlines {ortho}, perspective {persp}");
    }

    // a field's NaN and infinite values show as its low end, not as
    // whatever the shader makes of clamp(NaN)
    #[test]
    fn non_finite_field_is_the_ramp_start() {
        let gl = on_llvmpipe();
        let points: Vec<[f32; 3]> = (0..100_u16)
            .flat_map(|row| (0..100_u16).map(move |col| [f32::from(col) / 100.0 - 0.5, f32::from(row) / 100.0 - 0.5, 0.0]))
            .collect();
        let odd = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY];
        let mut field: Vec<f32> = (0..points.len()).map(|k| odd[k % 3]).collect();
        // the range is 0..1 from the two finite values, far from the center
        (field[0], field[points.len() - 1]) = (0.0, 1.0);
        let input = Input::Points(PointsIn {
            points: points.into(),
            colors: None,
            normals: None,
            fields: vec![field],
        });
        let scale = [[1.0, 0.0, 0.0], [0.5, 0.5, 0.0], [0.0, 1.0, 0.0], [0.0, 0.5, 0.5], [0.0, 0.0, 1.0]];
        let scene = gl
            .scene(vec![input], false, Vec3::unit_z(), [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0]], scale)
            .unwrap();
        let style = Style {
            shade: Shade::Field(0),
            ..Style::default()
        };
        let img = gl.draw(&scene, 64, Some([1.0, 1.0, 1.0]), &[style], &framed(&scene));
        for (col, row) in [(32, 32), (31, 32), (32, 31), (20, 40)] {
            let at = (row * 64 + col) * 4;
            let [red, green, blue] = [img[at], img[at + 1], img[at + 2]].map(i32::from);
            assert!(red > 150 && green < 30 && blue < 30, "({col}, {row}): {red} {green} {blue}");
        }
    }

    // a NaN or infinite normal (PCL's, where it couldn't estimate one) shows
    // as the zero normal, mid-grey, not as whatever the shader makes of NaN
    #[test]
    fn non_finite_normal_is_the_zero_normal() {
        let gl = on_llvmpipe();
        let points: Vec<[f32; 3]> = (0..100_u16)
            .flat_map(|row| (0..100_u16).map(move |col| [f32::from(col) / 100.0 - 0.5, f32::from(row) / 100.0 - 0.5, 0.0]))
            .collect();
        let odd = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY];
        let draw = |normals: Vec<[f32; 3]>| {
            let input = Input::Points(PointsIn {
                points: points.as_slice().into(),
                colors: None,
                normals: Some(normals.into()),
                fields: vec![],
            });
            let scene = gl.scene(vec![input], false, Vec3::unit_z(), [[1.0; 3]; 2], [[1.0; 3]; 5]).unwrap();
            let style = Style {
                shade: Shade::Normals,
                ..Style::default()
            };
            gl.draw(&scene, 64, Some([1.0, 1.0, 1.0]), &[style], &framed(&scene))
        };
        let odd = draw((0..points.len()).map(|k| [odd[k % 3], 0.0, odd[(k + 1) % 3]]).collect());
        let zero = draw(vec![[0.0; 3]; points.len()]);
        assert!(odd == zero, "non-finite normals drawn unlike the zero normal");
    }
}

// }}}
