//! Items shown by their look, or field by field, from their bytes and a bundle.
#![expect(clippy::indexing_slicing, reason = "a test changes the bytes it wrote")]

use std::error::Error as _;
use std::sync::{Arc, OnceLock};

use eventfull_look::{LookOwned, Severity, ShowError, Shower, Shown, ShownField, ShownRow, ShownValue};
use shrink_wrap::prelude::*;
use shrink_wrap::{ElementSize, UNib32};
use ww_self::{ApiBundleOwned, FieldOwned, FieldsOwned, FieldsValueOwned, ItemEnumOwned, ItemStructOwned, Repr, TypeOwned, ValueOwned};
use ww_self::{TypeLocationOwned, VariantOwned};

/// Defines the item types, and keeps their source for [bundle]: the types and their definitions are one text.
macro_rules! items {
    ($($source:tt)*) => {
        mod items {
            $($source)*
        }
        const SOURCE: &str = stringify!($($source)*);
    };
}

items! {
    use exact_units::Fixed;
    use exact_units::Seq;
    use exact_units::prefix::Milli;
    use exact_units::prefix::One;
    use exact_units::units::Frame;
    use exact_units::units::Meter;
    use exact_units::units::Second;
    use exact_units::units::Volt;
    use ww_api::prelude::*;

    #[derive_shrink_wrap(borrowed, owned, ww_repr = unib32)]
    pub enum Kind {
        Read,
        Write { len: u8 },
        Raw(u16),
    }

    #[derive_shrink_wrap(borrowed, owned)]
    pub struct Status {
        pub ok: bool,
        pub code: Option<u16>,
    }

    #[derive_shrink_wrap(borrowed, owned)]
    pub struct Call<'i> {
        pub address: u16,
        pub kind: Kind,
        pub status: Status,
        pub data: RefVec<'i, u8>,
        pub note: &'i str,
        pub supply: Fixed<Volt, Milli, u16>,
        pub offset: Fixed<Meter, One, f64>,
        pub number: Seq<Frame, u32>,
        pub gain: f32,
        pub points: RefVec<'i, i32>,
    }

    #[derive_shrink_wrap(borrowed, owned)]
    pub struct Span {
        pub took: Fixed<Second, One, f64>,
        pub count: u64,
    }
}

use items::{CallOwned, Kind, Span, Status};

/// The bundle of [SOURCE], walked as a module's build walks its own, with the definitions of exact_units in it: that at the
/// commit which Cargo.lock locks, from cargo's cache.
fn bundle() -> Arc<ApiBundleOwned> {
    static BUNDLE: OnceLock<Arc<ApiBundleOwned>> = OnceLock::new();
    Arc::clone(BUNDLE.get_or_init(|| Arc::new(walked())))
}

fn walked() -> ApiBundleOwned {
    let lock = include_str!("../../../../../Cargo.lock");
    let source = lock
        .split("[[package]]")
        .find(|package| package.contains("name = \"exact_units\""))
        .and_then(|package| package.lines().find_map(|line| line.strip_prefix("source = \"git+")))
        .expect("the lock names the commit of exact_units")
        .trim_end_matches('"');
    let (url, _) = source.split_once('#').expect("a pinned commit");
    let manifest = format!(
        "[package]\nname = \"shown_items\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\n\
         exact_units = {{ git = \"{url}\", default-features = false, features = [\"shrink_wrap\"] }}\n\n[workspace]\n"
    );
    let locked = format!(
        "version = 4\n\n[[package]]\nname = \"exact_units\"\nversion = \"0.1.0\"\nsource = \"git+{source}\"\n\n\
         [[package]]\nname = \"shown_items\"\nversion = \"0.1.0\"\ndependencies = [\"exact_units\"]\n"
    );
    let dir = tempfile::tempdir().expect("a scratch directory");
    std::fs::write(dir.path().join("Cargo.toml"), manifest).expect("writes the manifest");
    std::fs::write(dir.path().join("Cargo.lock"), locked).expect("writes the lock");
    std::fs::create_dir(dir.path().join("src")).expect("makes src");
    std::fs::write(dir.path().join("src/lib.rs"), SOURCE).expect("writes the source");
    let (_, notes) = wire_weaver_core::load_crate_with_notes(dir.path()).expect("walks the crate");
    notes.definitions
}

