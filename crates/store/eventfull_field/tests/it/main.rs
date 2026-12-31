//! A field read through structs and enum variants of a type only a bundle describes, as a filter takes it: a number,
//! an item of another variant, a payload that does not decode, and the paths refused.

use std::collections::BTreeMap;
use std::sync::Arc;

use eventfull_core::EventsDef;
use eventfull_datagen::attitude::{self, Attitude};
use eventfull_datagen::bundled::{HASH, Id, Msg, bundle, type_ref};
use eventfull_datagen::named::{self, HeldOwned, NamedValueOwned, SheetOwned};
use eventfull_field::{Field, FieldError, FilterOwned, NumberAt, Reading, numbers_of};
use exact_units::Fixed;
use shrink_wrap::prelude::*;
use ww_self::signature::no_resolve;
use ww_self::{ApiItemKindOwned, ApiItemOwned, Multiplicity, PropertyAccess, TypeOwned};
use ww_tape::{ClockNum, Ends, ItemsOwned, TrackDefOwned, TrackKey, TrackKindOwned, TrackNum, TrackRepeat};

fn track() -> TrackDefOwned {
    TrackDefOwned {
        number: TrackNum::new(1),
        key: TrackKey(0x5),
        clock: ClockNum::new(1),
        dimensions: Vec::new(),
        items: ItemsOwned::ShrinkWrap(type_ref()),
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

/// A property's track names no item type: its path in the bundle of its API tells it.
#[test]
fn the_type_of_a_property_is_told_by_its_path() {
    let saved = eventfull_datagen::revised::encoded(|b| {
        b.root.items = vec![ApiItemOwned {
            id: UNib32(3),
            kind: ApiItemKindOwned::Property {
                ty: TypeOwned::OutOfLine { type_idx: UNib32(0) },
                access: PropertyAccess::ReadOnly { observe: true },
                write_err_ty: None,
                errors: None,
                batched: None,
            },
            multiplicity: Multiplicity::Flat,
            since: None,
            ident: "last".into(),
            docs: vec![],
            optional: None,
            meta: None,
            identity: None,
        }];
    });
    let at = |id| TrackDefOwned {
        items: ItemsOwned::WireWeaver {
            api: type_ref().krate,
            bundle: HASH.to_vec(),
            path: vec![UNib32(id)],
            keys: vec![],
            item: None,
            wire: None,
        },
        ..track()
    };
    let bundles = BTreeMap::from([(HASH.to_vec(), Arc::<[u8]>::from(saved))]);
    let level = Field::new(&at(3), &bundles, "level", &no_resolve).expect("a field of its value");
    assert_eq!(level.read(&bytes(&Msg { id: Id::Standard(1), level: 0.25 })), Reading::Number(0.25));
    let numbers = numbers_of(&at(3), &bundles, &no_resolve).expect("a type");
    assert!(numbers.iter().any(|n| n.path == "level"));
    assert!(matches!(numbers_of(&at(4), &bundles, &no_resolve), Err(FieldError::NoType)), "nothing at the path");
    assert!(matches!(numbers_of(&at(3), &BTreeMap::new(), &no_resolve), Err(FieldError::NoBundle)));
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

#[test]
fn every_number_of_a_type_is_listed_by_its_path() {
    let bundles = BTreeMap::from([(HASH.to_vec(), Arc::<[u8]>::from(bundle()))]);
    let listed = numbers_of(&track(), &bundles, &no_resolve).expect("the type is defined");
    let paths: Vec<&str> = listed.iter().map(|n| n.path.as_str()).collect();
    assert_eq!(paths, ["id.Standard", "id.Extended", "id.Remote.len", "level"]);
    for path in paths {
        assert!(field_at(path).is_ok(), "{path} reads");
    }
}

/// A burst's bundle names `exact_units`' numbers and leaves their definition out.
#[test]
fn quantities_kept_by_name_alone_are_listed_and_read() {
    let def = TrackDefOwned {
        items: ItemsOwned::ShrinkWrap(eventfull_core::type_ref_owned("Burst")),
        ..track()
    };
    let listed = numbers_of(&def, &BTreeMap::new(), &no_resolve).expect("eventfull_core's own bundle");
    let units: Vec<_> = listed
        .iter()
        .map(|NumberAt { path, unit, is_bool }| (path.as_str(), unit.as_ref().map(|u| u.symbol.as_str()), *is_bool))
        .collect();
    assert_eq!(
        units,
        [
            ("peak", None, false),
            ("rise", Some("s"), false),
            ("energy", Some("s"), false),
            ("centroid", Some("Hz"), false),
            ("ratio", None, false),
            ("cut", None, true)
        ]
    );
    let item = eventfull_core::Burst {
        peak: Fixed::try_new(0.5).expect("finite"),
        rise: Fixed::try_new(0.25).expect("finite"),
        energy: Fixed::try_new(2.0).expect("finite"),
        centroid: Fixed::try_new(440.0).expect("finite"),
        ratio: Fixed::try_new(3.0).expect("finite"),
        cut: true,
    };
    let item = item.to_ww_bytes_owned().expect("encodes");
    let read = |path: &str| Field::new(&def, &BTreeMap::new(), path, &no_resolve).expect("listed").read(&item);
    let values = listed.iter().map(|n| read(&n.path));
    assert_eq!(values.collect::<Vec<_>>(), [0.5, 0.25, 2.0, 440.0, 3.0, 1.0].map(Reading::Number));
}

/// Items a script wrote name their fields themselves: the type tells no names, so an item answers for its own.
#[test]
fn a_name_the_producer_chose_is_found_in_the_list_of_named_values() {
    let def = TrackDefOwned { items: ItemsOwned::ShrinkWrap(named::type_ref()), ..track() };
    let bundles = BTreeMap::from([(named::HASH.to_vec(), Arc::<[u8]>::from(named::bundle()))]);
    let value = |name: &str, value| NamedValueOwned { name: name.into(), value };
    let item = SheetOwned {
        row: 7,
        values: vec![
            value("rail", HeldOwned::Number { value: 3.3, unit: "V".into() }),
            value("good", HeldOwned::Flag(true)),
            value("note", HeldOwned::Text("warm".into())),
            value("adc.0", HeldOwned::Number { value: 12.0, unit: String::new() }),
        ],
    };
    let item = item.to_ww_bytes_owned().expect("encodes");
    let read = |path: &str| Field::new(&def, &bundles, path, &no_resolve).expect("a name of its own").read(&item);
    assert_eq!(read("row"), Reading::Number(7.0), "a field of the type comes first");
    assert_eq!(read("rail"), Reading::Number(3.3));
    assert_eq!(read("good"), Reading::Number(1.0));
    assert_eq!(read("adc.0"), Reading::Number(12.0), "a name with a dot");
    assert_eq!(read("note"), Reading::Absent, "a text is no number");
    assert_eq!(read("other"), Reading::Absent, "a name this item does not hold");
    let refused = Field::new(&def, &bundles, "row.x", &no_resolve);
    assert!(matches!(refused, Err(FieldError::NoField)), "a number holds no names");
    let broken = Field::new(&def, &bundles, "rail", &no_resolve).expect("a name").read(&[]);
    assert_eq!(broken, Reading::Unread);
}

/// A partner of a message is named by an enum, a text or a number, whichever the item holds.
#[test]
fn a_field_is_read_in_words() {
    let bundles = BTreeMap::from([(HASH.to_vec(), Arc::<[u8]>::from(bundle()))]);
    let words = |path: &str| Field::in_words(&track(), &bundles, path, &no_resolve).expect("a path with words");
    let msg = |id| bytes(&Msg { id, level: 0.5 });
    assert_eq!(words("id").read_text(&msg(Id::Standard(7))).as_deref(), Some("Standard"));
    assert_eq!(words("id").read_text(&msg(Id::Remote { len: 7 })).as_deref(), Some("Remote"));
    assert_eq!(words("id.Standard").read_text(&msg(Id::Standard(7))).as_deref(), Some("7"));
    assert_eq!(words("id.Standard").read_text(&msg(Id::Extended(7))), None, "another variant holds none");
    assert_eq!(words("level").read_text(&msg(Id::Standard(7))).as_deref(), Some("0.5"));
    assert_eq!(words("").read_text(&msg(Id::Standard(7))), None, "a struct has no words");
    assert_eq!(words("id").read_text(&[0xff]), None);
    assert!(matches!(Field::in_words(&track(), &bundles, "nope", &no_resolve), Err(FieldError::NoField)));
}

#[test]
fn a_named_value_is_read_in_words() {
    let def = TrackDefOwned { items: ItemsOwned::ShrinkWrap(named::type_ref()), ..track() };
    let bundles = BTreeMap::from([(named::HASH.to_vec(), Arc::<[u8]>::from(named::bundle()))]);
    let words = |path: &str| Field::in_words(&def, &bundles, path, &no_resolve).expect("a name is taken");
    let value = |name: &str, value| NamedValueOwned { name: name.into(), value };
    let values = vec![value("who", HeldOwned::Text("source".into())), value("nack", HeldOwned::Flag(true))];
    let item = SheetOwned { row: 1, values }.to_ww_bytes_owned().expect("a sheet encodes");
    assert_eq!(words("who").read_text(&item).as_deref(), Some("source"));
    assert_eq!(words("nack").read_text(&item).as_deref(), Some("true"));
    assert_eq!(words("other").read_text(&item), None);
}

fn attitude_at(path: &str) -> Result<Field, FieldError> {
    let def = TrackDefOwned { items: ItemsOwned::ShrinkWrap(attitude::type_ref()), ..track() };
    let bundles = BTreeMap::from([(attitude::HASH.to_vec(), Arc::<[u8]>::from(attitude::bundle()))]);
    Field::new(&def, &bundles, path, &no_resolve)
}

/// An element of an array or a tuple is named by its place, as the graphs of an item name it.
#[test]
fn a_place_in_an_array_or_a_tuple_is_a_name() {
    let item = Attitude::new(1, [0.5, -0.5, 0.25, 0.125]).to_ww_bytes_owned().expect("encodes");
    let read = |path: &str| attitude_at(path).expect("a place").read(&item);
    let values = ["xyzw.0", "xyzw.1", "xyzw.2", "xyzw.3"].map(read);
    assert_eq!(values, [-0.5, 0.25, 0.125, 0.5].map(Reading::Number));
    assert_eq!(read("q.w"), Reading::Number(0.5), "beside it by name");
    assert_eq!(read("spin.1"), Reading::Number(0.0), "in a tuple that may be missing");
    let first = Attitude::new(0, [1.0, 0.0, 0.0, 0.0]).to_ww_bytes_owned().expect("encodes");
    assert_eq!(attitude_at("spin.0").expect("a place").read(&first), Reading::Absent, "no tuple there");
    let filter = FilterOwned { field: "xyzw.3".into(), above: Some(0.4), below: None };
    assert_eq!(filter.passes_reading(read("xyzw.3")), Some(true), "a filter takes the same path");
}

#[test]
fn a_place_that_is_not_there_is_refused() {
    for path in ["xyzw.4", "xyzw.00", "xyzw.+1", "xyzw.x", "spin.2", "xyzw.0.0", "q.0", "seq.0"] {
        assert!(matches!(attitude_at(path), Err(FieldError::NoField)), "{path}");
    }
}

#[test]
fn the_places_of_a_short_array_are_listed() {
    let def = TrackDefOwned { items: ItemsOwned::ShrinkWrap(attitude::type_ref()), ..track() };
    let bundles = BTreeMap::from([(attitude::HASH.to_vec(), Arc::<[u8]>::from(attitude::bundle()))]);
    let listed = numbers_of(&def, &bundles, &no_resolve).expect("the type is defined");
    let paths: Vec<&str> = listed.iter().map(|n| n.path.as_str()).collect();
    let want = [
        "seq", "q.w", "q.x", "q.y", "q.z", "xyzw.0", "xyzw.1", "xyzw.2", "xyzw.3", "spin.0", "spin.1",
    ];
    assert_eq!(paths, want);
}
