//! A field read by a definition at hand, for a type whose bundle the file does not carry.

use std::collections::BTreeMap;

use eventfull_core::EventsDef;
use eventfull_samples::{bundled, revised};
use shrink_wrap::prelude::*;
use ww_self::ItemStructOwned;
use ww_self::signature::no_resolve;
use ww_tape::{ClockNum, Ends, TrackDefOwned, TrackKey, TrackKindOwned, TrackNum, TrackRepeat, TypeRefOwned, WireVersion};

use super::*;
use crate::FilterOwned;

/// A hash of the known bundle that no file names.
const KNOWN: &[u8] = b"known001";

fn track(ty: TypeRefOwned) -> TrackDefOwned {
    TrackDefOwned {
        number: TrackNum::new(1),
        key: TrackKey(0x5),
        clock: ClockNum::new(1),
        dimensions: Vec::new(),
        items: ItemsOwned::ShrinkWrap(ty),
        label: "msgs".into(),
        repeat: TrackRepeat::Stream,
        kind: TrackKindOwned::Events(EventsDef { ends: Ends::Instants, flags: false }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// The field `path` of items of the first revision stated as wire `file`, read by the later revision's definition.
fn by_later(file: Option<WireVersion>, path: &str) -> Result<Field, FieldError> {
    let ty = TypeRefOwned { wire: file, ..bundled::type_ref() };
    let known = revised::bundle(Some(revised::WIRE));
    Field::among(&track(ty), &BTreeMap::new(), (KNOWN, &known), path, &no_resolve)
}

fn first(id: bundled::Id) -> Vec<u8> {
    bundled::Msg { id, level: 0.25 }.to_ww_bytes_owned().expect("encodes")
}

#[test]
fn an_older_item_reads_by_the_later_definition() {
    let item = first(bundled::Id::Standard(0x123));
    let read = |path| by_later(Some(bundled::WIRE), path).expect("defined").read(&item);
    assert_eq!(read("id.Standard"), Reading::Number(f64::from(0x123)));
    assert_eq!(read("strength"), Reading::Number(0.25), "a renamed field, by its later name");
    assert_eq!(read("id.Tagged"), Reading::Absent, "a variant appended since");
    assert!(matches!(by_later(Some(bundled::WIRE), "level"), Err(FieldError::NoField)), "the earlier name");
}

#[test]
fn a_field_the_older_item_lacks_is_absent_and_not_its_default() {
    let item = first(bundled::Id::Standard(1));
    let count = by_later(Some(bundled::WIRE), "count").expect("defined");
    assert_eq!(count.read(&item), Reading::Absent, "appended at a later revision");
    assert_eq!(count.read(&[0xff]), Reading::Unread, "a payload that does not decode");
    let filter = FilterOwned { field: "count".into(), above: None, below: Some(10.0) };
    assert_eq!(filter.passes_reading(count.read(&item)), Some(false), "0 would be in the range");
    let plain = by_later(Some(bundled::WIRE), "plain").expect("defined");
    assert_eq!(plain.read(&item), Reading::Absent, "the revision that appended it is not stated");
}

#[test]
fn a_field_the_items_revision_has_is_read() {
    let msg = revised::Msg { id: revised::Id::Tagged(5), strength: 0.5, count: 9, plain: 4 };
    let item = msg.to_ww_bytes_owned().expect("encodes");
    let read = |path| by_later(Some(revised::WIRE), path).expect("defined").read(&item);
    assert_eq!(read("count"), Reading::Number(9.0));
    assert_eq!(read("plain"), Reading::Number(4.0), "the definition's own revision has all its fields");
    assert_eq!(read("id.Tagged"), Reading::Number(5.0));
}

#[test]
fn a_type_the_known_definition_does_not_read_has_no_bundle() {
    let refused = |file| matches!(by_later(file, "strength"), Err(FieldError::NoBundle));
    assert!(refused(None), "no wire stated");
    assert!(refused(Some(WireVersion::new(0, 1))), "the design line");
    assert!(refused(Some(WireVersion::new(2, 0))), "another line");
    assert!(refused(Some(WireVersion::new(1, 3))), "a newer revision");
    let mut other = bundled::type_ref();
    other.krate.crate_id = "other".into();
    let known = revised::bundle(Some(revised::WIRE));
    let read = Field::among(&track(other), &BTreeMap::new(), (KNOWN, &known), "strength", &no_resolve);
    assert!(matches!(read, Err(FieldError::NoBundle)), "another crate");
}

#[test]
fn a_newer_item_is_not_read_by_an_older_definition() {
    let known = revised::first_bundle(Some(bundled::WIRE));
    for path in ["id.Standard", "level", "strength", "count"] {
        let read = Field::among(&track(revised::type_ref()), &BTreeMap::new(), (KNOWN, &known), path, &no_resolve);
        assert!(matches!(read, Err(FieldError::NoBundle)), "{path}");
    }
}

#[test]
fn the_bundle_the_type_names_comes_first_whatever_its_wire() {
    let known = revised::bundle(Some(revised::WIRE));
    let item = first(bundled::Id::Standard(1));
    for wire in [None, Some(WireVersion::new(0, 1)), Some(bundled::WIRE)] {
        let own = BTreeMap::from([(bundled::HASH.to_vec(), Arc::<[u8]>::from(revised::first_bundle(wire)))]);
        let ty = TypeRefOwned { wire, ..bundled::type_ref() };
        let level = Field::among(&track(ty.clone()), &own, (KNOWN, &known), "level", &no_resolve).expect("the file's own");
        assert_eq!(level.read(&item), Reading::Number(0.25), "{wire:?}");
        let same = Field::among(&track(ty), &BTreeMap::new(), (&bundled::HASH, &revised::first_bundle(wire)), "level", &no_resolve);
        assert_eq!(same.expect("the known one of that hash").read(&item), Reading::Number(0.25), "{wire:?}");
    }
}

/// `eventfull_core`'s own bundle reads the items of an earlier build, and not those of a later one.
#[test]
fn a_core_type_of_an_earlier_build_reads() {
    let mark = eventfull_core::LiveLogMark { track: 3, on: true, first_ordinal: 1200 };
    let item = mark.to_ww_bytes_owned().expect("encodes");
    let reads = ww_self::snapshot::decode(eventfull_core::SNAPSHOT_BUNDLE)
        .expect("decodes")
        .crate_wire(0)
        .expect("states its wire");
    let at = |revision| {
        let wire = Some(WireVersion::new(reads.line.0, revision));
        let ty = TypeRefOwned {
            bundle: b"another1".to_vec(),
            wire,
            ..eventfull_core::type_ref_owned("LiveLogMark")
        };
        Field::new(&track(ty), &BTreeMap::new(), "first_ordinal", &no_resolve)
    };
    assert_eq!(at(0).expect("an earlier build's").read(&item), Reading::Number(1200.0));
    assert!(matches!(at(reads.revision.0 + 1), Err(FieldError::NoBundle)));
}

/// An item with a bool, an optional number and an optional struct.
#[derive_shrink_wrap(owned, derive(Debug, Clone))]
struct Report {
    ok: bool,
    gain: Option<f32>,
    msg: Option<bundled::Msg>,
}

/// The field `path` of [Report] items.
fn of_report(path: &str) -> Field {
    let mut bundle = ww_self::snapshot::decode(&bundled::bundle()).expect("the bundle decodes");
    let ww_self::TypeLocationOwned::InLine { ty: TypeOwned::Struct(msg), .. } = bundle.types.first().expect("Msg") else {
        panic!("Msg comes first")
    };
    let FieldsOwned::Named(fields) = &msg.fields else {
        panic!("named fields")
    };
    let [id, level] = fields.as_slice() else { panic!("two fields") };
    let field = |name: &str, ty| FieldOwned { ident: Some(name.into()), ty, ..id.clone() };
    let option = |ty| TypeOwned::Option { some_ty: ty };
    let report = ItemStructOwned {
        ident: "Report".into(),
        fields: FieldsOwned::Named(vec![
            field("ok", TypeOwned::Bool),
            field("gain", option(Box::new(level.ty.clone()))),
            field("msg", option(Box::new(TypeOwned::OutOfLine { type_idx: UNib32(0) }))),
        ]),
        ..msg.clone()
    };
    bundle
        .types
        .push(ww_self::TypeLocationOwned::InLine { ty: TypeOwned::Struct(report), crate_idx: UNib32(0) });
    let bundle = ww_self::snapshot::encode(&bundle).expect("encodes");
    let ty = TypeRefOwned { path: "Report".into(), ..bundled::type_ref() };
    let bundles = BTreeMap::from([(ty.bundle.clone(), Arc::from(bundle))]);
    Field::new(&track(ty), &bundles, path, &no_resolve).expect("defined")
}

#[test]
fn a_bool_reads_as_one_or_zero_and_an_option_as_what_it_holds() {
    let msg = bundled::Msg { id: bundled::Id::Standard(7), level: 0.5 };
    let full = Report { ok: true, gain: Some(9.0), msg: Some(msg) }.to_ww_bytes_owned().expect("encodes");
    let bare = Report { ok: false, gain: None, msg: None }.to_ww_bytes_owned().expect("encodes");
    let read = |path| [&full, &bare].map(|item| of_report(path).read(item));
    assert_eq!(read("ok"), [Reading::Number(1.0), Reading::Number(0.0)]);
    assert_eq!(read("gain"), [Reading::Number(9.0), Reading::Absent]);
    assert_eq!(read("msg.level"), [Reading::Number(0.5), Reading::Absent]);
    assert_eq!(read("msg.id.Standard"), [Reading::Number(7.0), Reading::Absent]);
    assert_eq!(read("msg.id.Extended"), [Reading::Absent; 2]);
}