/// The type `name` of [bundle].
fn type_of(name: &str) -> TypeOwned {
    let bundle = bundle();
    let own = bundle.ext_crates.first().expect("the crate's own version");
    let idx = ww_self::inline::find_type(&bundle, own, name).expect("defines the type");
    TypeOwned::OutOfLine { type_idx: UNib32(idx) }
}

fn shower(name: &str, look: Option<LookOwned>) -> Shower {
    Shower::new(bundle(), type_of(name), look).expect("a type of the bundle")
}

fn call() -> CallOwned {
    CallOwned {
        address: 0x1A3,
        kind: Kind::Write { len: 3 },
        status: Status { ok: false, code: Some(7) },
        data: vec![0x01, 0xA0, 0xFF],
        note: "boot ok".to_owned(),
        supply: exact_units::Fixed::new(2500),
        offset: exact_units::Fixed::try_new(0.0125).expect("a number"),
        number: exact_units::Seq::new(41),
        gain: 0.561_234_5,
        points: vec![-1, 1200],
    }
}

fn bytes(item: &CallOwned) -> Vec<u8> {
    item.to_ww_bytes_owned().expect("encodes")
}

fn line(shower: &Shower, payload: &[u8], digits: u8) -> String {
    let mut out = String::new();
    shower.line(payload, digits, &mut out).expect("an item");
    out
}

/// The line of `item` by the text `text` alone, with 3 digits.
fn by_line(text: &str, item: &CallOwned) -> String {
    line(&shower("Call", Some(LookOwned::line(text))), &bytes(item), 3)
}

fn row(name: &str, text: &str) -> ShownRow {
    ShownRow { name: name.to_owned(), text: text.to_owned() }
}

fn field(path: &str, value: ShownValue, unit: Option<&str>) -> ShownField {
    ShownField {
        path: path.to_owned(),
        name: path.to_owned(),
        value,
        unit: unit.map(str::to_owned),
    }
}

fn text(text: &str) -> ShownValue {
    ShownValue::Text(text.to_owned())
}

#[test]
fn a_look_gives_every_part_of_an_item() {
    let look = LookOwned::line("{address:x} {data}")
        .holds("Calls", "Calls on the bus.")
        .label("{address:x}")
        .title("Call {number}")
        .like("0x{address:x}")
        .key("{number}")
        .class("kind", "Read", 1)
        .class("kind", "Write", 2)
        .severity("status.ok", "false", Severity::Error)
        .severity("status.code", "7", Severity::Warning)
        .row("Address", "0x{address:x}")
        .row("Code", "{status.code}")
        .row("Bytes", "{kind.len} of {data}")
        .field("offset", "Offset", "How far it is off.")
        .field("gain", "Gain", "");
    let shower = shower("Call", Some(look));
    let payload = bytes(&call());
    assert_eq!(line(&shower, &payload, 3), "1A3 01 A0 FF");
    let mut label = "at ".to_owned();
    shower.label(&payload, 3, &mut label).expect("an item");
    assert_eq!(label, "at 1A3", "it adds to what is there");
    assert_eq!(shower.class(&payload).expect("an item"), 2);
    assert_eq!(shower.severity(&payload).expect("an item"), Severity::Error, "the first that fits");
    let shown = shower.show(&payload, 3).expect("an item");
    assert_eq!((shown.title.as_str(), shown.like.as_str(), shown.key.as_str()), ("Call 41", "0x1A3", "41"));
    assert_eq!(shown.rows, [row("Address", "0x1A3"), row("Code", "7"), row("Bytes", "3 of 01 A0 FF")]);
    let offset = shown.fields.iter().find(|field| field.path == "offset").expect("the field");
    assert_eq!((offset.name.as_str(), offset.unit.as_deref()), ("Offset", Some("m")));
    assert_eq!(shower.about("offset"), Some("How far it is off."));
    assert_eq!((shower.about("gain"), shower.about("data")), (None, None), "nothing is said of them");
}

