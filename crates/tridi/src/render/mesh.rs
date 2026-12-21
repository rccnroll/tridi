//! A file's meshes on the GPU: drawn with a style, with a copy in their
//! other shading (S) made on demand: flat for a mesh read smooth, smooth
//! for one read flat (an STL, `smooth`).

// ========================================== Imports ========================================== {{{

use std::mem;
use three_d::{
    Blend, Camera, Context, CpuModel, Cull, HasContext, InnerSpace, Model, PhysicalMaterial, RenderTarget, Srgba, Vec3, Vec4, VertexBuffer,
    WriteMask, context,
};
use three_d_asset::{Geometry as Shape, Indices, TriMesh};

use super::{
    RenderError, RenderResult, Shade, Style,
    smooth::{crease_normals, faceted},
};

// }}}

// =========================================== Mesh ============================================ {{{

/// A mesh on the GPU, with what a tint takes off its parts while it's on:
/// their own albedo, and their vertex colors (which three-d multiplies by
/// the albedo: a merged model's base colors are there), parked.
struct Piece {
    model: Model<PhysicalMaterial>,
    albedo: Vec<Srgba>,
    parked: Vec<Option<VertexBuffer<Vec4>>>,
}

/// A file's meshes: one, or a STEP file's solids.
pub(super) struct Mesh {
    /// each piece as read: what the other shading is made from
    cpu: Vec<CpuModel>,
    as_read: Vec<Piece>,
    /// the pieces in their other shading, made the first time S asks for
    /// them, then kept
    other: Option<Vec<Piece>>,
}

impl Mesh {
    /// `m` on the GPU as the first piece.
    pub(super) fn new(ctx: &Context, m: CpuModel) -> RenderResult<Self> {
        let as_read = vec![upload(ctx, &m)?];
        Ok(Self {
            cpu: vec![m],
            as_read,
            other: None,
        })
    }

    /// Adds a piece: a STEP file's solid, as it comes.
    pub(super) fn push(&mut self, ctx: &Context, mut m: CpuModel) -> RenderResult<()> {
        let as_read = upload(ctx, &m)?;
        // the other shading already made gets the new piece too
        if let Some(other) = &mut self.other {
            other.push(upload_other(ctx, &mut m)?);
        }
        self.as_read.push(as_read);
        self.cpu.push(m);
        Ok(())
    }

    /// Draws the pieces with `style`: tint, other shading, back faces, wireframe.
    pub(super) fn draw(&mut self, ctx: &Context, target: &RenderTarget, cam: &Camera, lights: &[&dyn three_d::Light], style: Style) {
        if style.other_shading && self.other.is_none() {
            match self.cpu.iter_mut().map(|m| upload_other(ctx, m)).collect() {
                Ok(other) => self.other = Some(other),
                Err(e) => warn!("no other shading: {e}"),
            }
        }
        let pieces = match &mut self.other {
            Some(other) if style.other_shading => other,
            _ => &mut self.as_read,
        };
        let [r, g, b] = style.tint;
        let tint = (style.shade == Shade::Tint).then(|| Srgba::from([r, g, b, 1.0]));
        let cull = if style.cull { Cull::Back } else { Cull::None };
        // three-d's see-through blend keeps the target's alpha and writes no
        // depth: over a transparent clear the part would leave no trace
        let (write_mask, blend) = if style.solid {
            (WriteMask::COLOR_AND_DEPTH, Blend::Disabled)
        } else {
            (WriteMask::COLOR, Blend::TRANSPARENCY)
        };
        for p in pieces.iter_mut() {
            for ((part, own), parked) in p.model.iter_mut().zip(&p.albedo).zip(&mut p.parked) {
                part.material.albedo = tint.unwrap_or(*own);
                // a tint is one color: the part's vertex colors are parked while
                // it's on (on, colors there: park them; off, none there: back)
                #[expect(deprecated, reason = "three-d 0.19's one way to take a mesh's colors off and put them back")]
                let colors = part.geometry.colors_mut();
                if tint.is_some() == colors.is_some() {
                    mem::swap(colors, parked);
                }
                let see_through = part.material.is_transparent;
                let states = &mut part.material.render_states;
                states.cull = cull;
                if see_through {
                    (states.write_mask, states.blend) = (write_mask, blend);
                }
            }
        }
        let mode = |m| {
            // SAFETY: a state flag on the current context, desktop GL's
            unsafe { ctx.polygon_mode(context::FRONT_AND_BACK, m) };
        };
        if style.wire {
            mode(context::LINE);
        }
        target.render(cam, pieces.iter().flat_map(|p| p.model.into_iter()), lights);
        if style.wire {
            mode(context::FILL);
        }
    }
}

