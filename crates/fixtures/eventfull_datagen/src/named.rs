//! Items whose fields their producer names as it runs, as a script does: a list of named values, of a type the store knows
//! only from an API bundle the run carries.

use shrink_wrap::prelude::*;
use shrink_wrap::{ElementSize, UNib32};
use ww_numeric::NumericBaseType;
use ww_self::{FieldsOwned, ItemEnumOwned, ItemStructOwned, Repr, TypeOwned};
use ww_tape::TypeRefOwned;

use crate::bundled::{self, encoded, field, num, variant};

/// What a named value holds.
#[derive_shrink_wrap(owned, ww_repr = unib32, derive(Debug, Clone, PartialEq))]
pub enum Held<'i> {
    Flag(bool),
    Number { value: f64, unit: &'i str },
    Text(&'i str),
}

/// A value and its name.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq))]
pub struct NamedValue<'i> {
    pub name: &'i str,
    pub value: Held<'i>,
}

/// An item whose type only [bundle] describes.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq))]
pub struct Sheet<'i> {
    pub row: u16,
    pub values: RefVec<'i, NamedValue<'i>>,
}

/// The API hash [type_ref] names.
pub const HASH: [u8; 8] = *b"named001";

fn item(ident: &str, fields: Vec<ww_self::FieldOwned>) -> TypeOwned {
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

/// [Sheet], [NamedValue] and [Held] described as the derive writes them, encoded: the bundle of API hash [HASH].
///
/// # Panics
///
/// Never: the bundle is valid.
pub fn bundle() -> Vec<u8> {
    let defined = |type_idx| TypeOwned::OutOfLine { type_idx: UNib32(type_idx) };
    let sheet = item(
        "Sheet",
        vec![
            field(Some("row"), num(NumericBaseType::U16)),
            field(Some("values"), TypeOwned::Vec(Box::new(defined(1)))),
        ],
    );
    let value = item("NamedValue", vec![field(Some("name"), TypeOwned::String), field(Some("value"), defined(2))]);
    let number = vec![
        field(Some("value"), num(NumericBaseType::F64)),
        field(Some("unit"), TypeOwned::String),
    ];
    let held = TypeOwned::Enum(ItemEnumOwned {
        instance_of: None,
        future_version: None,
        size: ElementSize::Unsized,
        repr: Repr::UNib32,
        crate_idx: UNib32(0),
        docs: vec![],
        ident: "Held".into(),
        path: None,
        generics: vec![],
        variants: vec![
            variant("Flag", 0, FieldsOwned::Unnamed(vec![field(None, TypeOwned::Bool)])),
            variant("Number", 1, FieldsOwned::Named(number)),
            variant("Text", 2, FieldsOwned::Unnamed(vec![field(None, TypeOwned::String)])),
        ],
    });
    encoded(vec![sheet, value, held])
}

/// The type of [Sheet] items, defined by the bundle of [HASH].
pub fn type_ref() -> TypeRefOwned {
    TypeRefOwned {
        bundle: HASH.to_vec(),
        path: "Sheet".into(),
        ..bundled::type_ref()
    }
}
