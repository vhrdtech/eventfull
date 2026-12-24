use std::sync::Arc;

use shrink_wrap::SerializeShrinkWrapOwned as _;
use ww_tape::TypeRefOwned;

use super::*;

fn labels(d: &TrackDecoder, payload: &[u8]) -> Vec<String> {
    let mut t = Texts::default();
    d.labels(payload, 0, &mut t);
    t.list(t.list_since(0)).map(str::to_owned).collect()
}

fn tooltip(d: &TrackDecoder, payload: &[u8]) -> Vec<(String, String)> {
    let mut t = Tooltip::default();
    d.tooltip(payload, 0, &mut t);
    t.items()
        .flat_map(|i| i.lines().map(|(n, v)| (n.to_owned(), v.to_owned())).collect::<Vec<_>>())
        .collect()
}

/// The title of the first item `d` makes of `payload`.
fn title(d: &TrackDecoder, payload: &[u8]) -> Option<String> {
    let mut t = Tooltip::default();
    d.tooltip(payload, 0, &mut t);
    t.items().next().and_then(|i| i.title()).map(|(s, _)| s.to_owned())
}

fn pairs(v: &[(&str, &str)]) -> Vec<(String, String)> {
    v.iter().map(|(n, v)| ((*n).to_owned(), (*v).to_owned())).collect()
}

/// An item type of `eventfull_core`'s bundle at `path`.
fn core_type(path: &str) -> TypeRefOwned {
    eventfull_core::type_ref_owned(path)
}

fn with_core_bundle() -> Decoders {
    let mut d = Decoders::default();
    let added = d.add_bundle(eventfull_core::SNAPSHOT_BUNDLE).expect("eventfull_core's bundle");
    assert_eq!(added.hash, eventfull_core::SNAPSHOT_API_HASH, "the hash a track names it by");
    assert_eq!(added.krate, eventfull_core::crate_version().crate_id, "its root crate");
    d
}

/// A type of `eventfull_core` at `path` as another build named it: another bundle hash and crate version.
fn older_core_type(path: &str) -> TypeRefOwned {
    let mut krate = eventfull_core::crate_version().make_owned();
    krate.version.minor = shrink_wrap::UNib32(krate.version.minor.0 + 1000);
    TypeRefOwned {
        bundle: vec![0x01; 8],
        krate,
        path: path.to_owned(),
        // what the bundle at hand was saved at: behind `VERSION` while a change waits for a release
        wire: ww_self::snapshot::decode(eventfull_core::SNAPSHOT_BUNDLE).expect("this build's own").crate_wire(0),
    }
}

#[test]
fn text_payload_is_labelled_by_its_first_line() {
    let d = Decoders::default().for_track(&ItemsOwned::RawBytes);
    assert_eq!(d.kind(), DecoderKind::Bytes);
    assert_eq!(labels(&d, b"\nmotor started at 12 rpm\nsecond line"), ["motor started at 12 rpm", "motor starte.."]);
    assert_eq!(labels(&d, b"short"), ["short"]);
    let long = "x".repeat(100);
    let got = labels(&d, long.as_bytes());
    assert_eq!(got.first().map(|s| s.chars().count()), Some(fallback::LABEL_CHARS_MAX + 2), "cut, with ..");
    assert_eq!(tooltip(&d, b"hello"), pairs(&[("text", "hello"), ("bytes", "5")]));
}

#[test]
fn binary_payload_is_labelled_in_hex() {
    let d = Decoders::default().for_track(&ItemsOwned::RawBytes);
    assert_eq!(labels(&d, &[0xFF, 0x01]), ["FF 01", "2 B"]);
    assert_eq!(labels(&d, &[0, 1, 2, 3, 4, 5]), ["00 01 02 03 04 05", "00 01 02 03 ..", "6 B"]);
    let many: Vec<u8> = (0..20).collect();
    assert_eq!(
        labels(&d, &many).first().map(String::as_str),
        Some("00 01 02 03 04 05 06 07 08 09 0A 0B 0C 0D 0E 0F ..")
    );
    let lines = tooltip(&d, &many);
    assert_eq!(
        lines,
        pairs(&[
            ("bytes", "20"),
            ("0000", "00 01 02 03 04 05 06 07 08 09 0A 0B 0C 0D 0E 0F"),
            ("0010", "10 11 12 13")
        ])
    );
    let big = vec![0xAA; 200];
    let lines = tooltip(&d, &big);
    assert_eq!(lines.last(), Some(&("..".to_owned(), "72 more bytes".to_owned())), "8 lines of 16 shown");
}

#[test]
fn empty_payload_has_no_label() {
    let d = Decoders::default().for_track(&ItemsOwned::RawBytes);
    assert_eq!(labels(&d, &[]), Vec::<String>::new());
    assert_eq!(tooltip(&d, &[]), pairs(&[("bytes", "0")]));
}

#[test]
fn typed_struct_is_shown_by_field_name() {
    let d = with_core_bundle().for_track(&ItemsOwned::ShrinkWrap(core_type("LiveLogMark")));
    assert_eq!(d.kind(), DecoderKind::Fields);
    let v = eventfull_core::LiveLogMark { track: 3, on: true, first_ordinal: 1200 };
    let bytes = v.to_ww_bytes_owned().expect("encodes");
    assert_eq!(
        labels(&d, &bytes),
        [
            "LiveLogMark track=3 on=true first_ordinal=1\u{2009}200",
            "LiveLogMark track=3",
            "LiveLogMark"
        ]
    );
    assert_eq!(tooltip(&d, &bytes), pairs(&[("track", "3"), ("on", "true"), ("first_ordinal", "1\u{2009}200")]));
    assert_eq!(title(&d, &bytes).as_deref(), Some("LiveLogMark"), "titled by its type");
}

