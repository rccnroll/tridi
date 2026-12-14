//! A file's meshes on the GPU: drawn with a style, with a flat-shaded copy
//! made on demand.

// ========================================== Imports ========================================== {{{

use std::mem;
use three_d::{
    Blend, Camera, Context, CpuModel, Cull, HasContext, InnerSpace, Model, PhysicalMaterial, RenderTarget, Srgba, Vec3, Vec4, VertexBuffer,
    WriteMask, context,
};
use three_d_asset::{Geometry as Shape, Indices};

use super::{RenderError, RenderResult, Shade, Style};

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
    /// each piece as read: what the flat copy is made from
    cpu: Vec<CpuModel>,
    smooth: Vec<Piece>,
    /// the pieces with a normal per face, made the first time S asks for
    /// them, then kept
    flat: Option<Vec<Piece>>,
}

impl Mesh {
    /// `m` on the GPU as the first piece.
    pub(super) fn new(ctx: &Context, m: CpuModel) -> RenderResult<Self> {
        let smooth = vec![upload(ctx, &m)?];
        Ok(Self {
            cpu: vec![m],
            smooth,
            flat: None,
        })
    }

    /// Adds a piece: a STEP file's solid, as it comes.
    pub(super) fn push(&mut self, ctx: &Context, m: CpuModel) -> RenderResult<()> {
        let smooth = upload(ctx, &m)?;
        // a flat copy already made gets the new piece too
        if let Some(flat) = &mut self.flat {
            flat.push(upload(ctx, &flat_normals(&m))?);
        }
        self.smooth.push(smooth);
        self.cpu.push(m);
        Ok(())
    }

    /// Draws the pieces with `style`: tint, flat copy, back faces, wireframe.
    pub(super) fn draw(&mut self, ctx: &Context, target: &RenderTarget, cam: &Camera, lights: &[&dyn three_d::Light], style: Style) {
        if style.flat && self.flat.is_none() {
            match self.cpu.iter().map(|m| upload(ctx, &flat_normals(m))).collect() {
                Ok(flat) => self.flat = Some(flat),
                Err(e) => warn!("no flat shading: {e}"),
            }
        }
        let pieces = match &mut self.flat {
            Some(flat) if style.flat => flat,
            _ => &mut self.smooth,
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
    let model = Model::<PhysicalMaterial>::new(ctx, m).map_err(RenderError::Mesh)?;
    let albedo = model.iter().map(|part| part.material.albedo).collect();
    let parked = model.iter().map(|_| None).collect();
    Ok(Piece { model, albedo, parked })
}

/// `model` with a normal per face: each triangle its own three vertices (their
/// colors and texture coordinates kept), all with the triangle's normal.
fn flat_normals(model: &CpuModel) -> CpuModel {
    let mut model = model.clone();
    for prim in &mut model.geometries {
        let Shape::Triangles(mesh) = &mut prim.geometry else { continue };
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
        mesh.positions = three_d_asset::Positions::F32(pos);
        mesh.normals = Some(normals);
        mesh.colors = mesh.colors.as_deref().map(|v| pick(v, &order));
        mesh.uvs = mesh.uvs.as_deref().map(|v| pick(v, &order));
        // a normal map would need tangents along the new normals: none
        mesh.tangents = None;
        mesh.indices = Indices::None;
    }
    model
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
    use three_d::{CpuMaterial, vec3};
    use three_d_asset::{Positions, Primitive, TriMesh};
    /// One primitive of `mesh`, in a red material.
    pub(in crate::render) fn red(mesh: TriMesh) -> CpuModel {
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

    // the flat copy: every triangle its own three vertices, all with its normal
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
        let flat = flat_normals(&red(quad));
        let t = (flat.geometries.first())
            .and_then(|g| match &g.geometry {
                Shape::Triangles(t) => Some(t),
                Shape::Points(_) => None,
            })
            .unwrap();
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
}

// }}}
