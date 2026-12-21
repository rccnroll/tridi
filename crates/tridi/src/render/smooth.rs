//! S's smooth shading for a mesh read flat: an STL (each facet its own three
//! corners), a welded or streamed mesh, a CAD export's normals per face.
//! Its vertices don't say which faces go on smoothly, so the geometry does:
//! faces meeting at under `CREASE_DEGREES` are one smooth surface, any steeper edge
//! stays sharp. A curved part (a rod, a scan) becomes smooth; a box stays a
//! box, its edges at 90°.
//!
//! Corners at one position are one place (welded by their exact
//! coordinates: an STL writes a shared corner the same each time it names
//! it), for the normals alone: the vertices stay as they are. A corner's
//! normal is the sum of the faces around its place within `CREASE_DEGREES` of its
//! own face, each weighted by its angle at that corner (Thürmer and
//! Wüthrich's normal): a quad split in two counts as much as a whole one,
//! however its diagonal runs, so a tessellated rod's normals point straight
//! out of its axis.
//!
//! Memory: for each vertex its place (4 bytes), for each triangle its unit
//! normal and corner angles (24), each place's corners (4 a corner); the weld's map of
//! positions lives only while it's built. The normals returned are the one
//! thing as big as the mesh's own.

// ========================================== Imports ========================================== {{{

use std::{borrow::Cow, collections::HashMap};
use three_d::{InnerSpace, Vec3};
use three_d_asset::{Positions, TriMesh};

// }}}

// ========================================= Constants ========================================= {{{

/// The steepest angle two faces meet at and still shade as one surface: 30°,
/// what Blender's auto smooth starts at. A CAD tessellation (STL export)
/// steps around a hole or a fillet by 5° to 20°, and a scan's faces turn by
/// a few degrees: smoothed. A box's 90° edges and a 45° chamfer stay sharp.
/// A 12-sided prism, exactly 30° a face, sits on the edge: drawn as either.
const CREASE_DEGREES: f32 = 30.0;

// }}}

// ========================================== Normals ========================================== {{{

/// Whether every triangle of `t` has one normal at its three corners: it's
/// drawn flat as read, and its smooth shading is `crease_normals`.
pub(super) fn faceted(t: &TriMesh) -> bool {
    let Some(n) = &t.normals else { return false };
    let mut flat = true;
    t.for_each_triangle(|a, b, c| {
        flat &= n.get(a).is_some_and(|na| Some(na) == n.get(b) && Some(na) == n.get(c));
    });
    flat
}

/// A normal for each vertex of `t`, smoothed across the faces meeting at its
/// position at under `CREASE_DEGREES` (the module's doc). A vertex of
/// several triangles (an indexed mesh) takes its last one's: `faceted`
/// meshes alone are given here, whose triangles at a vertex share a normal.
pub(super) fn crease_normals(mesh: &TriMesh) -> Vec<Vec3> {
    let pos = positions(&mesh.positions);
    let place = weld(&pos);
    // each triangle's unit normal and corner angles: None for a sliver of no area
    let mut faces: Vec<Option<Face>> = Vec::with_capacity(mesh.triangle_count());
    mesh.for_each_triangle(|a, b, c| faces.push(face(&pos, [a, b, c])));
    // each place's corners, as 3 × face + corner: `start[p]..start[p + 1]` of `around`
    let places = place.iter().max().map_or(0, |m| at(*m) + 1);
    let mut start = vec![0_usize; places + 1];
    mesh.for_each_triangle(|a, b, c| {
        for v in [a, b, c] {
            if let Some(s) = place.get(v).and_then(|p| start.get_mut(at(*p) + 1)) {
                *s += 1;
            }
        }
    });
    let mut sum = 0;
    for s in &mut start {
        sum += *s;
        *s = sum;
    }
    let mut around = vec![0_u32; start.last().copied().unwrap_or(0)];
    let mut fill = start.clone();
    let mut corner = 0_u32;
    mesh.for_each_triangle(|a, b, c| {
        for v in [a, b, c] {
            if let Some(f) = place.get(v).and_then(|p| fill.get_mut(at(*p))) {
                if let Some(slot) = around.get_mut(*f) {
                    *slot = corner;
                }
                *f += 1;
            }
            corner = corner.saturating_add(1);
        }
    });
    drop(fill);
    let cos = CREASE_DEGREES.to_radians().cos();
    let mut normals = vec![Vec3::unit_z(); pos.len()];
    let mut face_at = 0_usize;
    mesh.for_each_triangle(|a, b, c| {
        if let Some(Some((own, _))) = faces.get(face_at) {
            let own = *own;
            for v in [a, b, c] {
                let Some(here) = place.get(v).map(|p| at(*p)) else { continue };
                let range = start.get(here).zip(start.get(here + 1));
                let near = range.and_then(|(s, e)| around.get(*s..*e)).unwrap_or_default();
                let sum: Vec3 = near
                    .iter()
                    .filter_map(|entry| {
                        let (face_index, corner) = (at(*entry).div_euclid(3), at(*entry).rem_euclid(3));
                        let (n, angles) = faces.get(face_index).copied().flatten()?;
                        (n.dot(own) >= cos).then(|| n * angles.get(corner).copied().unwrap_or(0.0))
                    })
                    .sum();
                if let Some(out) = normals.get_mut(v) {
                    *out = if sum.magnitude2() > 0.0 { sum.normalize() } else { own };
                }
            }
        }
        face_at += 1;
    });
    normals
}