#[test]
fn typed_enum_is_shown_by_variant_and_nested_fields() {
    let d = with_core_bundle().for_track(&ItemsOwned::ShrinkWrap(core_type("StoreNote")));
    let v = eventfull_core::StoreNote::OriginMap { map: eventfull_core::TrackId(5), of: eventfull_core::TrackId(9) };
    let bytes = v.to_ww_bytes_owned().expect("encodes");
    let got = labels(&d, &bytes);
    assert_eq!(got.last().map(String::as_str), Some("OriginMap"), "{got:?}");
    assert_eq!(got.len(), 3, "{got:?}");
    let lines = tooltip(&d, &bytes);
    assert_eq!(title(&d, &bytes).as_deref(), Some("StoreNote"), "titled by its type");
    assert_eq!(lines.first(), Some(&("value".to_owned(), "OriginMap".to_owned())), "{lines:?}");
    assert!(lines.iter().any(|(n, _)| n.starts_with("map")), "{lines:?}");
}

#[test]
fn typed_payload_that_does_not_decode_falls_back_to_hex() {
    let d = with_core_bundle().for_track(&ItemsOwned::ShrinkWrap(core_type("LiveLogMark")));
    assert_eq!(labels(&d, &[0xFF]), ["FF", "1 B"]);
}

#[test]
fn type_without_its_bundle_falls_back_to_bytes() {
    let d = Decoders::default().for_track(&ItemsOwned::ShrinkWrap(core_type("LiveLogMark")));
    assert_eq!(d.kind(), DecoderKind::Bytes);
    let unknown = with_core_bundle().for_track(&ItemsOwned::ShrinkWrap(core_type("NoSuchType")));
    assert_eq!(unknown.kind(), DecoderKind::Bytes);
}

#[test]
fn registered_decoder_wins_over_the_fallbacks() {
    struct Fixed;
    impl Decoder for Fixed {
        fn labels(&self, _: &[u8], flags: u32, _: u8, out: &mut Texts) {
            out.list_fmt(format_args!("fixed {flags}"));
        }
        fn category(&self, payload: &[u8], _: u32) -> Option<u8> {
            payload.first().copied()
        }
        fn tooltip(&self, payload: &[u8], _: u32, _: u8, out: &mut Tooltip) {
            out.line("len", format_args!("{}", payload.len()));
        }
    }
    let mut decoders = with_core_bundle();
    let t = core_type("LiveLogMark");
    decoders.register(ItemType::from(&t), Arc::new(Fixed));
    let d = decoders.for_track(&ItemsOwned::ShrinkWrap(t.clone()));
    assert_eq!(d.kind(), DecoderKind::Registered);
    let mut texts = Texts::default();
    d.labels(&[2], 7, &mut texts);
    assert_eq!(texts.list(texts.list_since(0)).collect::<Vec<_>>(), ["fixed 7"]);
    assert_eq!(d.category(&[2], 0), Some(2));
    assert_eq!(tooltip(&d, &[1, 2, 3]), pairs(&[("len", "3")]));
    assert_eq!(decoders.for_type(Some(&ItemType::from(&t))).kind(), DecoderKind::Registered);
}

#[test]
fn registered_decoder_reads_a_type_an_older_bundle_names() {
    struct Fixed;
    impl Decoder for Fixed {
        fn labels(&self, _: &[u8], _: u32, _: u8, out: &mut Texts) {
            out.list_str("fixed");
        }
        fn tooltip(&self, _: &[u8], _: u32, _: u8, _: &mut Tooltip) {}
    }
    let mut decoders = Decoders::default();
    let added = decoders.add_bundle(eventfull_core::SNAPSHOT_BUNDLE).expect("eventfull_core's bundle");
    decoders.register(added.item("LiveLogMark"), Arc::new(Fixed));
    let d = decoders.for_track(&ItemsOwned::ShrinkWrap(older_core_type("LiveLogMark")));
    assert_eq!(d.kind(), DecoderKind::Registered, "the crate and path match, the hash does not");
    assert_eq!(labels(&d, &[]), ["fixed"]);
    let other_crate = TypeRefOwned {
        krate: ww_tape::FullVersionOwned::new("other".into(), older_core_type("").krate.version),
        ..older_core_type("LiveLogMark")
    };
    assert_eq!(
        decoders.for_track(&ItemsOwned::ShrinkWrap(other_crate)).kind(),
        DecoderKind::Bytes,
        "another crate's type"
    );
}

#[test]
fn fields_of_a_core_type_named_by_another_hash_come_from_the_bundle_given() {
    let d = with_core_bundle().for_track(&ItemsOwned::ShrinkWrap(older_core_type("LiveLogMark")));
    assert_eq!(d.kind(), DecoderKind::Fields);
    let v = eventfull_core::LiveLogMark { track: 3, on: true, first_ordinal: 1200 };
    let bytes = v.to_ww_bytes_owned().expect("encodes");
    assert_eq!(
        labels(&d, &bytes).first().map(String::as_str),
        Some("LiveLogMark track=3 on=true first_ordinal=1\u{2009}200")
    );
}

#[test]
fn fields_come_from_the_bundle_the_run_carries_first() {
    let run_bundle = Arc::new(Decoders::decode_bundle(eventfull_core::SNAPSHOT_BUNDLE).expect("eventfull_core's bundle"));
    // no bundle given: only the run's names the type
    let d = Decoders::default().for_track_in(&ItemsOwned::ShrinkWrap(core_type("LiveLogMark")), Some(&run_bundle));
    assert_eq!(d.kind(), DecoderKind::Fields);
    let v = eventfull_core::LiveLogMark { track: 4, on: false, first_ordinal: 7 };
    let bytes = v.to_ww_bytes_owned().expect("encodes");
    assert_eq!(labels(&d, &bytes).get(1).map(String::as_str), Some("LiveLogMark track=4"));
    let without = Decoders::default().for_track(&ItemsOwned::ShrinkWrap(core_type("LiveLogMark")));
    assert_eq!(without.kind(), DecoderKind::Bytes, "nothing defines the type without the run's bundle");
}

#[test]
fn bad_bundle_is_refused() {
    assert!(matches!(Decoders::default().add_bundle(&[1, 2, 3]), Err(DecodeError::Bundle(_))));
}