#[test]
fn what_is_alike_is_the_same_alone_and_among_the_details() {
    let payload = bytes(&call());
    let looks = [
        (Some(LookOwned::line("x").like("{address:x} {gain}")), "1A3 0.561"),
        (Some(LookOwned::line("x")), ""),
        (Some(LookOwned::line("x").like("{nothing}")), ""),
        (None, ""),
    ];
    for (look, want) in looks {
        let shower = shower("Call", look.clone());
        let mut like = "as ".to_owned();
        shower.like(&payload, 3, &mut like).expect("an item");
        assert_eq!(like, format!("as {want}"), "it adds to what is there: {look:?}");
        assert_eq!(shower.show(&payload, 3).expect("an item").like, want, "{look:?}");
        assert!(matches!(shower.like(&[], 3, &mut like), Err(ShowError::Item(_))), "no bytes");
        assert_eq!(like, format!("as {want}"), "an error leaves it as it was");
    }
}

#[test]
fn an_item_that_no_rule_fits_is_usual_and_an_absent_row_is_left_out() {
    let look = LookOwned::line("{kind.len}")
        .class("kind", "Write", 2)
        .severity("status.ok", "false", Severity::Error)
        .row("Code", "{status.code}")
        .row("Length", "{kind.len} of {address}");
    let shower = shower("Call", Some(look));
    let item = CallOwned {
        kind: Kind::Read,
        status: Status { ok: true, code: None },
        ..call()
    };
    let payload = bytes(&item);
    assert_eq!(shower.class(&payload).expect("an item"), 0);
    assert_eq!(shower.severity(&payload).expect("an item"), Severity::Normal);
    assert_eq!(line(&shower, &payload, 3), "\u{2013}", "a field of another variant");
    let shown = shower.show(&payload, 3).expect("an item");
    assert_eq!(shown.rows, [row("Length", "\u{2013} of 419")]);
    assert!(shown.fields.iter().all(|field| field.path != "status.code" && field.path != "kind.len"));
    assert_eq!(shown.title, "", "the look has no title");
}

#[test]
fn an_item_without_a_look_is_shown_field_by_field() {
    let shower = shower("Call", None);
    let payload = bytes(&call());
    let whole = "Call address=419 kind=Write{len=3} status={ok=false code=7} data=01 A0 FF note=\"boot ok\" \
                 supply=2.50 V offset=12.5 mm number=41 gain=0.561 points=[\u{2212}1, 1\u{2009}200]";
    assert_eq!(line(&shower, &payload, 3), whole);
    let mut label = String::new();
    shower.label(&payload, 3, &mut label).expect("an item");
    assert_eq!(label, "Call address=419");
    let shown = shower.show(&payload, 3).expect("an item");
    assert_eq!((shown.title.as_str(), shown.like.as_str(), shown.key.as_str()), ("Call", "", ""));
    let fields = [
        field("address", ShownValue::Integer(419), None),
        field("kind", text("Write"), None),
        field("kind.len", ShownValue::Integer(3), None),
        field("status.ok", ShownValue::Flag(false), None),
        field("status.code", ShownValue::Integer(7), None),
        field("data", ShownValue::Bytes(vec![0x01, 0xA0, 0xFF]), None),
        field("note", text("boot ok"), None),
        field("supply", ShownValue::Number(2.5), Some("V")),
        field("offset", ShownValue::Number(0.0125), Some("m")),
        field("number", ShownValue::Integer(41), None),
        field("gain", ShownValue::Number(f64::from(0.561_234_5_f32)), None),
        field("points", text("[\u{2212}1, 1\u{2009}200]"), None),
    ];
    assert_eq!(shown.fields, fields);
    let names: Vec<_> = shown.rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(names, fields.iter().map(|field| field.path.as_str()).collect::<Vec<_>>());
    assert!(shown.rows.contains(&row("offset", "12.5 mm")));
}

#[test]
fn numbers_take_the_digits_given_in() {
    let shower = shower("Call", Some(LookOwned::line("{gain} {offset} {supply}")));
    let payload = bytes(&call());
    assert_eq!(line(&shower, &payload, 3), "0.561 12.5 mm 2.50 V");
    assert_eq!(line(&shower, &payload, 6), "0.561234 12.5000 mm 2.500 V", "whole millivolts are stored");
    let zero = CallOwned { supply: exact_units::Fixed::new(0), ..call() };
    assert_eq!(by_line("{supply}", &zero), "0 mV");
}

