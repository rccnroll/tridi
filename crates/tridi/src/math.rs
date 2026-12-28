//! The math and asset types (cgmath's and three-d-asset's) under one name:
//! what needs a vector or a mesh takes it from here, so naming three-d
//! means using the GL. And a pixel count as a float.

// ======================================== Re-exports ========================================= {{{

pub(crate) use three_d_asset::{
    AxisAlignedBoundingBox, Camera, Geometry, Indices, InnerSpace, Mat4, Matrix, MetricSpace, Model as CpuModel,
    PbrMaterial as CpuMaterial, Positions, Primitive, ProjectionType, SquareMatrix, Srgba, TriMesh, Vec2, Vec3, Vec4, Viewport, degrees,
    vec3, vec4,
};
#[cfg(test)]
pub(crate) use three_d_asset::{PointCloud, Zero};

// }}}

// ========================================== Helpers ========================================== {{{

/// A pixel count as f32, for the camera's float math.
#[must_use]
pub(crate) fn px_f32(n: u32) -> f32 {
    #[expect(clippy::as_conversions, clippy::cast_precision_loss, reason = "image sizes are far below 2^24")]
    let n = n as f32;
    n
}

// }}}