#[test]
fn decoders_cross_threads() {
    fn send_sync<T: Send + Sync>() {}
    send_sync::<Decoders>();
    send_sync::<TrackDecoder>();
    send_sync::<Tooltip>();
}

#[test]
fn tooltip_groups_lines_by_item() {
    let mut t = Tooltip::default();
    t.line("orphan", format_args!("1"));
    t.item(5);
    t.line("a", format_args!("x"));
    t.item(6);
    t.set_more(3);
    let items: Vec<(u64, usize)> = t.items().map(|i| (i.ordinal(), i.lines().len())).collect();
    assert_eq!(items, [(0, 1), (5, 1), (6, 0)]);
    assert_eq!(t.more(), 3);
    t.clear();
    assert!(t.is_empty());
}

#[test]
fn tooltip_rows_carry_headings_units_and_marks() {
    use crate::card::{Mark, Row};
    let mut t = Tooltip::default();
    t.item(7);
    t.title(format_args!("IDR frame"), Mark::Category(0));
    t.heading("Frame");
    t.row("type", format_args!("IDR")).mark(Mark::Category(0));
    t.row("size", format_args!("12.3")).unit("kB").mark(Mark::Bar { fill_permille: 583 });
    t.heading("Stamps");
    t.line("pts", format_args!("0"));
    t.line("dts", format_args!("none"));
    t.item(8);
    t.line("pts", format_args!("3"));
    let first = t.items().next().expect("item 7");
    assert_eq!(first.title(), Some(("IDR frame", Mark::Category(0))));
    let rows: Vec<Row<'_>> = first.rows().collect();
    let heads: Vec<Option<&str>> = rows.iter().map(|r| r.heading).collect();
    assert_eq!(heads, [Some("Frame"), None, Some("Stamps"), None], "a heading goes on its group's first row");
    assert_eq!(rows.get(1).map(|r| (r.value, r.unit)), Some(("12.3", "kB")));
    let second = t.items().nth(1).expect("item 8");
    assert_eq!(second.title(), None);
    assert_eq!(second.rows().next().and_then(|r| r.heading), None, "a heading ends with its item");
}

/// The names of `rows`.
fn names<'a>(rows: impl IntoIterator<Item = crate::card::Row<'a>>) -> Vec<&'a str> {
    rows.into_iter().map(|r| r.name).collect()
}

/// TL-55: a card takes the title, the key value and three fields; what they say is no field, the rest is left out.
#[test]
fn a_quick_card_says_nothing_twice() {
    use crate::card::{KeyValue, Mark, Tone};
    let mut t = Tooltip::default();
    t.item(7);
    t.title(format_args!("0x123"), Mark::Category(2));
    t.heading("Frame");
    t.row("bus", format_args!("can0")).in_title();
    t.line("id", format_args!("0x123"));
    t.line("speed", format_args!("412.5"));
    t.row("size", format_args!("8")).unit("B").key();
    for name in ["torque", "gear", "flags", "counter"] {
        t.line(name, format_args!("1"));
    }
    let item = t.items().next().expect("an item");
    let card = item.quick();
    assert_eq!((card.title, card.mark), ("0x123", Mark::Category(2)));
    assert_eq!(card.key, Some(KeyValue { value: "8", unit: "B", tone: Tone::Plain }));
    assert_eq!(names(card.fields.into_iter().flatten()), ["speed", "torque", "gear"]);
    assert!(card.fields.iter().flatten().all(|r| r.heading.is_none()), "no groups at a glance");
    assert_eq!(names(item.left_out()), ["flags", "counter"]);
    assert_eq!(item.rows().len(), 8, "every row stays for the card with all fields");
}

/// TL-55: the decoder's main fields come first on the card, the others after them where there is room.
#[test]
fn a_quick_card_has_the_main_fields_first() {
    let mut t = Tooltip::default();
    t.title(format_args!("0x123"), crate::card::Mark::None);
    t.heading("Frame");
    t.line("format", format_args!("standard"));
    t.line("length", format_args!("8"));
    t.heading("Signals");
    t.row("speed", format_args!("412.5")).unit("rpm").main();
    t.row("torque", format_args!("-3.20")).unit("N·m").main();
    let item = t.items().next().expect("an item");
    assert_eq!(names(item.quick().fields.into_iter().flatten()), ["speed", "torque", "format"]);
    assert_eq!(names(item.left_out()), ["length"]);
    assert_eq!(
        names(item.rows()),
        ["format", "length", "speed", "torque"],
        "the card with all fields keeps its groups"
    );
}

/// TL-55: a text takes the fields' place, and an outcome reads in its tone.
#[test]
fn a_quick_card_has_a_text_in_its_fields_place() {
    use crate::card::{Mark, Tone};
    let mut t = Tooltip::default();
    t.title(format_args!("motor"), Mark::None);
    t.row("message", format_args!("Calibration failed")).text();
    t.row("level", format_args!("error")).outcome(Tone::Error);
    t.line("line", format_args!("12"));
    let item = t.items().next().expect("an item");
    let card = item.quick();
    assert_eq!(card.text, Some("Calibration failed"));
    assert_eq!(card.key.map(|k| (k.value, k.tone)), Some(("error", Tone::Error)));
    assert_eq!(card.fields, [None; 3]);
    assert_eq!(names(item.left_out()), ["line"], "the fields go to the card with all of them");
}

/// TL-55: a decoder without a title: the first row gives it, by its value, or by its name where the value has a unit.
#[test]
fn a_quick_card_s_title_falls_back_to_the_first_row() {
    let mut t = Tooltip::default();
    t.item(0);
    t.line("state", format_args!("run"));
    t.line("was", format_args!("run"));
    t.item(1);
    t.row("supply", format_args!("12.84")).unit("mA");
    t.line("raw", format_args!("1052"));
    t.item(2);
    t.row("supply", format_args!("12.84")).unit("mA");
    t.row("size", format_args!("8")).unit("B").key();
    t.item(3);
    let cards: Vec<_> = t.items().map(|i| i.quick()).collect();
    let titles: Vec<_> = cards.iter().map(|c| (c.title, c.key.map(|k| k.value))).collect();
    assert_eq!(titles, [("run", None), ("supply", Some("12.84")), ("supply", Some("8")), ("item", None)]);
    let fields: Vec<_> = cards.iter().map(|c| names(c.fields.into_iter().flatten())).collect();
    assert_eq!(
        fields,
        [vec!["was"], vec!["raw"], vec!["supply"], vec![]],
        "only the row the title came from is gone"
    );
}