#[test]
fn a_long_time_stays_in_seconds() {
    let shower = shower("Span", Some(LookOwned::line("{took}, {count}")));
    let span = |took| Span {
        took: exact_units::Fixed::try_new(took).expect("a number"),
        count: u64::MAX,
    };
    let shown = |took| line(&shower, &span(took).to_ww_bytes_owned().expect("encodes"), 4);
    assert_eq!(shown(0.0025), "2.500 ms, 18\u{2009}446\u{2009}744\u{2009}073\u{2009}709\u{2009}551\u{2009}615");
    assert!(shown(1200.0).starts_with("1\u{2009}200 s,"), "{}", shown(1200.0));
}

#[test]
fn a_text_says_how_a_number_is_written() {
    let item = call();
    assert_eq!(by_line("{address:x} {address:b} {address:2}", &item), "1A3 110100011 419.00");
    assert_eq!(by_line("{gain:1} {supply:1} {offset:2}", &item), "0.6 2.5 V 12.50 mm");
    assert_eq!(by_line("{data:b}", &item), "00000001 10100000 11111111");
    assert_eq!(by_line("{{{points.1}}} {points.9} {data.1:x}", &item), "{1\u{2009}200} \u{2013} A0");
    let raw = CallOwned { kind: Kind::Raw(5), ..call() };
    assert_eq!(by_line("{kind} {kind.0}", &raw), "Raw(5) 5");
}

#[test]
fn hex_and_binary_of_a_quantity_are_its_stored_number() {
    let item = call();
    assert_eq!(by_line("{supply:x} {supply:b}", &item), "9C4 100111000100");
    assert_eq!(by_line("{offset:x}", &item), "12.5 mm", "a float has no such digits");
}

#[test]
fn a_key_is_the_same_for_any_digits_and_another_for_any_other_value() {
    let shower = shower("Call", Some(LookOwned::line("x").key("{gain} {offset} {supply} {points}")));
    let key = |item: &CallOwned, digits| shower.show(&bytes(item), digits).expect("an item").key;
    let of_gain = |gain| CallOwned { gain, ..call() };
    assert_eq!(key(&of_gain(0.5), 3), "0.5 0.0125 2500 [-1, 1200]");
    assert_eq!(key(&of_gain(0.5612), 3), key(&of_gain(0.5612), 5));
    assert_ne!(key(&of_gain(0.5612), 3), key(&of_gain(0.5614), 3));
    // more elements and more characters than a text shows, another only at its end
    let long = |last| CallOwned { points: (0..2000).chain([last]).collect(), ..call() };
    let (one, other) = (key(&long(1), 3), key(&long(2), 3));
    assert_ne!(one, other);
    assert_eq!(one, key(&long(1), 6));
    assert_eq!(one.chars().count(), 1024 + 2 + 16, "its start and the hash of the whole");
}

#[test]
fn a_rule_finds_a_decimal_number_that_is_stored_in_an_f32() {
    let look = LookOwned::line("x").severity("gain", "0.1", Severity::Error).class("offset", "0.1", 1);
    let shower = shower("Call", Some(look));
    let of = |gain, offset| CallOwned {
        gain,
        offset: exact_units::Fixed::try_new(offset).expect("a number"),
        ..call()
    };
    let hit = bytes(&of(0.1, 0.1));
    assert_eq!(shower.severity(&hit).expect("an item"), Severity::Error);
    assert_eq!(shower.class(&hit).expect("an item"), 1);
    // an f64 that is the f32 nearest to 0.1 is not 0.1
    let near = bytes(&of(0.100_001, f64::from(0.1_f32)));
    assert_eq!(shower.severity(&near).expect("an item"), Severity::Normal);
    assert_eq!(shower.class(&near).expect("an item"), 0);
}

#[test]
fn a_look_that_names_an_unknown_field_shows_the_item_field_by_field() {
    let payload = bytes(&call());
    let plain = shower("Call", None);
    let looks = [
        LookOwned::line("{nothing}"),
        LookOwned::line("x").row("Row", "{status.nothing}"),
        LookOwned::line("x").title("{supply.value}"),
        LookOwned::line("x").class("nothing", "1", 1),
        LookOwned::line("x").field("nothing", "Nothing", ""),
    ];
    for look in looks {
        let look = look.severity("status.ok", "false", Severity::Error);
        let shower = shower("Call", Some(look.clone()));
        assert_eq!(line(&shower, &payload, 3), line(&plain, &payload, 3), "{look:?}");
        assert_eq!(shower.show(&payload, 3).expect("an item"), plain.show(&payload, 3).expect("an item"), "{look:?}");
        assert_eq!(shower.severity(&payload).expect("an item"), Severity::Error, "a field that is there counts");
    }
}

