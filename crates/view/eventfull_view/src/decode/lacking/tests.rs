//! Fields of a type named by a hash no bundle given has, read by a definition given of its crate.

use eventfull_datagen::{bundled, revised};
use eventfull_field::known_type;
use shrink_wrap::prelude::*;
use ww_self::{FieldsOwned, FieldsValueOwned, TypeLocationOwned, TypeOwned, ValueOwned};
use ww_tape::{ItemsOwned, TypeRefOwned, WireVersion};

use super::leave_out_lacking;
use crate::Texts;
use crate::decode::{Cells, DecoderKind, Decoders, TrackDecoder};

/// The decoder of items of type `ty` with `bundles` given.
fn decoder(ty: TypeRefOwned, bundles: &[Vec<u8>]) -> TrackDecoder {
    let mut decoders = Decoders::default();
    for bundle in bundles {
        decoders.add_bundle(bundle).expect("a bundle");
    }
    decoders.for_track(&ItemsOwned::ShrinkWrap(ty))
}

/// The first revision's type stated as wire `file`.
fn first(file: Option<WireVersion>) -> TypeRefOwned {
    TypeRefOwned { wire: file, ..bundled::type_ref() }
}

fn later() -> Vec<u8> {
    revised::bundle(Some(revised::WIRE))
}

fn item() -> Vec<u8> {
    let msg = bundled::Msg { id: bundled::Id::Standard(5), level: 0.25 };
    msg.to_ww_bytes_owned().expect("encodes")
}

fn label(d: &TrackDecoder, payload: &[u8]) -> String {
    let mut texts = Texts::default();
    d.labels(payload, 0, &mut texts);
    texts.list(texts.list_since(0)).next().expect("a label").to_owned()
}

#[test]
fn an_older_items_lacking_fields_are_left_out() {
    let d = decoder(first(Some(bundled::WIRE)), &[later()]);
    assert_eq!(d.kind(), DecoderKind::Fields);
    assert_eq!(label(&d, &item()), "Msg id=Standard(5) strength=0.25", "the renamed field by its later name");
    let paths: Vec<String> = d.numbers(&item(), 0).into_iter().map(|n| n.path).collect();
    assert_eq!(paths, ["strength"]);
    assert_eq!(d.number(&item(), 0, "count"), None, "0 is not a measured count");
    let mut cells = Cells::default();
    d.cells(&item(), 0, &mut cells);
    assert_eq!(cells.iter().map(|c| c.name).collect::<Vec<_>>(), ["id", "strength"]);
}

#[test]
fn an_item_of_the_definitions_revision_keeps_its_fields() {
    let msg = revised::Msg { id: revised::Id::Tagged(5), strength: 0.5, count: 9, plain: 4 };
    let payload = msg.to_ww_bytes_owned().expect("encodes");
    let ty = TypeRefOwned { bundle: b"another1".to_vec(), ..revised::type_ref() };
    let d = decoder(ty, &[later()]);
    assert_eq!(label(&d, &payload), "Msg id=Tagged(5) strength=0.5 count=9 plain=4");
}

#[test]
fn a_type_no_bundle_given_reads_shows_as_bytes() {
    let kind = |ty| decoder(ty, &[later()]).kind();
    assert_eq!(kind(first(None)), DecoderKind::Bytes, "no wire stated");
    assert_eq!(kind(first(Some(WireVersion::new(0, 1)))), DecoderKind::Bytes, "the design line");
    assert_eq!(kind(first(Some(WireVersion::new(2, 0)))), DecoderKind::Bytes, "another line");
    let older = [revised::first_bundle(Some(bundled::WIRE))];
    assert_eq!(decoder(revised::type_ref(), &older).kind(), DecoderKind::Bytes, "a newer item, an older definition");
}

/// The order the bundles are given in does not matter: the newest revision reads, a later line and an older revision
/// don't stand in its way.
#[test]
fn the_newest_definition_that_reads_the_type_is_taken() {
    let given = [
        later(),
        revised::first_bundle(Some(WireVersion::new(1, 1))),
        revised::first_bundle(Some(WireVersion::new(2, 0))),
    ];
    for turn in 0..given.len() {
        let mut bundles = given.to_vec();
        bundles.rotate_left(turn);
        let d = decoder(first(Some(bundled::WIRE)), &bundles);
        assert_eq!(label(&d, &item()), "Msg id=Standard(5) strength=0.25", "turned by {turn}");
    }
}

#[test]
fn the_bundle_the_type_names_comes_first_whatever_its_wire() {
    for wire in [None, Some(WireVersion::new(0, 1)), Some(bundled::WIRE)] {
        let own = revised::first_bundle(wire);
        let bundle = ww_self::signature::api_hash(&own).to_vec();
        let d = decoder(TypeRefOwned { bundle, ..first(wire) }, &[own, later()]);
        assert_eq!(label(&d, &item()), "Msg id=Standard(5) level=0.25", "{wire:?}");
    }
}

/// Under an option and a list too; an unnamed field takes those after it along, as they are told apart by position.
#[test]
fn unnamed_fields_from_the_first_lacking_one_are_cut_at_any_depth() {
    let bundle = Decoders::decode_bundle(&later()).expect("a bundle");
    let (_, stored_at) = known_type(&bundle, &first(Some(bundled::WIRE))).expect("reads");
    let mut msg = bundle.types.iter().find_map(|t| match t {
        TypeLocationOwned::InLine { ty: TypeOwned::Struct(s), .. } => Some(s.clone()),
        _ => None,
    });
    let msg = msg.as_mut().expect("Msg");
    let FieldsOwned::Named(named) = &msg.fields else {
        panic!("named fields")
    };
    let [_, strength, count, _] = named.as_slice() else {
        panic!("four fields")
    };
    msg.fields = FieldsOwned::Unnamed(vec![strength.clone(), count.clone(), strength.clone()]);
    let list = TypeOwned::Vec(Box::new(TypeOwned::Struct(msg.clone())));
    let ty = TypeOwned::Option { some_ty: Box::new(list) };
    let of = |fields: &[bool]| {
        let fields = FieldsValueOwned::Unnamed(fields.iter().map(|&b| ValueOwned::Bool(b)).collect());
        ValueOwned::Option(Some(Box::new(ValueOwned::Vec(vec![ValueOwned::Struct { fields }]))))
    };
    let mut value = of(&[true, false, true]);
    leave_out_lacking(&mut value, &ty, &bundle, stored_at);
    assert_eq!(value, of(&[true]));
}