#[test]
fn series_looks_come_from_the_host_by_label() {
    let mut decoders = Decoders::default();
    assert_eq!(decoders.series_look("audio.bands"), None, "no looks given");
    let bands = Arc::new(crate::series::SeriesLook { unit: "dB".to_owned(), ..Default::default() });
    let given = Arc::clone(&bands);
    decoders.set_series_looks(Arc::new(move |label: &str| label.starts_with("audio.bands").then(|| Arc::clone(&given))));
    assert_eq!(decoders.series_look("audio.bands[input=voice]"), Some(bands));
    assert_eq!(decoders.series_look("audio.loudness"), None);
}

/// A crate whose item has a field of a generic type, walked from source into a bundle.
fn generic_bundle() -> Vec<u8> {
    let dir = tempfile::tempdir().expect("a scratch directory");
    let manifest = "[package]\nname = \"generic_item\"\nversion = \"0.1.0\"\nedition = \"2024\"\n";
    std::fs::write(dir.path().join("Cargo.toml"), manifest).expect("writes the manifest");
    std::fs::create_dir(dir.path().join("src")).expect("makes src");
    let source = "use ww_api::prelude::*;\n\
        #[derive_shrink_wrap(owned)]\npub struct Wrap<T> { pub value: T }\n\
        #[derive_shrink_wrap(owned)]\npub struct Reading { pub level: Wrap<bool>, pub on: bool }\n";
    std::fs::write(dir.path().join("src/lib.rs"), source).expect("writes the source");
    let bundle = wire_weaver_core::load_crate(dir.path()).expect("walks the crate");
    ww_self::snapshot::encode(&bundle).expect("encodes")
}

/// A `Reading { level: Wrap { value: false }, on: true }` of [generic_bundle], written by the bundle.
fn reading(bundle: &[u8]) -> Vec<u8> {
    use ww_self::{FieldsValueOwned, ValueOwned};
    let b = Decoders::decode_bundle(bundle).expect("the crate's bundle");
    let own = b.ext_crates.first().expect("the crate's own version");
    let idx = ww_self::inline::find_type(&b, own, "Reading").expect("defines Reading");
    let wrap = vec![("value".to_owned(), ValueOwned::Bool(false))];
    let fields = vec![
        ("level".to_owned(), ValueOwned::Struct { fields: FieldsValueOwned::Named(wrap) }),
        ("on".to_owned(), ValueOwned::Bool(true)),
    ];
    let v = ValueOwned::Struct { fields: FieldsValueOwned::Named(fields) };
    let ty = ww_self::TypeOwned::OutOfLine { type_idx: shrink_wrap::UNib32(idx) };
    v.ser_shrink_wrap_dyn(&ty, &b).expect("encodes")
}

#[test]
fn fields_of_a_generic_type_decode() {
    let bytes = generic_bundle();
    let mut d = Decoders::default();
    let added = d.add_bundle(&bytes).expect("the crate's bundle");
    let t = TypeRefOwned {
        bundle: added.hash.to_vec(),
        krate: d.bundles.get(added.hash.as_slice()).and_then(|b| b.ext_crates.first()).expect("taken").clone(),
        path: "Reading".to_owned(),
        wire: Some(ww_tape::WireVersion::new(1, 0)),
    };
    let decoder = d.for_track(&ItemsOwned::ShrinkWrap(t));
    assert_eq!(decoder.kind(), DecoderKind::Fields);
    let got = labels(&decoder, &reading(&bytes));
    assert_eq!(got, ["Reading level={value=false} on=true", "Reading level={value=false}", "Reading"]);
}

/// A crate whose item has float and integer fields, walked from source into a bundle.
fn sensor_bundle() -> Vec<u8> {
    let dir = tempfile::tempdir().expect("a scratch directory");
    let manifest = "[package]\nname = \"sensor_item\"\nversion = \"0.1.0\"\nedition = \"2024\"\n";
    std::fs::write(dir.path().join("Cargo.toml"), manifest).expect("writes the manifest");
    std::fs::create_dir(dir.path().join("src")).expect("makes src");
    let source = "use ww_api::prelude::*;\n\
        #[derive_shrink_wrap(owned)]\npub struct Sensor { pub grip: f32, pub count: u32, pub slip: f64 }\n";
    std::fs::write(dir.path().join("src/lib.rs"), source).expect("writes the source");
    let bundle = wire_weaver_core::load_crate(dir.path()).expect("walks the crate");
    ww_self::snapshot::encode(&bundle).expect("encodes")
}

/// The item of [sensor_bundle], encoded the same way.
#[shrink_wrap::prelude::derive_shrink_wrap(owned)]
struct Sensor {
    grip: f32,
    count: u32,
    slip: f64,
}

/// The fields fallback writes floats to the lane's digits, labels to its digits and tooltips to its readout's;
/// integers stay exact (TL-45).
#[test]
fn fields_write_floats_to_the_lanes_digits() {
    let bytes = sensor_bundle();
    let mut d = Decoders::default();
    let added = d.add_bundle(&bytes).expect("the crate's bundle");
    let t = TypeRefOwned {
        bundle: added.hash.to_vec(),
        krate: d.bundles.get(added.hash.as_slice()).and_then(|b| b.ext_crates.first()).expect("taken").clone(),
        path: "Sensor".to_owned(),
        wire: Some(ww_tape::WireVersion::new(1, 0)),
    };
    let decoder = d.for_track(&ItemsOwned::ShrinkWrap(t));
    assert_eq!((decoder.kind(), decoder.digits()), (DecoderKind::Fields, Digits::DEFAULT));
    let payload = Sensor { grip: 0.561_234_5, count: 1_234_567, slip: -1.234_6e-5 }
        .to_ww_bytes_owned()
        .expect("encodes");
    let first = |d: &TrackDecoder| labels(d, &payload).into_iter().next().expect("a label");
    assert_eq!(first(&decoder), "Sensor grip=0.561 count=1\u{2009}234\u{2009}567 slip=\u{2212}12.3e\u{2212}6");
    assert_eq!(
        tooltip(&decoder, &payload),
        pairs(&[
            ("grip", "0.5612"),
            ("count", "1\u{2009}234\u{2009}567"),
            ("slip", "\u{2212}12.35e\u{2212}6")
        ])
    );
    let six = decoder.clone().with_digits(Digits::new(6).expect("in range"));
    assert_eq!(first(&six), "Sensor grip=0.561234 count=1\u{2009}234\u{2009}567 slip=\u{2212}12.346e\u{2212}6");
    assert_eq!(tooltip(&six, &payload).first(), Some(&("grip".to_owned(), "0.5612345".to_owned())));
}