#[test]
fn bytes_that_are_no_item_give_an_error() {
    let shower = shower("Call", Some(LookOwned::line("{address}").severity("status.ok", "false", Severity::Error)));
    let mut out = "before".to_owned();
    let refused = shower.line(&[], 3, &mut out).expect_err("no bytes");
    assert!(matches!(refused, ShowError::Item(_)), "{refused:?}");
    assert!(refused.source().is_some(), "it keeps its cause");
    assert!(shower.label(&[0x01], 3, &mut out).is_err());
    assert_eq!(out, "before");
    assert!(shower.class(&[]).is_err());
    assert!(shower.severity(&[]).is_err());
    assert!(shower.show(&[], 3).is_err());
}

/// Cut and changed bytes read as an item or are refused: each call returns, and what it makes is bounded.
#[test]
fn an_item_is_checked_whole() {
    let shower = shower("Call", None);
    let whole = bytes(&call());
    shower.check(&whole).expect("one item");
    let behind = [whole.as_slice(), &[0; 16]].concat();
    assert!(matches!(shower.check(&behind), Err(ShowError::Item(_))), "something behind it");
    assert!(matches!(shower.check(&[]), Err(ShowError::Item(_))), "nothing");
    assert!(shower.check(&whole[..whole.len() / 2]).is_err(), "cut short");
}

#[test]
fn damaged_bytes_never_panic() {
    let look = LookOwned::line("{address:x} {kind.len} {points.1}")
        .label("{status.code}")
        .title("{note}")
        .like("{supply:x} {data:b}")
        .key("{number} {data} {points}")
        .class("kind", "Write", 1)
        .severity("status.code", "7", Severity::Error)
        .row("Code", "{status.code}")
        .row("Points", "{points}");
    for look in [None, Some(look)] {
        damaged(&shower("Call", look));
    }
}

fn damaged(shower: &Shower) {
    let good = bytes(&call());
    let cut = (0..good.len()).map(|len| good[..len].to_vec());
    let changed = (0..good.len()).flat_map(|at| {
        [0x00, 0x7F, 0x80, 0xFF].map(|byte| {
            let mut bytes = good.clone();
            bytes[at] = byte;
            bytes
        })
    });
    for payload in cut.chain(changed) {
        let mut out = String::new();
        let read = shower.line(&payload, 3, &mut out).is_ok();
        assert_eq!(shower.show(&payload, 3).is_ok(), read, "{payload:02X?}");
        assert_eq!(shower.label(&payload, 3, &mut String::new()).is_ok(), read, "{payload:02X?}");
        assert_eq!(shower.like(&payload, 3, &mut String::new()).is_ok(), read, "{payload:02X?}");
        assert_eq!(shower.class(&payload).is_ok(), read, "{payload:02X?}");
        assert_eq!(shower.severity(&payload).is_ok(), read, "{payload:02X?}");
        assert!(out.chars().count() <= 1026, "a text and its two dots");
    }
}

#[test]
fn a_text_that_misleads_is_escaped_and_a_long_one_is_cut() {
    let item = CallOwned { note: "a\u{202e}b\nc".to_owned(), ..call() };
    assert_eq!(by_line("{note}", &item), "a\\u{202e}b\\nc");
    let long = CallOwned { note: "\u{e9}".repeat(5000), data: vec![0xAB; 300], ..call() };
    let note = by_line("{note}", &long);
    assert_eq!((note.chars().count(), note.ends_with("\u{e9}..")), (1026, true));
    let data = by_line("{data}", &long);
    assert!(data.ends_with("AB AB .. 300 B"), "{data}");
    let shown = shower("Call", None).show(&bytes(&long), 3).expect("an item");
    let many = CallOwned { points: vec![7; 30_000], ..call() };
    let cells = shower("Call", None).show(&bytes(&many), 3).expect("an item").fields;
    let points = cells.iter().find(|field| field.path == "points").expect("the field");
    let ShownValue::Text(points) = &points.value else {
        panic!("a list is a text: {points:?}");
    };
    assert_eq!((points.len(), points.ends_with("..")), (65_536 + 2, true), "a cell has a limit of its own");
    assert!(
        shown.fields.contains(&field("data", ShownValue::Bytes(vec![0xAB; 300]), None)),
        "a cell has all of it"
    );
}

