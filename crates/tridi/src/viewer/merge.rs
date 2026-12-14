//! A model's parts merged for the window. Each part is a draw call every
//! frame, and a CAD export colored face by face (an OBJ with a material a
//! triangle) has hundreds of thousands of them: the window drew 100k a frame
//! and lagged by seconds. So the window draws as one mesh every part that
//! differs from the others only by its base color:
//!
//! - untextured opaque parts whose materials are alike but for the base
//!   color: their base color is baked into their vertex colors, and the
//!   mesh's material is that material in white (three-d multiplies the two);
//! - a textured or see-through part: with the parts of its own material
//!   alone. A texture can't be baked into a color, and three-d draws a part
//!   see-through by its material's alpha.
//!
//! A part's placement is baked into its positions and normals: one mesh has
//! one. What the window does with a mesh keeps working on the merged one:
//! picking and framing go by the placed box, which is the same; a tint
//! replaces the colors (`render::mesh`); flat and smooth work per triangle.
//! A group of one part is left as it is: there is nothing to draw fewer of,
//! and a big part isn't copied. The thumbnail draws its model once, as read.

// ========================================== Imports ========================================== {{{

use std::{collections::HashMap, iter::repeat_n};
use three_d::{CpuMaterial, CpuModel, Mat4, Matrix, SquareMatrix, Srgba, Vec2, Vec3, Vec4};
use three_d_asset::{Geometry, Indices, Positions, Primitive, TriMesh};
use tridi_formats::color_byte;

// }}}

// =========================================== Merge =========================================== {{{

/// What parts merge by: the material's look but for its base color, or, for
/// a textured or see-through part, the material itself.
#[derive(PartialEq, Eq, Hash)]
enum Group {
    /// the material's `Debug` with a white base color and no name: every
    /// field of it, a field three-d-asset adds included
    Look(String),
    Material(Option<usize>),
}

/// `model` with its parts merged into as few as draw it the same (the module's
/// doc). A part that isn't triangles stays as it is.
pub(crate) fn merged(model: CpuModel) -> CpuModel {
    let CpuModel {
        name,
        geometries,
        materials,
    } = model;
    let looks: Vec<Option<String>> = materials.iter().map(look).collect();
    let mut groups: Vec<(Group, Vec<Primitive>)> = vec![];
    let mut at: HashMap<Group, usize> = HashMap::new();
    let mut others = vec![];
    for part in geometries {
        if !matches!(part.geometry, Geometry::Triangles(_)) {
            others.push(part);
            continue;
        }
        let key = match part.material_index.and_then(|i| looks.get(i).cloned().flatten()) {
            Some(l) => Group::Look(l),
            None => Group::Material(part.material_index),
        };
        let k = *at.entry(key).or_insert_with_key(|key| {
            groups.push((clone_key(key), vec![]));
            groups.len() - 1
        });
        if let Some((_, parts)) = groups.get_mut(k) {
            parts.push(part);
        }
    }
    // the materials kept where they are, so a part kept as it is (a lone
    // one, points) still names its own; a baked group's white one goes after
    let mut out = CpuModel {
        name,
        geometries: others,
        materials: materials.clone(),
    };
    for (key, parts) in groups {
        // nothing to draw fewer of: as it is
        if parts.len() == 1 {
            out.geometries.extend(parts);
            continue;
        }
        let first = parts.first().and_then(|p| p.material_index);
        let baked = matches!(key, Group::Look(_));
        let slot = if baked {
            first.and_then(|i| materials.get(i)).map(|m| {
                out.materials.push(CpuMaterial {
                    albedo: Srgba::WHITE,
                    ..m.clone()
                });
                out.materials.len() - 1
            })
        } else {
            first
        };
        out.geometries.push(Primitive {
            name: String::new(),
            transformation: Mat4::identity(),
            animations: vec![],
            geometry: Geometry::Triangles(concat(parts, baked.then_some(materials.as_slice()))),
            material_index: slot,
        });
    }
    out
}