/// A registered decoder gets the lane's digits in each call, as the fields fallback does: labels its digits, tooltips
/// and packets its readout's (TL-90, TL-45).
#[test]
fn registered_decoders_get_the_lanes_digits() {
    struct Grip;
    impl Decoder for Grip {
        fn labels(&self, _: &[u8], _: u32, digits: u8, out: &mut Texts) {
            out.list_fmt(format_args!("grip {}", float(0.561_234_5, digits)));
        }
        fn tooltip(&self, _: &[u8], _: u32, digits: u8, out: &mut Tooltip) {
            out.line("grip", format_args!("{}", float(0.561_234_5, digits)));
        }
        fn packet(&self, _: &[u8], _: u32, digits: u8, out: &mut Packet) -> bool {
            out.field("grip", format_args!("{}", float(0.561_234_5, digits)), "");
            true
        }
    }
    let ty = ItemType::new("sensors", "Grip");
    let mut decoders = Decoders::default();
    decoders.register(ty.clone(), Arc::new(Grip));
    let packet = |d: &TrackDecoder| {
        let mut p = Packet::default();
        d.packet(&[], 0, &mut p);
        p.fields().next().map(|f| f.value.to_owned())
    };
    let d = decoders.for_type(Some(&ty));
    assert_eq!(labels(&d, &[]), ["grip 0.561"], "3 digits by default");
    assert_eq!(tooltip(&d, &[]), pairs(&[("grip", "0.5612")]), "a tooltip one more");
    assert_eq!(packet(&d).as_deref(), Some("0.5612"), "a packet one more");
    let six = d.with_digits(Digits::new(6).expect("in range"));
    assert_eq!(labels(&six, &[]), ["grip 0.561234"]);
    assert_eq!(tooltip(&six, &[]), pairs(&[("grip", "0.5612345")]));
    assert_eq!(packet(&six).as_deref(), Some("0.5612345"));
}

/// [float] writes significant digits with trailing zeros dropped, a power of ten by thousands past plain decimals.
#[test]
fn float_writes_significant_digits() {
    let f = |x: f64, d: u8| float(x, d).to_string();
    assert_eq!(
        [f(0.561_234, 3), f(1.0, 3), f(-1.234_6e-5, 3), f(1_234_567.0, 3)],
        ["0.561", "1", "\u{2212}12.3e\u{2212}6", "1.23e6"]
    );
    assert_eq!([f(f64::NAN, 3), f(f64::NEG_INFINITY, 3), f(0.0, 2)], ["\u{2013}", "\u{2212}\u{221e}", "0"]);
}

/// A crate whose item has quantity fields, exact_units' `Fixed`, walked from source into a bundle with exact_units'
/// definitions in it as its source has them: exact_units at the commit this workspace's Cargo.lock locks, from cargo's
/// cache as its build has it.
fn quantity_bundle() -> Vec<u8> {
    let lock = include_str!("../../../../../Cargo.lock");
    let source = lock
        .split("[[package]]")
        .find(|p| p.contains("name = \"exact_units\""))
        .and_then(|p| p.lines().find_map(|l| l.strip_prefix("source = \"git+")))
        .expect("the lock names exact_units' commit")
        .trim_end_matches('"');
    let (url, _) = source.split_once('#').expect("a pinned commit");
    let dir = tempfile::tempdir().expect("a scratch directory");
    let manifest = format!(
        "[package]\nname = \"quantity_item\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\n\
         exact_units = {{ git = \"{url}\", default-features = false }}\n\n[workspace]\n"
    );
    std::fs::write(dir.path().join("Cargo.toml"), manifest).expect("writes the manifest");
    let locked = format!(
        "version = 4\n\n[[package]]\nname = \"exact_units\"\nversion = \"0.1.0\"\nsource = \"git+{source}\"\n\n\
         [[package]]\nname = \"quantity_item\"\nversion = \"0.1.0\"\ndependencies = [\"exact_units\"]\n"
    );
    std::fs::write(dir.path().join("Cargo.lock"), locked).expect("writes the lock");
    std::fs::create_dir(dir.path().join("src")).expect("makes src");
    let source = "use ww_api::prelude::*;\nuse exact_units::Fixed;\nuse exact_units::prefix::One;\n\
        use exact_units::prefix::Milli;\nuse exact_units::units::{Acceleration, Ampere, Gram, Meter};\n\
        #[derive_shrink_wrap(owned)]\npub struct Weighing { pub mass: Fixed<Gram, One, f32>, pub push: Fixed<Acceleration, One, f32>, pub ok: bool }\n\
        #[derive_shrink_wrap(owned)]\npub struct ComOffset { pub x: Fixed<Meter, One, f64>, pub y: Fixed<Meter, One, f64>, pub z: Fixed<Meter, One, f64> }\n\
        #[derive_shrink_wrap(owned)]\npub struct Single { pub y: Fixed<Meter, One, f32> }\n\
        #[derive_shrink_wrap(owned)]\npub struct Stepped { pub zero: Fixed<Meter, Milli, i32>, pub whole: Fixed<Meter, Milli, i32>, pub long: Fixed<Meter, Milli, i32> }\n\
        #[derive_shrink_wrap(owned)]\npub struct Supply { pub current: Fixed<Ampere, Milli, u16> }\n";
    std::fs::write(dir.path().join("src/lib.rs"), source).expect("writes the source");
    let (_, walked) = wire_weaver_core::load_crate_with_notes(dir.path()).expect("walks the crate");
    ww_self::snapshot::encode(&walked.definitions).expect("encodes")
}