#[test]
fn what_cannot_show_items_is_refused_at_once() {
    let bad_look = Shower::new(bundle(), type_of("Call"), Some(LookOwned::line("{")));
    assert!(matches!(bad_look, Err(ShowError::Look(_))));
    let no_type = Shower::new(bundle(), TypeOwned::OutOfLine { type_idx: UNib32(99_999) }, None);
    assert!(matches!(no_type, Err(ShowError::Type(_))));
    let mut broken = ApiBundleOwned::clone(&bundle());
    broken.types.push(TypeLocationOwned::InLine { ty: TypeOwned::Bool, crate_idx: UNib32(0) });
    let broken = Shower::new(Arc::new(broken), type_of("Call"), None);
    assert!(matches!(broken, Err(ShowError::Bundle(_))), "only a struct or an enum is a definition");
}

#[test]
fn a_bundle_whose_generic_types_are_filled_in_shows_the_same() {
    let mut filled = ApiBundleOwned::clone(&bundle());
    ww_self::generics::prepare(&mut filled).expect("its generic types resolve");
    let shower = Shower::new(Arc::new(filled), type_of("Call"), None).expect("a type of the bundle");
    let payload = bytes(&call());
    assert_eq!(line(&shower, &payload, 3), line(&self::shower("Call", None), &payload, 3));
}

fn structure(ident: &str, fields: FieldsOwned) -> TypeOwned {
    TypeOwned::Struct(ItemStructOwned {
        instance_of: None,
        size: ElementSize::Unsized,
        crate_idx: UNib32(0),
        docs: vec![],
        ident: ident.to_owned(),
        path: None,
        generics: vec![],
        fields,
        sparse: false,
        extra: None,
    })
}

fn defined(ident: Option<&str>, ty: TypeOwned) -> FieldOwned {
    FieldOwned {
        ident: ident.map(str::to_owned),
        default: None,
        since: None,
        ty,
        docs: vec![],
        slot: None,
        series_opaque: false,
    }
}

/// The variants `Shift` and `Ctrl`.
fn modifier() -> TypeOwned {
    let variant = |ident: &str, discriminant| VariantOwned {
        docs: vec![],
        ident: ident.to_owned(),
        fields: FieldsOwned::Unit,
        discriminant: UNib32(discriminant),
        since: None,
    };
    TypeOwned::Enum(ItemEnumOwned {
        instance_of: None,
        future_version: None,
        size: ElementSize::Unsized,
        repr: Repr::UNib32,
        crate_idx: UNib32(0),
        docs: vec![],
        ident: "Modifier".to_owned(),
        path: None,
        generics: vec![],
        variants: vec![variant("Shift", 0), variant("Ctrl", 1)],
    })
}

/// A set of flags is shown by its variants, and any of them names a class. A struct of one field without a name is that field.
#[test]
fn flags_and_wrapped_values_are_shown() {
    let mut bundle = ApiBundleOwned::clone(&bundle());
    let first = u32::try_from(bundle.types.len()).expect("few types");
    let out_of_line = |nth: u32| TypeOwned::OutOfLine { type_idx: UNib32(first + nth) };
    let set = TypeOwned::EnumSet(Box::new(out_of_line(0)));
    let tag = structure("Tag", FieldsOwned::Unnamed(vec![defined(None, TypeOwned::String)]));
    let key = vec![defined(Some("held"), set), defined(Some("tag"), out_of_line(1))];
    for ty in [modifier(), tag, structure("Key", FieldsOwned::Named(key))] {
        bundle.types.push(TypeLocationOwned::InLine { ty, crate_idx: UNib32(0) });
    }
    let tag = ValueOwned::Struct {
        fields: FieldsValueOwned::Unnamed(vec![ValueOwned::String("left".to_owned())]),
    };
    let held = ("held".to_owned(), ValueOwned::EnumSet(0b101));
    let value = ValueOwned::Struct {
        fields: FieldsValueOwned::Named(vec![held, ("tag".to_owned(), tag)]),
    };
    let payload = value.ser_shrink_wrap_dyn(&out_of_line(2), &bundle).expect("encodes");
    let look = LookOwned::line("{held} {held:b} {tag} {tag.0}").class("held", "Ctrl", 1).class("held", "Shift", 2);
    let bundle = Arc::new(bundle);
    let shower = Shower::new(Arc::clone(&bundle), out_of_line(2), Some(look)).expect("a type of the bundle");
    assert_eq!(line(&shower, &payload, 3), "[Shift, <unknown 2>] 101 left left");
    assert_eq!(shower.class(&payload).expect("an item"), 2);
    let shown: Shown = shower.show(&payload, 3).expect("an item");
    assert_eq!(shown.fields, [field("held", text("[Shift, <unknown 2>]"), None), field("tag", text("left"), None)]);

    // the look may name the field within the wrapping struct, or that struct
    for path in ["tag", "tag.0"] {
        let look = LookOwned::line("x").field(path, "Side", "Which side it is on.");
        let shower = Shower::new(Arc::clone(&bundle), out_of_line(2), Some(look)).expect("a type of the bundle");
        let shown = shower.show(&payload, 3).expect("an item");
        let names: Vec<_> = shown.fields.iter().map(|field| (field.path.as_str(), field.name.as_str())).collect();
        assert_eq!(names, [("held", "held"), ("tag", "Side")], "{path}");
        assert_eq!(shower.about("tag"), Some("Which side it is on."), "{path}");
        assert_eq!(shower.about(path), Some("Which side it is on."), "{path}");
    }
}

