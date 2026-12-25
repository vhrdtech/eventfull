//! The crate of [bundled](crate::bundled) at a later revision of its wire line, for readers of a type by a definition
//! other than the one its file names.
//!
//! Against `w1.0`, [WIRE] renames `Msg::level` to `strength`, appends the variant `Id::Tagged` and appends two fields:
//! `count`, with the revision that added it, and `plain`, without.

use shrink_wrap::UNib32;
use shrink_wrap::prelude::*;
use ww_numeric::{NumericAnyTypeOwned, NumericBaseType, NumericValue};
use ww_self::{ApiBundleOwned, FieldOwned, FieldsOwned, TypeLocationOwned, TypeOwned, ValueOwned, VariantOwned};
use ww_tape::TypeRefOwned;
use ww_version::WireVersion;

/// [Id](crate::bundled::Id) with a variant appended.
#[derive_shrink_wrap(owned, ww_repr = unib32, derive(Debug, Clone, PartialEq))]
pub enum Id {
    Standard(u16),
    Extended(u32),
    Remote { len: u8 },
    Tagged(u16),
}

/// [Msg](crate::bundled::Msg) with a field renamed and two appended.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq))]
pub struct Msg {
    pub id: Id,
    pub strength: f32,
    #[default = 7]
    pub count: u32,
    #[default = 0]
    pub plain: u32,
}

/// The wire version of this revision.
pub const WIRE: WireVersion = WireVersion::new(1, 2);

/// The type of this revision's items, named by [bundle]'s hash.
///
/// # Panics
///
/// Never: the bundle is valid.
pub fn type_ref() -> TypeRefOwned {
    let bundle = ww_self::signature::api_hash(&bundle(Some(WIRE))).to_vec();
    TypeRefOwned { bundle, wire: Some(WIRE), ..crate::bundled::type_ref() }
}

/// The bundle of [bundled](crate::bundled), stating wire `wire`.
///
/// # Panics
///
/// Never: the bundle is valid.
pub fn first_bundle(wire: Option<WireVersion>) -> Vec<u8> {
    encoded(|b| b.wire = wire)
}

/// This revision's bundle, stating wire `wire`.
///
/// # Panics
///
/// Never: the bundle is valid.
pub fn bundle(wire: Option<WireVersion>) -> Vec<u8> {
    encoded(|b| {
        b.wire = wire;
        for location in &mut b.types {
            match location {
                TypeLocationOwned::InLine { ty: TypeOwned::Struct(msg), .. } => {
                    let FieldsOwned::Named(fields) = &mut msg.fields else { continue };
                    if let Some(level) = fields.last_mut() {
                        level.ident = Some("strength".into());
                    }
                    fields.push(appended("count", 7, Some(WIRE)));
                    fields.push(appended("plain", 0, None));
                }
                TypeLocationOwned::InLine { ty: TypeOwned::Enum(id), .. } => id.variants.push(VariantOwned {
                    docs: vec![],
                    ident: "Tagged".into(),
                    fields: FieldsOwned::Unnamed(vec![field(None, NumericBaseType::U16)]),
                    discriminant: UNib32(3),
                    since: Some(WIRE),
                }),
                _ => {}
            }
        }
    })
}

/// The bundle of [bundled](crate::bundled) after `edit`, encoded.
///
/// # Panics
///
/// If the bundle, as `edit` leaves it, does not encode.
pub fn encoded(edit: impl FnOnce(&mut ApiBundleOwned)) -> Vec<u8> {
    let mut bundle = ww_self::snapshot::decode(&crate::bundled::bundle()).expect("the samples' bundle decodes");
    edit(&mut bundle);
    ww_self::snapshot::encode(&bundle).expect("a bundle encodes")
}

/// The field `ident` appended with default `default` at revision `since`.
fn appended(ident: &str, default: u32, since: Option<WireVersion>) -> FieldOwned {
    FieldOwned {
        default: Some(ValueOwned::Numeric(NumericValue::U32(default))),
        since,
        ..field(Some(ident), NumericBaseType::U32)
    }
}

fn field(ident: Option<&str>, base: NumericBaseType) -> FieldOwned {
    crate::bundled::field(ident, TypeOwned::NumericAny(NumericAnyTypeOwned::Base(base)))
}
