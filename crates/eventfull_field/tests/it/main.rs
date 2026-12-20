//! A field read through structs and enum variants of a hand-made bundle, as a filter takes it: a number, an item of
//! another variant, a payload that does not decode, and the paths refused.

use std::collections::BTreeMap;
use std::sync::Arc;

use eventfull_core::EventsDef;
use eventfull_field::{Field, FieldError, FilterOwned, Reading};
use shrink_wrap::prelude::*;
use shrink_wrap::{ElementSize, UNib32};
use ww_numeric::{NumericAnyTypeOwned, NumericBaseType};
use ww_self::signature::no_resolve;
use ww_self::{
    ApiBundleOwned, ApiLevelOwned, FieldOwned, FieldsOwned, ItemEnumOwned, ItemStructOwned, Repr, TypeLocationOwned, TypeOwned,
    VariantOwned,
};
use ww_tape::{ClockNum, Ends, ItemsOwned, TrackDefOwned, TrackKey, TrackKindOwned, TrackNum, TrackRepeat, TypeRefOwned};
use ww_version::{FullVersionOwned, VersionOwned};

/// A frame's identifier: a variant of one number, of a wider one, or of named fields.
#[derive_shrink_wrap(owned, ww_repr = unib32, derive(Debug, Clone, PartialEq))]
pub enum Id {
    Standard(u16),
    Extended(u32),
    Remote { len: u8 },
}

/// The items of the track.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq))]
pub struct Msg {
    pub id: Id,
    pub level: f32,
}

/// The API hash the track's items name.
const HASH: [u8; 8] = *b"msgs0001";

fn krate() -> FullVersionOwned {
    FullVersionOwned::new("msgs".into(), VersionOwned::new(0, 1, 0))
}

fn num(base: NumericBaseType) -> TypeOwned {
    TypeOwned::NumericAny(NumericAnyTypeOwned::Base(base))
}

fn field(ident: Option<&str>, ty: TypeOwned) -> FieldOwned {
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

fn variant(ident: &str, discriminant: u32, fields: FieldsOwned) -> VariantOwned {
    VariantOwned {
        docs: vec![],
        ident: ident.into(),
        fields,
        discriminant: UNib32(discriminant),
        since: None,
    }
}

/// [Msg] and [Id] described as the derive writes them, encoded.
fn bundle() -> Vec<u8> {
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
        types: [msg, id].into_iter().map(|ty| TypeLocationOwned::InLine { ty, crate_idx: UNib32(0) }).collect(),
        traits: vec![],
        ext_crates: vec![krate()],
        root_omitted: None,
        wire: None,
        ext_wire: None,
        settings: None,
        moved_types: None,
        detail: None,
        short_name: None,
    };
    ww_self::snapshot::encode(&bundle).expect("a bundle encodes")
}

fn track() -> TrackDefOwned {
    TrackDefOwned {
        number: TrackNum::new(1),
        key: TrackKey(0x5),
        clock: ClockNum::new(1),
        dimensions: Vec::new(),
        items: ItemsOwned::ShrinkWrap(TypeRefOwned {
            bundle: HASH.to_vec(),
            krate: krate(),
            path: "Msg".into(),
            wire: None,
        }),
        label: "msgs".into(),
        repeat: TrackRepeat::Stream,
        kind: TrackKindOwned::Events(EventsDef { ends: Ends::Instants, flags: false }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

fn field_at(path: &str) -> Result<Field, FieldError> {
    let bundles = BTreeMap::from([(HASH.to_vec(), Arc::<[u8]>::from(bundle()))]);
    Field::new(&track(), &bundles, path, &no_resolve)
}

fn bytes(msg: &Msg) -> Vec<u8> {
    msg.to_ww_bytes_owned().expect("a message encodes")
}

#[test]
fn a_variant_of_one_number_stands_for_it() {
    let standard = field_at("id.Standard").expect("a variant of one u16");
    let msg = |id| bytes(&Msg { id, level: 0.5 });
    assert_eq!(standard.read(&msg(Id::Standard(0x123))), Reading::Number(f64::from(0x123)));
    assert_eq!(standard.read(&msg(Id::Extended(0x123))), Reading::Absent, "an extended ID holds no standard one");
    assert_eq!(standard.read(&msg(Id::Remote { len: 3 })), Reading::Absent);
    assert_eq!(standard.read(&[0xff]), Reading::Unread, "a payload that does not decode");
}

#[test]
fn the_names_after_a_variant_of_named_fields_are_its_fields() {
    let len = field_at("id.Remote.len").expect("a field of a variant");
    assert_eq!(len.read(&bytes(&Msg { id: Id::Remote { len: 7 }, level: 0.0 })), Reading::Number(7.0));
    assert_eq!(len.read(&bytes(&Msg { id: Id::Standard(7), level: 0.0 })), Reading::Absent);
    let level = field_at("level").expect("a field of the struct");
    assert_eq!(level.read(&bytes(&Msg { id: Id::Standard(1), level: 0.25 })), Reading::Number(0.25));
}

#[test]
fn a_filter_passes_a_number_in_range_and_no_item_without_the_field() {
    let filter = FilterOwned {
        field: "id.Standard".into(),
        above: Some(f64::from(0x0ff)),
        below: Some(f64::from(0x110)),
    };
    let standard = field_at(&filter.field).expect("a variant of one u16");
    let passes = |id| filter.passes_reading(standard.read(&bytes(&Msg { id, level: 0.0 })));
    assert_eq!(passes(Id::Standard(0x100)), Some(true));
    assert_eq!(passes(Id::Standard(0x110)), Some(false), "the upper bound is out");
    assert_eq!(passes(Id::Extended(0x100)), Some(false), "an item without the field does not pass");
    assert_eq!(filter.passes_reading(standard.read(&[])), None, "one that did not read is not judged");
}

#[test]
fn paths_the_type_does_not_hold_are_refused() {
    for path in ["id", "id.Remote", "id.Other", "id.Standard.x", "level.x", "id.len", "nope"] {
        assert!(matches!(field_at(path), Err(FieldError::NoField)), "{path}");
    }
}