// }}}

// ========================================== Helpers ========================================== {{{

/// Each vertex's place: one number for every vertex at one position.
/// -0.0 and 0.0 are one position.
fn weld(pos: &[Vec3]) -> Vec<u32> {
    let mut seen: HashMap<[u32; 3], u32> = HashMap::new();
    pos.iter()
        .map(|p| {
            let key = [p.x, p.y, p.z].map(|v| (v + 0.0).to_bits());
            let next = u32::try_from(seen.len()).unwrap_or(u32::MAX);
            *seen.entry(key).or_insert(next)
        })
        .collect()
}

/// A triangle's unit normal and its angle at each corner, radians.
type Face = (Vec3, [f32; 3]);

/// The triangle at `corners`, None if it has no area.
fn face(pos: &[Vec3], [a, b, c]: [usize; 3]) -> Option<Face> {
    let (p0, p1, p2) = (*pos.get(a)?, *pos.get(b)?, *pos.get(c)?);
    let n = (p1 - p0).cross(p2 - p0);
    let twice = n.magnitude();
    if !(twice > 0.0 && twice.is_finite()) {
        return None;
    }
    let angle = |at: Vec3, u: Vec3, v: Vec3| (u - at).angle(v - at).0;
    Some((n / twice, [angle(p0, p1, p2), angle(p1, p2, p0), angle(p2, p0, p1)]))
}

/// A mesh's positions as f32, lent when they are.
fn positions(p: &Positions) -> Cow<'_, [Vec3]> {
    match p {
        Positions::F32(v) => Cow::Borrowed(v),
        Positions::F64(_) => Cow::Owned(p.to_f32()),
    }
}

/// An index kept as u32, as a usize.
fn at(i: u32) -> usize {
    usize::try_from(i).unwrap_or(usize::MAX)
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::f32::consts::TAU;
    use three_d::vec3;
    use three_d_asset::Indices;

    /// `facets` as an STL gives them: a soup, each its face's normal.
    pub(in crate::render) fn soup(facets: &[[Vec3; 3]]) -> TriMesh {
        let mut t = TriMesh {
            positions: Positions::F32(facets.iter().flatten().copied().collect()),
            indices: Indices::None,
            ..Default::default()
        };
        t.compute_normals();
        t
    }

    /// The unit cube, each face two facets wound outwards.
    fn cube() -> Vec<[Vec3; 3]> {
        let corner = |i: u8| Vec3::from([i & 1, i >> 1 & 1, i >> 2 & 1].map(f32::from));
        let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
        quads
            .iter()
            .flat_map(|&[a, b, c, d]| [[a, b, c], [a, c, d]])
            .map(|t| t.map(corner))
            .collect()
    }

    /// A rod: the side of a cylinder of `sides` faces, two facets each.
    pub(in crate::render) fn rod(sides: u16) -> Vec<[Vec3; 3]> {
        let at = |k: u16, z: f32| {
            let a = TAU * f32::from(k % sides) / f32::from(sides);
            vec3(a.cos(), a.sin(), z)
        };
        (0..sides)
            .flat_map(|k| {
                [
                    [at(k, 0.0), at(k + 1, 0.0), at(k + 1, 1.0)],
                    [at(k, 0.0), at(k + 1, 1.0), at(k, 1.0)],
                ]
            })
            .collect()
    }

    // an STL is drawn flat as read; a rod of 24 faces (15° apart) is smooth
    // under S: each corner's normal points away from the axis
    #[test]
    fn a_rod_is_smooth() {
        let t = soup(&rod(24));
        assert!(faceted(&t));
        let flat = t.normals.clone().unwrap();
        let smooth = crease_normals(&t);
        let pos = t.positions.to_f32();
        for ((p, s), f) in pos.iter().zip(&smooth).zip(&flat) {
            let radial = vec3(p.x, p.y, 0.0).normalize();
            assert!((s - radial).magnitude() < 1e-3, "{s:?} at {p:?}");
            assert!((s - f).magnitude() > 0.1, "the same as flat at {p:?}");
        }
    }

    // a box under S is still a box: its faces meet at 90°
    #[test]
    fn a_cube_stays_flat() {
        let t = soup(&cube());
        let smooth = crease_normals(&t);
        for (s, f) in smooth.iter().zip(t.normals.as_ref().unwrap()) {
            assert!((s - f).magnitude() < 1e-6, "{s:?} for {f:?}");
        }
    }

    // a mesh with smooth normals isn't faceted: S draws it flat
    #[test]
    fn a_smooth_mesh_is_not_faceted() {
        let mut t = TriMesh {
            positions: Positions::F32(vec![
                vec3(0.0, 0.0, 0.0),
                vec3(1.0, 0.0, 0.0),
                vec3(1.0, 1.0, 0.0),
                vec3(0.0, 1.0, 1.0),
            ]),
            indices: Indices::U32(vec![0, 1, 2, 0, 2, 3]),
            ..Default::default()
        };
        t.compute_normals();
        assert!(!faceted(&t));
    }
}

// }}}