// }}}

// ========================================== Helpers ========================================== {{{

/// What the material `m` looks like but for its base color, None if it is
/// textured or see-through (merged only with its own parts).
fn look(m: &CpuMaterial) -> Option<String> {
    let textured = [
        &m.albedo_texture,
        &m.metallic_roughness_texture,
        &m.occlusion_metallic_roughness_texture,
        &m.occlusion_texture,
        &m.normal_texture,
        &m.emissive_texture,
        &m.transmission_texture,
    ]
    .iter()
    .any(|t| t.is_some());
    if textured || m.albedo.a != 255 {
        return None;
    }
    let plain = CpuMaterial {
        name: String::new(),
        albedo: Srgba::WHITE,
        ..m.clone()
    };
    Some(format!("{plain:?}"))
}

/// `Group` isn't `Clone`: its string is the one map key copied once a group.
fn clone_key(k: &Group) -> Group {
    match k {
        Group::Look(s) => Group::Look(s.clone()),
        Group::Material(i) => Group::Material(*i),
    }
}

/// `parts`, all triangles, as one mesh in the model's space: positions and
/// normals placed, indices offset. With `materials` (a group of one look)
/// each vertex's color is its own times its part's base color, uvs and
/// tangents dropped: untextured. Otherwise colors, uvs, tangents are kept,
/// white or zero for a part without them; tangents only if every part has
/// them. Each part is dropped as soon as it's copied.
fn concat(parts: Vec<Primitive>, materials: Option<&[CpuMaterial]>) -> TriMesh {
    let meshes = || {
        parts.iter().filter_map(|p| match &p.geometry {
            Geometry::Triangles(t) => Some(t),
            Geometry::Points(_) => None,
        })
    };
    let vertices: usize = meshes().map(TriMesh::vertex_count).sum();
    let normals = meshes().all(|t| t.normals.is_some());
    let colors = materials.is_some() || meshes().any(|t| t.colors.is_some());
    let uvs = materials.is_none() && meshes().any(|t| t.uvs.is_some());
    let tangents = materials.is_none() && meshes().all(|t| t.tangents.is_some());
    let mut out = Attributes {
        positions: Vec::with_capacity(vertices),
        normals: room(normals, vertices),
        colors: room(colors, vertices),
        uvs: room(uvs, vertices),
        tangents: room(tangents, vertices),
        indices: vec![],
    };
    for p in parts {
        let Geometry::Triangles(t) = p.geometry else { continue };
        let base = p.material_index.and_then(|i| materials?.get(i)).map_or(Srgba::WHITE, |m| m.albedo);
        out.push(&t, p.transformation, base);
    }
    out.mesh()
}

/// A merged mesh as it's built: what it will have, vertex by vertex.
struct Attributes {
    positions: Vec<Vec3>,
    normals: Option<Vec<Vec3>>,
    colors: Option<Vec<Srgba>>,
    uvs: Option<Vec<Vec2>>,
    tangents: Option<Vec<Vec4>>,
    indices: Vec<u32>,
}