// }}}

// ========================================== Helpers ========================================== {{{

/// `m` on the GPU, with its parts' own albedo.
fn upload(ctx: &Context, m: &CpuModel) -> RenderResult<Piece> {
    let model = Model::<PhysicalMaterial>::new(ctx, m).map_err(|e| RenderError::Mesh(e.into()))?;
    let albedo = model.iter().map(|part| part.material.albedo).collect();
    let parked = model.iter().map(|_| None).collect();
    Ok(Piece { model, albedo, parked })
}

/// `m` on the GPU in its other shading. Each part is swapped for it in
/// place, uploaded, and put back: a part read flat only gets its smooth
/// normals beside its own, not a copy of its vertices.
fn upload_other(ctx: &Context, m: &mut CpuModel) -> RenderResult<Piece> {
    let saved: Vec<Option<Saved>> = (m.geometries.iter_mut())
        .map(|g| match &mut g.geometry {
            Shape::Triangles(t) => Some(other_shading(t)),
            Shape::Points(_) => None,
        })
        .collect();
    let piece = upload(ctx, m);
    for (g, s) in m.geometries.iter_mut().zip(saved) {
        if let (Shape::Triangles(t), Some(s)) = (&mut g.geometry, s) {
            match s {
                Saved::Normals(n) => t.normals = n,
                Saved::Mesh(as_read) => *t = as_read,
            }
        }
    }
    piece
}

/// What `other_shading` took out of a part, to put back.
enum Saved {
    Normals(Option<Vec<Vec3>>),
    Mesh(TriMesh),
}

/// `t` swapped for its other shading: a part read flat (`faceted`) gets
/// normals smoothed up to the crease angle, any other its flat copy.
fn other_shading(t: &mut TriMesh) -> Saved {
    if faceted(t) {
        let smooth = crease_normals(t);
        Saved::Normals(t.normals.replace(smooth))
    } else {
        let flat = flat_normals(t);
        Saved::Mesh(mem::replace(t, flat))
    }
}

/// `mesh` with a normal per face: each triangle its own three vertices (their
/// colors and texture coordinates kept), all with the triangle's normal.
fn flat_normals(mesh: &TriMesh) -> TriMesh {
    let mut order = vec![];
    mesh.for_each_triangle(|i0, i1, i2| order.extend([i0, i1, i2]));
    let pos = pick(&mesh.positions.to_f32(), &order);
    let normals = pos
        .as_chunks::<3>()
        .0
        .iter()
        .flat_map(|[p0, p1, p2]| {
            // a degenerate triangle has no normal: any, but not NaN
            let n = (p1 - p0).cross(p2 - p0);
            [if n.magnitude2() > 0.0 { n.normalize() } else { Vec3::unit_z() }; 3]
        })
        .collect();
    TriMesh {
        positions: three_d_asset::Positions::F32(pos),
        normals: Some(normals),
        colors: mesh.colors.as_deref().map(|v| pick(v, &order)),
        uvs: mesh.uvs.as_deref().map(|v| pick(v, &order)),
        // a normal map would need tangents along the new normals: none
        tangents: None,
        indices: Indices::None,
    }
}

