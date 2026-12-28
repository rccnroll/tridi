//! The binary scalar types of PCD and PLY, and their values.

// ========================================== Scalar =========================================== {{{

/// A binary scalar type of PCD and PLY, checked when the header is read: a
/// reader never meets a type or size it doesn't know.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Scalar {
    F32,
    F64,
    U8,
    U16,
    U32,
    U64,
    I8,
    I16,
    I32,
    I64,
}

impl Scalar {
    /// PCD's TYPE letter (F, U, I) and SIZE in bytes.
    pub(crate) fn from_pcd(ty: char, size: usize) -> Option<Self> {
        Some(match (ty, size) {
            ('F', 4) => Self::F32,
            ('F', 8) => Self::F64,
            ('U', 1) => Self::U8,
            ('U', 2) => Self::U16,
            ('U', 4) => Self::U32,
            ('U', 8) => Self::U64,
            ('I', 1) => Self::I8,
            ('I', 2) => Self::I16,
            ('I', 4) => Self::I32,
            ('I', 8) => Self::I64,
            _ => return None,
        })
    }

    /// PLY's type name, either spelling.
    pub(crate) fn from_ply(name: &str) -> Option<Self> {
        Some(match name {
            "char" | "int8" => Self::I8,
            "uchar" | "uint8" => Self::U8,
            "short" | "int16" => Self::I16,
            "ushort" | "uint16" => Self::U16,
            "int" | "int32" => Self::I32,
            "uint" | "uint32" => Self::U32,
            "float" | "float32" => Self::F32,
            "double" | "float64" => Self::F64,
            _ => return None,
        })
    }

    /// Bytes per value.
    pub(crate) fn size(self) -> usize {
        match self {
            Self::U8 | Self::I8 => 1,
            Self::U16 | Self::I16 => 2,
            Self::F32 | Self::U32 | Self::I32 => 4,
            Self::F64 | Self::U64 | Self::I64 => 8,
        }
    }

    pub(crate) fn is_float(self) -> bool {
        matches!(self, Self::F32 | Self::F64)
    }

    /// The value at the start of `b`, little- or big-endian; None if `b` is
    /// shorter than the type.
    pub(crate) fn read(self, b: &[u8], big: bool) -> Option<f64> {
        macro_rules! rd {
            ($t:ty) => {{
                let a = b.get(..size_of::<$t>())?.try_into().ok()?;
                if big { <$t>::from_be_bytes(a) } else { <$t>::from_le_bytes(a) }
            }};
        }
        Some(match self {
            Self::F32 => f64::from(rd!(f32)),
            Self::F64 => rd!(f64),
            Self::U8 => f64::from(rd!(u8)),
            Self::U16 => f64::from(rd!(u16)),
            Self::U32 => f64::from(rd!(u32)),
            Self::I8 => f64::from(rd!(i8)),
            Self::I16 => f64::from(rd!(i16)),
            Self::I32 => f64::from(rd!(i32)),
            #[expect(
                clippy::as_conversions,
                clippy::cast_precision_loss,
                reason = "a coordinate or a color: past 2^53 it was never exact"
            )]
            Self::U64 => rd!(u64) as f64,
            #[expect(
                clippy::as_conversions,
                clippy::cast_precision_loss,
                reason = "a coordinate or a color: past 2^53 it was never exact"
            )]
            Self::I64 => rd!(i64) as f64,
        })
    }

    /// The integer at the start of `b` (a PLY list count or index); None if
    /// `b` is too short, the type is a float, or the value is negative.
    pub(crate) fn read_int(self, b: &[u8], big: bool) -> Option<u64> {
        macro_rules! rd {
            ($t:ty) => {{
                let a = b.get(..size_of::<$t>())?.try_into().ok()?;
                if big { <$t>::from_be_bytes(a) } else { <$t>::from_le_bytes(a) }
            }};
        }
        match self {
            Self::F32 | Self::F64 => None,
            Self::U8 => Some(u64::from(rd!(u8))),
            Self::U16 => Some(u64::from(rd!(u16))),
            Self::U32 => Some(u64::from(rd!(u32))),
            Self::U64 => Some(rd!(u64)),
            Self::I8 => u64::try_from(rd!(i8)).ok(),
            Self::I16 => u64::try_from(rd!(i16)).ok(),
            Self::I32 => u64::try_from(rd!(i32)).ok(),
            Self::I64 => u64::try_from(rd!(i64)).ok(),
        }
    }
}

// }}}

// ========================================== Helpers ========================================== {{{

/// f64 to f32, rounding: what the GPU gets.
pub(crate) fn narrow(v: f64) -> f32 {
    #[expect(clippy::as_conversions, clippy::cast_possible_truncation, reason = "rounding to f32 is the point")]
    let v = v as f32;
    v
}

/// rgb packed in 32 bits (PCL writes it as a float, `Open3D` as U4) -> its
/// red, green and blue bytes
pub(crate) fn unpack_rgb(bits: u32) -> [u8; 3] {
    let [_, r, g, b] = bits.to_be_bytes();
    [r, g, b]
}

// }}}