impl Attributes {
    /// The part `t`, placed by `place`, its colors times `base`.
    fn push(&mut self, t: &TriMesh, place: Mat4, base: Srgba) {
        // NOTE: a window's model is at most 2 GiB of file (`Purpose::model_bytes`),
        // well under 4G vertices: the offsets fit
        let offset = u32::try_from(self.positions.len()).unwrap_or(u32::MAX);
        let index = |i: usize| u32::try_from(i).unwrap_or(u32::MAX).saturating_add(offset);
        t.for_each_triangle(|a, b, c| self.indices.extend([index(a), index(b), index(c)]));
        self.positions
            .extend(positions(&t.positions).map(|p| (place * p.extend(1.0)).truncate()));
        // normals move by the inverse transpose, so a stretched part's stay across its faces
        let to_normal = place.invert().map_or(place, |inv| inv.transpose());
        if let (Some(out), Some(n)) = (&mut self.normals, &t.normals) {
            out.extend(n.iter().map(|n| {
                let n = (to_normal * n.extend(0.0)).truncate();
                if three_d::InnerSpace::magnitude2(n) > 0.0 {
                    three_d::InnerSpace::normalize(n)
                } else {
                    n
                }
            }));
        }
        let n = t.vertex_count();
        if let Some(out) = &mut self.colors {
            match &t.colors {
                Some(c) => out.extend(c.iter().map(|c| times(*c, base))),
                None => out.extend(repeat_n(base, n)),
            }
        }
        if let Some(out) = &mut self.uvs {
            match &t.uvs {
                Some(uv) => out.extend(uv),
                None => out.extend(repeat_n(Vec2::new(0.0, 0.0), n)),
            }
        }
        if let (Some(out), Some(tg)) = (&mut self.tangents, &t.tangents) {
            out.extend(tg);
        }
    }

    fn mesh(self) -> TriMesh {
        TriMesh {
            positions: Positions::F32(self.positions),
            indices: Indices::U32(self.indices),
            normals: self.normals,
            tangents: self.tangents,
            uvs: self.uvs,
            colors: self.colors,
        }
    }
}

/// Room for `n` values if `on`: an attribute the merged mesh has.
fn room<T>(on: bool, n: usize) -> Option<Vec<T>> {
    on.then(|| Vec::with_capacity(n))
}

/// A part's positions in f32, as the GPU takes them.
fn positions(p: &Positions) -> Box<dyn Iterator<Item = Vec3> + '_> {
    match p {
        Positions::F32(v) => Box::new(v.iter().copied()),
        Positions::F64(v) => Box::new(v.iter().map(|p| p.cast().unwrap_or(Vec3::new(0.0, 0.0, 0.0)))),
    }
}