/// A `Weighing { mass, push, ok: true }` of [quantity_bundle], the quantities as `ww_quantity` reads them from text,
/// written by the bundle.
fn weighing(bundle: &[u8], (mass, push): (&str, &str)) -> Vec<u8> {
    record(bundle, "Weighing", &[("mass", mass), ("push", push)], &[("ok", ww_self::ValueOwned::Bool(true))])
}

/// A `name` of [quantity_bundle]: the quantities `quantities` by field name, then the other fields `rest`.
fn record(bundle: &[u8], name: &str, quantities: &[(&str, &str)], rest: &[(&str, ww_self::ValueOwned)]) -> Vec<u8> {
    use ww_self::{FieldsOwned, FieldsValueOwned, TypeOwned, ValueOwned};
    let b = Decoders::decode_bundle(bundle).expect("the crate's bundle");
    let own = b.ext_crates.first().expect("the crate's own version");
    let idx = ww_self::inline::find_type(&b, own, name).expect("defines the type");
    let ty = TypeOwned::OutOfLine { type_idx: shrink_wrap::UNib32(idx) };
    let Ok(TypeOwned::Struct(s)) = ty.get_in_line(&b) else {
        panic!("a struct")
    };
    let FieldsOwned::Named(defs) = &s.fields else {
        panic!("named fields")
    };
    let field = |name: &str, text: &str| {
        let def = defs.iter().find(|d| d.ident.as_deref() == Some(name)).expect("the field");
        let q = ww_quantity::parse_quantity(text, None).expect("a quantity");
        (name.to_owned(), q.to_value(&def.ty, &b).expect("fits the field"))
    };
    let mut fields: Vec<_> = quantities.iter().map(|(n, t)| field(n, t)).collect();
    fields.extend(rest.iter().map(|(n, v)| ((*n).to_owned(), v.clone())));
    let v = ValueOwned::Struct { fields: FieldsValueOwned::Named(fields) };
    v.ser_shrink_wrap_dyn(&ty, &b).expect("encodes")
}

/// The fields fallback writes a quantity with its unit, in a prefix where its unit and kind take one, to the lane's
/// digits: grams take "m"; a packet's field puts the prefix and unit in the unit column (TL-160).
#[test]
fn fields_write_quantities_with_their_unit() {
    let bytes = quantity_bundle();
    let mut d = Decoders::default();
    let added = d.add_bundle(&bytes).expect("the crate's bundle");
    let t = TypeRefOwned {
        bundle: added.hash.to_vec(),
        krate: d.bundles.get(added.hash.as_slice()).and_then(|b| b.ext_crates.first()).expect("taken").clone(),
        path: "Weighing".to_owned(),
        wire: Some(ww_tape::WireVersion::new(1, 0)),
    };
    let decoder = d.for_track(&ItemsOwned::ShrinkWrap(t));
    assert_eq!(decoder.kind(), DecoderKind::Fields);
    let payload = weighing(&bytes, ("0.01253 g", "9.80665 m/s\u{b2}"));
    let got = labels(&decoder, &payload);
    assert_eq!(
        got.first().map(String::as_str),
        Some("Weighing mass=12.5 mg push=9.81 m/s\u{b2} ok=true"),
        "{got:?}"
    );
    assert_eq!(
        tooltip(&decoder, &payload),
        pairs(&[("mass", "12.53 mg"), ("push", "9.807 m/s\u{b2}"), ("ok", "true")])
    );
    let mut p = Packet::default();
    decoder.packet(&payload, 0, &mut p);
    let fields: Vec<(String, String, String)> = p.fields().map(|f| (f.name.to_owned(), f.value.to_owned(), f.unit.to_owned())).collect();
    assert_eq!(fields.first(), Some(&("mass".to_owned(), "12.53".to_owned(), "mg".to_owned())), "{fields:?}");
}

/// `bundle` as a device's client holds it and a program stores it: its generic types instantiated.
fn prepared(bundle: &[u8]) -> ApiBundleOwned {
    let mut bundle = ww_self::snapshot::decode(bundle).expect("a bundle");
    ww_self::generics::prepare(&mut bundle).expect("its generic types resolve");
    bundle
}

#[test]
fn a_bundle_stored_with_its_generic_types_instantiated_decodes() {
    let bytes = quantity_bundle();
    let payload = weighing(&bytes, ("0.01253 g", "9.80665 m/s\u{b2}"));
    let stored = prepared(&bytes).to_ww_bytes_owned().expect("encodes");
    assert_ne!(stored, bytes, "it holds the instances");
    let got = labels(&quantity_decoder(&stored, "Weighing"), &payload);
    assert_eq!(got, labels(&quantity_decoder(&bytes, "Weighing"), &payload));
    assert_eq!(got.first().map(String::as_str), Some("Weighing mass=12.5 mg push=9.81 m/s\u{b2} ok=true"));
}

/// What an instance says it is made of is checked as every use of a type.
#[test]
fn a_bundle_with_a_wrong_instance_is_refused() {
    use ww_self::{InstanceOfOwned, TypeLocationOwned, TypeOwned};
    let good = prepared(&quantity_bundle());
    let broken = |change: &dyn Fn(&mut InstanceOfOwned)| {
        let mut bundle = good.clone();
        let made = bundle.types.iter_mut().find_map(|kept| match kept {
            TypeLocationOwned::InLine { ty: TypeOwned::Struct(def), .. } => def.instance_of.as_mut(),
            _ => None,
        });
        change(made.expect("an instance"));
        Decoders::decode_bundle(&bundle.to_ww_bytes_owned().expect("encodes"))
    };
    assert!(broken(&|_| {}).is_ok());
    assert!(matches!(broken(&|made| made.type_idx = shrink_wrap::UNib32(9999)), Err(DecodeError::Bundle(_))));
    assert!(matches!(broken(&|made| made.args.clear()), Err(DecodeError::Bundle(_))));
}

