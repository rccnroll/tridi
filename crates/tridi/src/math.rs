//! The math and asset types (cgmath's and three-d-asset's) under one name:
//! what needs a vector or a mesh takes it from here, so naming three-d
//! means using the GL.

// ======================================== Re-exports ========================================= {{{

#[cfg(test)]
pub(crate) use three_d_asset::Zero;
pub(crate) use three_d_asset::{
    AxisAlignedBoundingBox, Camera, Geometry, Indices, InnerSpace, Mat4, Matrix, MetricSpace, Model as CpuModel,
    PbrMaterial as CpuMaterial, Positions, Primitive, ProjectionType, SquareMatrix, Srgba, TriMesh, Vec2, Vec3, Vec4, Viewport, degrees,
    vec3, vec4,
};

// }}}