/// An item of 40 groups of 30 flags: 1200 fields.
#[test]
fn an_item_of_too_many_fields_says_how_many_are_left_out() {
    let mut bundle = ApiBundleOwned::clone(&bundle());
    let first = u32::try_from(bundle.types.len()).expect("few types");
    let out_of_line = |nth: u32| TypeOwned::OutOfLine { type_idx: UNib32(first + nth) };
    let fields = |count: usize, ty: &TypeOwned| {
        let field = |k| defined(Some(&format!("f{k}")), ty.clone());
        FieldsOwned::Named((0..count).map(field).collect())
    };
    let types = [
        structure("Group", fields(30, &TypeOwned::Bool)),
        structure("Groups", fields(40, &out_of_line(0))),
    ];
    for ty in types {
        bundle.types.push(TypeLocationOwned::InLine { ty, crate_idx: UNib32(0) });
    }
    let values = |count: usize, value: &ValueOwned| ValueOwned::Struct {
        fields: FieldsValueOwned::Named((0..count).map(|k| (format!("f{k}"), value.clone())).collect()),
    };
    let value = values(40, &values(30, &ValueOwned::Bool(true)));
    let payload = value.ser_shrink_wrap_dyn(&out_of_line(1), &bundle).expect("encodes");
    let bundle = Arc::new(bundle);
    let shown = |look| {
        let shower = Shower::new(Arc::clone(&bundle), out_of_line(1), look).expect("a type of the bundle");
        shower.show(&payload, 3).expect("an item")
    };
    let plain = shown(None);
    assert_eq!((plain.fields.len(), plain.more_fields, plain.rows.len()), (1024, 176, 1025));
    assert_eq!(plain.rows.last(), Some(&row("..", "176 more fields")));
    let own_rows = shown(Some(LookOwned::line("x").row("First", "{f0.f0}")));
    assert_eq!((own_rows.fields.len(), own_rows.more_fields), (1024, 176));
    assert_eq!(own_rows.rows, [row("First", "true")], "the rows of the look are all there");
    let few = shower("Call", None).show(&bytes(&call()), 3).expect("an item");
    assert_eq!(few.more_fields, 0, "every field is listed");
}

/// An item that is one value, as a stream of texts sends, is that value.
#[test]
fn an_item_that_is_one_value_is_shown() {
    let bundle = bundle();
    let payload = ValueOwned::String("boot ok".to_owned()).ser_shrink_wrap_dyn(&TypeOwned::String, &bundle);
    let shower = Shower::new(bundle, TypeOwned::String, None).expect("a type of its own");
    let payload = payload.expect("encodes");
    assert_eq!(line(&shower, &payload, 3), "boot ok");
    let shown = shower.show(&payload, 3).expect("an item");
    let value = ShownField { name: "value".to_owned(), ..field("", text("boot ok"), None) };
    assert_eq!((shown.fields, shown.rows), (vec![value], vec![row("value", "boot ok")]));
}
