//! A tumbling body's orientation as an item of a type the store knows only from the run's API bundle.
//!
//! It holds the same turn as named fields and as an array, and a part of it as a tuple, for readers that take any.

use core::f64::consts::TAU;

use shrink_wrap::prelude::*;
use shrink_wrap::{ElementSize, UNib32};
use ww_numeric::NumericBaseType;
use ww_self::{FieldOwned, FieldsOwned, ItemStructOwned, Length, TypeOwned};
use ww_tape::TypeRefOwned;

use crate::bundled::{self, encoded, field, num};

/// A quaternion by its names, w first.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq))]
pub struct Quat {
    pub w: f32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

/// An item whose type only [bundle] describes.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq))]
pub struct Attitude {
    /// Counts the items.
    pub seq: u16,
    /// From the body's axes to the world's.
    pub q: Quat,
    /// The same with w last, without names.
    pub xyzw: [f32; 4],
    /// The turn before it, where there is one: the angle about Z in radians, and the count of whole turns.
    pub spin: Option<(f32, u8)>,
}

/// The API hash [type_ref] names.
pub const HASH: [u8; 8] = [0x57, 0x4b, 0x88, 0x71, 0x54, 0x19, 0x05, 0x0f];

/// The roll, pitch and yaw, in radians, of a body that rolls once and pitches twice as `share` goes from 0 to 1, tilted by a
/// yaw that swings to 60 degrees and back.
pub fn tumble_angles(share: f64) -> [f64; 3] {
    [TAU * share, 2.0 * TAU * share, TAU / 6.0 * libm::sin(TAU * share)]
}

/// The turn, w first, of [tumble_angles]: about X, then Y, then Z, axes that stay. Of length 1.
pub fn tumble(share: f64) -> [f64; 4] {
    let [(sr, cr), (sp, cp), (sy, cy)] = tumble_angles(share).map(|angle| libm::sincos(angle / 2.0));
    [
        cr * cp * cy + sr * sp * sy,
        sr * cp * cy - cr * sp * sy,
        cr * sp * cy + sr * cp * sy,
        cr * cp * sy - sr * sp * cy,
    ]
}

impl Attitude {
    /// Item `seq` of a body turned by `q`, w first.
    pub fn new(seq: u16, q: [f64; 4]) -> Self {
        #[expect(clippy::cast_possible_truncation, reason = "stored as f32")]
        let [w, x, y, z] = q.map(|p| p as f32);
        let spin = (seq > 0).then(|| (2.0 * libm::atan2f(z, w), 0));
        Self { seq, q: Quat { w, x, y, z }, xyzw: [x, y, z, w], spin }
    }
}

fn item(ident: &str, fields: Vec<FieldOwned>) -> TypeOwned {
    TypeOwned::Struct(ItemStructOwned {
        instance_of: None,
        size: ElementSize::Unsized,
        crate_idx: UNib32(0),
        docs: vec![],
        ident: ident.into(),
        path: None,
        generics: vec![],
        fields: FieldsOwned::Named(fields),
        sparse: false,
        extra: None,
    })
}

/// [Attitude] and [Quat] described as the derive writes them, encoded: the bundle of API hash [HASH].
///
/// # Panics
///
/// Never: the bundle is valid.
pub fn bundle() -> Vec<u8> {
    let f32 = || num(NumericBaseType::F32);
    let attitude = item(
        "Attitude",
        vec![
            field(Some("seq"), num(NumericBaseType::U16)),
            field(Some("q"), TypeOwned::OutOfLine { type_idx: UNib32(1) }),
            field(Some("xyzw"), TypeOwned::Array { len: Length::Fixed(UNib32(4)), ty: f32().into() }),
            field(
                Some("spin"),
                TypeOwned::Option {
                    some_ty: TypeOwned::Tuple(vec![f32(), num(NumericBaseType::U8)]).into(),
                },
            ),
        ],
    );
    let quat = item("Quat", ["w", "x", "y", "z"].map(|name| field(Some(name), f32())).into());
    encoded(vec![attitude, quat])
}

/// The type of an item of [Attitude].
pub fn type_ref() -> TypeRefOwned {
    TypeRefOwned {
        bundle: HASH.to_vec(),
        path: "Attitude".into(),
        ..bundled::type_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hash_is_that_of_the_bundle() {
        assert_eq!(ww_self::signature::api_hash(&bundle()), HASH);
    }
}
