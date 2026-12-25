//! Items of a type the store knows only from an API bundle the run carries.
//!
//! A frame's identifier is an enum of a standard, an extended and a remote form, for producers that read a field
//! through its variants.

use shrink_wrap::prelude::*;
use shrink_wrap::{ElementSize, UNib32};
use ww_numeric::{NumericAnyTypeOwned, NumericBaseType};
use ww_self::{
    ApiBundleOwned, ApiLevelOwned, FieldOwned, FieldsOwned, ItemEnumOwned, ItemStructOwned, Repr, TypeLocationOwned, TypeOwned,
    VariantOwned,
};
use ww_tape::TypeRefOwned;
use ww_version::{FullVersionOwned, VersionOwned, WireVersion};

/// A frame's identifier: a variant of one number, of a wider one, or of named fields.
#[derive_shrink_wrap(owned, ww_repr = unib32, derive(Debug, Clone, PartialEq))]
pub enum Id {
    Standard(u16),
    Extended(u32),
    Remote { len: u8 },
}

/// An item whose type only [bundle] describes.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq))]
pub struct Msg {
    pub id: Id,
    pub level: f32,
}

/// The API hash [type_ref] names.
pub const HASH: [u8; 8] = [0x9d, 0xf6, 0xae, 0x15, 0xfe, 0x0f, 0xc5, 0x83];

/// The crate that defines [Msg].
pub fn krate() -> FullVersionOwned {
    FullVersionOwned::new("msgs".into(), VersionOwned::new(0, 1, 0))
}

pub(crate) fn num(base: NumericBaseType) -> TypeOwned {
    TypeOwned::NumericAny(NumericAnyTypeOwned::Base(base))
}

pub fn field(ident: Option<&str>, ty: TypeOwned) -> FieldOwned {
    FieldOwned {
        ident: ident.map(String::from),
        default: None,
        since: None,
        ty,
        docs: vec![],
        slot: None,
        series_opaque: false,
    }
}

pub(crate) fn variant(ident: &str, discriminant: u32, fields: FieldsOwned) -> VariantOwned {
    VariantOwned {
        docs: vec![],
        ident: ident.into(),
        fields,
        discriminant: UNib32(discriminant),
        since: None,
    }
}

/// [Msg] and [Id] described as the derive writes them, encoded: the bundle of API hash [HASH].
///
/// # Panics
///
/// Never: the bundle is valid.
pub fn bundle() -> Vec<u8> {
    let msg = TypeOwned::Struct(ItemStructOwned {
        instance_of: None,
        size: ElementSize::Unsized,
        crate_idx: UNib32(0),
        docs: vec![],
        ident: "Msg".into(),
        path: None,
        generics: vec![],
        fields: FieldsOwned::Named(vec![
            field(Some("id"), TypeOwned::OutOfLine { type_idx: UNib32(1) }),
            field(Some("level"), num(NumericBaseType::F32)),
        ]),
        sparse: false,
        extra: None,
    });
    let id = TypeOwned::Enum(ItemEnumOwned {
        instance_of: None,
        future_version: None,
        size: ElementSize::Unsized,
        repr: Repr::UNib32,
        crate_idx: UNib32(0),
        docs: vec![],
        ident: "Id".into(),
        path: None,
        generics: vec![],
        variants: vec![
            variant("Standard", 0, FieldsOwned::Unnamed(vec![field(None, num(NumericBaseType::U16))])),
            variant("Extended", 1, FieldsOwned::Unnamed(vec![field(None, num(NumericBaseType::U32))])),
            variant("Remote", 2, FieldsOwned::Named(vec![field(Some("len"), num(NumericBaseType::U8))])),
        ],
    });
    encoded(vec![msg, id])
}

/// The bundle of `types`, all of [krate], encoded.
pub(crate) fn encoded(types: Vec<TypeOwned>) -> Vec<u8> {
    let bundle = ApiBundleOwned {
        magic: ww_self::MAGIC,
        ww_self_version: ww_self::VERSION,
        root: ApiLevelOwned {
            docs: vec![],
            crate_idx: UNib32(0),
            trait_name: "Msgs".into(),
            compact_id: None,
            meta: None,
            items: vec![],
        },
        types: types.into_iter().map(|ty| TypeLocationOwned::InLine { ty, crate_idx: UNib32(0) }).collect(),
        traits: vec![],
        ext_crates: vec![krate()],
        root_omitted: None,
        wire: None,
        ext_wire: None,
        settings: None,
        moved_types: None,
        detail: None,
        short_name: None,
        bus: None,
    };
    ww_self::snapshot::encode(&bundle).expect("a bundle encodes")
}

/// The wire version of [krate]'s types: a stable line, as a stored type needs.
pub const WIRE: WireVersion = WireVersion::new(1, 0);

/// The type of [Msg] items, defined by the bundle of [HASH].
pub fn type_ref() -> TypeRefOwned {
    TypeRefOwned {
        bundle: HASH.to_vec(),
        krate: krate(),
        path: "Msg".into(),
        wire: Some(WIRE),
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