/// The color `a` times `b`, as three-d's shader multiplies a vertex color by
/// a base color: in linear light, then back to sRGB bytes.
fn times(color: Srgba, by: Srgba) -> Srgba {
    let (lhs, rhs) = (color.to_linear_srgb(), by.to_linear_srgb());
    let srgb = |linear: f32| {
        let encoded = if linear <= 0.003_130_8 {
            12.92 * linear
        } else {
            1.055 * linear.powf(1.0 / 2.4) - 0.055
        };
        color_byte(encoded)
    };
    Srgba::new(
        srgb(lhs.x * rhs.x),
        srgb(lhs.y * rhs.y),
        srgb(lhs.z * rhs.z),
        color_byte(lhs.w * rhs.w),
    )
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use three_d::{InnerSpace, vec3};
    use three_d_asset::PointCloud;

    /// A triangle placed by `place`, in material `material`, its vertices
    /// colored `colors` if given.
    fn part(place: Mat4, material: Option<usize>, colors: Option<Vec<Srgba>>) -> Primitive {
        Primitive {
            name: String::new(),
            transformation: place,
            animations: vec![],
            geometry: Geometry::Triangles(TriMesh {
                positions: Positions::F32(vec![vec3(0.0, 0.0, 0.0), vec3(1.0, 0.0, 0.0), vec3(0.0, 1.0, 0.0)]),
                normals: Some(vec![Vec3::unit_z(); 3]),
                colors,
                ..Default::default()
            }),
            material_index: material,
        }
    }

    fn material(albedo: Srgba, roughness: f32) -> CpuMaterial {
        CpuMaterial {
            albedo,
            roughness,
            ..Default::default()
        }
    }

    fn mesh(p: &Primitive) -> &TriMesh {
        match &p.geometry {
            Geometry::Triangles(t) => Some(t),
            Geometry::Points(_) => None,
        }
        .unwrap()
    }

    // parts alike but for their base color are one, each vertex its part's
    // color; another roughness is another mesh
    #[test]
    fn base_colors_go_to_the_vertices() {
        let half = Srgba::new(188, 188, 188, 255);
        let model = CpuModel {
            name: String::new(),
            geometries: vec![
                part(Mat4::identity(), Some(0), None),
                part(Mat4::from_translation(vec3(0.0, 0.0, 2.0)), Some(1), Some(vec![half; 3])),
                part(Mat4::identity(), Some(2), None),
                part(Mat4::identity(), Some(3), None),
            ],
            materials: vec![
                material(Srgba::RED, 0.5),
                material(Srgba::GREEN, 0.5),
                material(Srgba::BLUE, 0.9),
                material(Srgba::BLUE, 0.9),
            ],
        };
        let m = merged(model);
        assert_eq!(m.geometries.len(), 2, "one mesh a roughness");
        let alike = mesh(&m.geometries[0]);
        let colors = alike.colors.as_ref().unwrap();
        // 188 is about half of 255 in linear light: green times it
        assert_eq!(colors[..3], [Srgba::RED; 3]);
        assert!(
            colors[3..].iter().all(|c| (c.r, c.b, c.a) == (0, 0, 255) && c.g.abs_diff(188) <= 1),
            "{colors:?}"
        );
        // the second part placed where it was, its normal along
        assert_eq!(alike.positions.to_f32()[3], vec3(0.0, 0.0, 2.0));
        assert!(
            alike
                .normals
                .as_ref()
                .unwrap()
                .iter()
                .all(|n| (n - Vec3::unit_z()).magnitude() < 1e-6)
        );
        assert!(matches!(&alike.indices, Indices::U32(i) if *i == [0, 1, 2, 3, 4, 5]));
        let mat = |p: &Primitive| &m.materials[p.material_index.unwrap()];
        assert_eq!((mat(&m.geometries[0]).albedo, mat(&m.geometries[0]).roughness), (Srgba::WHITE, 0.5));
        assert_eq!((mat(&m.geometries[1]).albedo, mat(&m.geometries[1]).roughness), (Srgba::WHITE, 0.9));
    }

    // a see-through part merges with its own material's parts only, its
    // base color left in its material; a lone part, and points, are kept
    // as they are, naming their own material
    #[test]
    fn see_through_and_lone_parts_keep_their_material() {
        let glass = Srgba::new(200, 200, 255, 128);
        let model = CpuModel {
            name: String::new(),
            geometries: vec![
                part(Mat4::identity(), Some(0), None),
                part(Mat4::identity(), Some(0), None),
                part(Mat4::identity(), Some(1), None),
                part(Mat4::identity(), Some(2), None),
                Primitive {
                    geometry: Geometry::Points(PointCloud::default()),
                    ..part(Mat4::identity(), Some(3), None)
                },
            ],
            materials: vec![
                material(glass, 0.5),
                material(glass, 0.5),
                material(Srgba::RED, 0.5),
                material(Srgba::BLUE, 0.5),
            ],
        };
        let m = merged(model);
        assert_eq!(m.geometries.len(), 4);
        let albedo: Vec<Srgba> = m.geometries.iter().map(|p| m.materials[p.material_index.unwrap()].albedo).collect();
        assert_eq!(albedo, [Srgba::BLUE, glass, glass, Srgba::RED]);
        assert_eq!(mesh(&m.geometries[1]).vertex_count(), 6);
        assert_eq!(mesh(&m.geometries[1]).colors, None, "nothing to bake");
        assert_eq!(mesh(&m.geometries[3]).colors, None, "the lone red part as it was");
    }

    // three-d multiplies in linear light: white leaves a color as it is
    #[test]
    fn white_times_a_color_is_that_color() {
        for v in 0..=255 {
            let c = Srgba::new(v, 255 - v, v >> 1, 255);
            assert_eq!(times(c, Srgba::WHITE), c);
        }
    }
}

// }}}