/// The decoder of the type `name` of [quantity_bundle].
fn quantity_decoder(bytes: &[u8], name: &str) -> TrackDecoder {
    let mut d = Decoders::default();
    let added = d.add_bundle(bytes).expect("the crate's bundle");
    let t = TypeRefOwned {
        bundle: added.hash.to_vec(),
        krate: d.bundles.get(added.hash.as_slice()).and_then(|b| b.ext_crates.first()).expect("taken").clone(),
        path: name.to_owned(),
        wire: Some(ww_tape::WireVersion::new(1, 0)),
    };
    d.for_track(&ItemsOwned::ShrinkWrap(t))
}

/// A float quantity that is noise beside the record's others of its dimension is about zero in their prefix, a lone one is
/// written as it is; an integer quantity has no digit finer than its step (TL-173).
#[test]
fn fields_write_quantities_to_their_resolution() {
    let bytes = quantity_bundle();
    let offset = record(&bytes, "ComOffset", &[("x", "0.012 m"), ("y", "5.9e-20 m"), ("z", "-0.0345 m")], &[]);
    let d = quantity_decoder(&bytes, "ComOffset");
    assert_eq!(tooltip(&d, &offset), pairs(&[("x", "12.00 mm"), ("y", "\u{2248}0 mm"), ("z", "\u{2212}34.50 mm")]));
    assert_eq!(
        labels(&d, &offset).first().map(String::as_str),
        Some("ComOffset x=12.0 mm y=\u{2248}0 mm z=\u{2212}34.5 mm")
    );
    let mut p = Packet::default();
    d.packet(&offset, 0, &mut p);
    let y = p.fields().nth(1).map(|f| (f.value.to_owned(), f.unit.to_owned()));
    assert_eq!(y, Some(("\u{2248}0".to_owned(), "mm".to_owned())));

    let lone = record(&bytes, "Single", &[("y", "5.9e-20 m")], &[]);
    assert_eq!(
        tooltip(&quantity_decoder(&bytes, "Single"), &lone),
        pairs(&[("y", "59.00 zm")]),
        "nothing to compare with"
    );

    let stepped = record(&bytes, "Stepped", &[("zero", "0 m"), ("whole", "0.012 m"), ("long", "12.345 m")], &[]);
    let d = quantity_decoder(&bytes, "Stepped");
    assert_eq!(tooltip(&d, &stepped), pairs(&[("zero", "0 mm"), ("whole", "12 mm"), ("long", "12.35 m")]));
}

/// A quantity field of an `eventfull_core` item decodes by its fields from the crate's own bundle.
#[test]
#[ignore = "CORE-183: eventfull_core's bundle holds exact_units' Fixed as opaque"]
fn a_core_items_quantities_decode_by_fields() {
    let mut decoders = Decoders::default();
    decoders.add_bundle(eventfull_core::SNAPSHOT_BUNDLE).expect("eventfull_core's bundle");
    let fields = decoders
        .type_fields(&core_type(eventfull_core::BURST_PATH), &|_| None)
        .expect("Burst in the bundle");
    let burst = eventfull_core::Burst {
        peak: exact_units::Fixed::try_new(0.5).expect("fits"),
        rise: exact_units::Fixed::try_new(0.25).expect("fits"),
        energy: exact_units::Fixed::try_new(2.0).expect("fits"),
        centroid: exact_units::Fixed::try_new(100.0).expect("fits"),
        ratio: exact_units::Fixed::try_new(1.0).expect("fits"),
        cut: false,
    };
    let bytes = burst.to_ww_bytes_owned().expect("encodes");
    let mut numbers = Vec::new();
    fields.numbers(&bytes, &mut numbers);
    assert_eq!(numbers.len(), 5, "every quantity: {numbers:?}");
}

/// An item's cells as (name, value, unit), a value written by its kind.
fn cells(d: &TrackDecoder, payload: &[u8]) -> Vec<(String, String, String)> {
    let mut out = Cells::default();
    d.cells(payload, 0, &mut out);
    out.iter()
        .map(|c| {
            let v = match c.value {
                CellValue::Int(x) => format!("int {x}"),
                CellValue::Number(x) => format!("number {x}"),
                CellValue::Flag(b) => format!("flag {b}"),
                CellValue::Text(s) => format!("text {s}"),
            };
            (c.name.to_owned(), v, c.unit.to_owned())
        })
        .collect()
}

/// An item that is a quantity itself, as a stream of currents sends, keeps its unit, and is its own label.
#[test]
fn a_bare_quantity_is_a_cell_and_a_label_in_its_unit() {
    let bundle = Decoders::decode_bundle(&quantity_bundle()).expect("the crate's bundle");
    let own = bundle.ext_crates.first().expect("the crate's own version");
    let supply = ww_self::inline::find_type(&bundle, own, "Supply").expect("defines Supply");
    let Ok((ww_self::TypeOwned::Struct(supply), _)) = bundle.get_ty(supply) else {
        panic!("a struct")
    };
    let ww_self::FieldsOwned::Named(defs) = &supply.fields else {
        panic!("named fields")
    };
    let current = defs.first().expect("one field").ty.clone();
    let payload = ww_quantity::parse_quantity("100 mA", None).expect("a quantity").to_value(&current, &bundle);
    let payload = payload.expect("fits").ser_shrink_wrap_dyn(&current, &bundle).expect("encodes");
    let fields = fields::Fields::new(Arc::new(bundle), current, "Fixed", None);
    let d = TrackDecoder::of(Chosen::Fields(Arc::new(fields)));
    assert_eq!(cells(&d, &payload), [("value".to_owned(), "number 0.1".to_owned(), "A".to_owned())]);
    assert_eq!(labels(&d, &payload), ["100 mA"]);
}