/// The values of `v` at `order`, in that order.
fn pick<T: Copy>(v: &[T], order: &[usize]) -> Vec<T> {
    order.iter().filter_map(|&i| v.get(i).copied()).collect()
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use three_d::vec3;
    use three_d_asset::{Positions, TriMesh};
    #[cfg(feature = "thumbnail")]
    /// One primitive of `mesh`, in a red material.
    pub(in crate::render) fn red(mesh: TriMesh) -> CpuModel {
        use three_d::CpuMaterial;
        use three_d_asset::Primitive;
        CpuModel {
            name: String::new(),
            geometries: vec![Primitive {
                name: String::new(),
                transformation: three_d::Mat4::from_scale(1.0),
                animations: vec![],
                geometry: Shape::Triangles(mesh),
                material_index: Some(0),
            }],
            materials: vec![CpuMaterial {
                albedo: Srgba::RED,
                ..Default::default()
            }],
        }
    }

    // S on a mesh read smooth: the flat copy, every triangle its own three
    // vertices, all with its normal
    #[test]
    fn flat_copy_has_face_normals() {
        let mut quad = TriMesh {
            positions: Positions::F32(vec![
                vec3(0.0, 0.0, 0.0),
                vec3(1.0, 0.0, 0.0),
                vec3(1.0, 1.0, 0.0),
                vec3(0.0, 1.0, 1.0),
            ]),
            indices: Indices::U32(vec![0, 1, 2, 0, 2, 3]),
            ..Default::default()
        };
        quad.compute_normals();
        let t = &mut quad;
        assert!(matches!(other_shading(t), Saved::Mesh(_)));
        assert_eq!((t.positions.len(), t.indices.len()), (6, None));
        let n = t.normals.as_ref().unwrap();
        assert!(n[..3].iter().all(|v| (v - Vec3::unit_z()).magnitude() < 1e-5), "{n:?}");
        assert!(
            n[3..]
                .iter()
                .all(|v| (v - n[3]).magnitude() < 1e-5 && (v.magnitude() - 1.0).abs() < 1e-5)
        );
        assert!((n[3] - Vec3::unit_z()).magnitude() > 0.1, "the second face isn't flat on z");
    }

    // S on an STL, read flat: smooth across the rod's facets, 15° apart,
    // its vertices as they were
    #[test]
    fn an_stl_turns_smooth() {
        use crate::{
            LIGHT,
            model::{Item, Purpose, load},
            test_support::tmp,
        };
        use std::{f32::consts::TAU, fmt::Write as _};
        let at = |k: u16, z: f32| {
            let a = TAU * f32::from(k % 24) / 24.0;
            [a.cos(), a.sin(), z]
        };
        let mut stl = "solid rod\n".to_owned();
        for k in 0..24 {
            for f in [
                [at(k, 0.0), at(k + 1, 0.0), at(k + 1, 1.0)],
                [at(k, 0.0), at(k + 1, 1.0), at(k, 1.0)],
            ] {
                stl += "facet normal 0 0 0\nouter loop\n";
                for [x, y, z] in f {
                    writeln!(stl, "vertex {x} {y} {z}").unwrap();
                }
                stl += "endloop\nendfacet\n";
            }
        }
        let mut model = None;
        load(&tmp("rod.stl", stl.as_bytes()), LIGHT.mesh, Purpose::View, &|| false, &mut |i| {
            if let Item::Mesh(m) = i {
                model = Some(m);
            }
        })
        .unwrap();
        let mut model = model.unwrap();
        let t = match &mut model.geometries[0].geometry {
            Shape::Triangles(t) => Some(t),
            Shape::Points(_) => None,
        }
        .unwrap();
        let flat = t.normals.clone().unwrap();
        assert!(matches!(other_shading(t), Saved::Normals(_)));
        let smooth = t.normals.as_ref().unwrap();
        assert_eq!((t.vertex_count(), smooth.len()), (144, 144));
        let moved = smooth.iter().zip(&flat).filter(|(s, f)| (*s - *f).magnitude() > 0.1).count();
        assert_eq!(moved, 144, "every corner between two facets");
    }
}

// }}}