/// The fields fallback gives each top-level field as a cell of its kind; a decoder without cells, its longest label.
#[test]
fn fields_give_their_cells_and_other_decoders_their_label() {
    let d = with_core_bundle().for_track(&ItemsOwned::ShrinkWrap(core_type("LiveLogMark")));
    let v = eventfull_core::LiveLogMark { track: 3, on: true, first_ordinal: 1200 };
    let bytes = v.to_ww_bytes_owned().expect("encodes");
    let c = cells(&d, &bytes);
    let own = |n: &str, v: &str| (n.to_owned(), v.to_owned(), String::new());
    assert_eq!(c, [own("track", "int 3"), own("on", "flag true"), own("first_ordinal", "int 1200")]);
    let raw = Decoders::default().for_track(&ItemsOwned::RawBytes);
    assert_eq!(cells(&raw, b"boot ok"), [own("label", "text boot ok")]);
    assert_eq!(cells(&raw, b""), [], "no label, no cell");
}

/// A burst, whose quantities the core bundle leaves opaque, reads through its own decoder: labels, tooltip, cells.
#[test]
fn a_burst_reads_its_quantities() {
    use exact_units::Fixed;
    let b = eventfull_core::Burst {
        peak: Fixed::try_new(0.5).unwrap_or_default(),
        rise: Fixed::try_new(0.002).unwrap_or_default(),
        energy: Fixed::try_new(0.25).unwrap_or_default(),
        centroid: Fixed::try_new(2500.0).unwrap_or_default(),
        ratio: Fixed::try_new(4.0).unwrap_or_default(),
        cut: true,
    };
    let bytes = b.to_ww_bytes_owned().expect("encodes");
    let d = Decoders::default().for_track(&ItemsOwned::ShrinkWrap(core_type(eventfull_core::BURST_PATH)));
    assert_eq!(d.kind(), DecoderKind::Registered);
    assert_eq!(labels(&d, &bytes), ["peak 0.500 2.50 kHz cut", "0.500"]);
    assert_eq!(title(&d, &bytes).as_deref(), Some("burst, cut"));
    assert_eq!(tooltip(&d, &bytes).get(1), Some(&("rise".to_owned(), "2.000 ms".to_owned())));
    let c = cells(&d, &bytes);
    let names: Vec<_> = c.iter().map(|(n, _, u)| (n.as_str(), u.as_str())).collect();
    assert_eq!(
        names,
        [
            ("peak", ""),
            ("rise", "s"),
            ("energy", "FS²·s"),
            ("centroid", "Hz"),
            ("ratio", ""),
            ("cut", "")
        ]
    );
    assert_eq!(c.last().map(|c| c.1.as_str()), Some("flag true"));
    assert_eq!(labels(&d, &[1]), Vec::<String>::new(), "bytes that do not decode label nothing");
}

/// A crate whose item has an integer past `i64`, a long text and a long list, walked from source into a bundle.
fn wide_bundle() -> Vec<u8> {
    let dir = tempfile::tempdir().expect("a scratch directory");
    let manifest = "[package]\nname = \"wide_item\"\nversion = \"0.1.0\"\nedition = \"2024\"\n";
    std::fs::write(dir.path().join("Cargo.toml"), manifest).expect("writes the manifest");
    std::fs::create_dir(dir.path().join("src")).expect("makes src");
    let source = "use ww_api::prelude::*;\n\
        #[derive_shrink_wrap(owned)]\npub struct Wide { pub id: u64, pub note: String, pub samples: Vec<u16> }\n";
    std::fs::write(dir.path().join("src/lib.rs"), source).expect("writes the source");
    let bundle = wire_weaver_core::load_crate(dir.path()).expect("walks the crate");
    ww_self::snapshot::encode(&bundle).expect("encodes")
}

/// The item of [wide_bundle], encoded the same way.
#[shrink_wrap::prelude::derive_shrink_wrap(owned)]
struct WideOwned {
    id: u64,
    note: String,
    samples: Vec<u16>,
}

/// A cell that rounds or cuts its value keeps it in full: an integer past `i64`, a long text, a long list (AX-42).
#[test]
fn a_cut_or_rounded_cell_keeps_its_value_in_full() {
    let bytes = wide_bundle();
    let mut d = Decoders::default();
    let added = d.add_bundle(&bytes).expect("the crate's bundle");
    let t = TypeRefOwned {
        bundle: added.hash.to_vec(),
        krate: d.bundles.get(added.hash.as_slice()).and_then(|b| b.ext_crates.first()).expect("taken").clone(),
        path: "Wide".to_owned(),
        wire: Some(ww_tape::WireVersion::new(1, 0)),
    };
    let decoder = d.for_track(&ItemsOwned::ShrinkWrap(t));
    let long = "x".repeat(500);
    let payload = WideOwned { id: u64::MAX, note: long.clone(), samples: (0..64).collect() }
        .to_ww_bytes_owned()
        .expect("encodes");
    let mut out = Cells::default();
    decoder.cells(&payload, 0, &mut out);
    let [id, note, samples] = <[_; 3]>::try_from(out.iter().collect::<Vec<_>>()).expect("three cells");
    assert_eq!(id.whole, Some("18446744073709551615"));
    assert_eq!(note.whole, Some(format!("{long:?}").as_str()));
    assert!(matches!(note.value, CellValue::Text(s) if s.len() < 130), "the screen's text stays short");
    let whole = samples.whole.expect("the list in full");
    assert!(whole.ends_with("62, 63]"), "{whole}");
    assert!(!id.cut && !note.cut && !samples.cut);

    let payload = WideOwned { id: 3, note: "y".repeat(WHOLE_CHARS_MAX + 1), samples: vec![1] }
        .to_ww_bytes_owned()
        .expect("encodes");
    out.clear();
    decoder.cells(&payload, 0, &mut out);
    let [id, note, samples] = <[_; 3]>::try_from(out.iter().collect::<Vec<_>>()).expect("three cells");
    assert_eq!((id.whole, samples.whole), (None, None), "nothing to add to a cell that holds its value");
    assert!(note.cut, "past the most characters kept");
}
