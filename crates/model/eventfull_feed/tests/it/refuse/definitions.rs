//! Definitions that a feed does not carry, or not then.

use crate::TakeOne as _;
use std::error::Error;

use eventfull_feed::{News, Place, Receiver, Wrong};
use eventfull_feed_api::{Bad, DefinePartOwned, FrameOwned, Limits, Part};
use exact_units::{Count, Fixed};
use shrink_wrap::prelude::*;
use ww_tape::{
    ClockDefOwned, ClockKey, ClockMapOwned, ClockNum, ClockOrigin, Describe, DescribeError, DescribeOwned, DimensionOwned, FullVersion,
    ItemsOwned, Layout, MapSegment, Ratio64, RelationDefOwned, RelationIndex, RelationValues, SchemaOwned, Slot, TrackDefOwned,
    TrackKindOwned, TrackRepeat, TypeRef, TypeRefOwned, TypedItem, Version,
};

use super::{CLOCK_DEF, EVENTS_DEF, IQ_DEF, RUN, define, defined, end, events, receiver, refused};
use crate::made::{EVENTS, IQ, made, record, track};

/// A receiver of an output, whose tracks are there once they are defined.
pub(super) fn output(limits: Limits) -> Receiver {
    let mut r = Receiver::new(limits);
    assert!(r.begin_output(RUN, &[]).is_empty(), "nothing is held at first");
    r
}

/// The events track with `change` made to its definition.
pub(super) fn changed(change: impl FnOnce(&mut TrackDefOwned)) -> DescribeOwned {
    let mut definition = made().definitions.remove(EVENTS_DEF);
    let DescribeOwned::Track(def) = &mut definition else {
        panic!("the events track")
    };
    change(def);
    definition
}

pub(super) fn clock(number: u32, origin: ClockOrigin) -> DescribeOwned {
    let DescribeOwned::Clock(def) = made().definitions.remove(CLOCK_DEF) else {
        panic!("the clock")
    };
    DescribeOwned::Clock(ClockDefOwned {
        number: ClockNum::new(number),
        key: ClockKey::new(number.into()),
        origin,
        ..def
    })
}

/// The link of epoch clock 2 to clock 1, which it starts `after` ticks into.
fn link(after: i64) -> DescribeOwned {
    let one = Ratio64::new(1, 1).expect("a ratio");
    DescribeOwned::Map(ClockMapOwned {
        from: ClockNum::new(2),
        to: ClockNum::new(1),
        segments: vec![MapSegment::new(0, None, after, one, 0).expect("a segment")],
    })
}

/// The parts of `record`, `size` bytes each.
pub(super) fn parts(record: &[u8], size: usize) -> Vec<FrameOwned> {
    let small = |n: usize| Fixed::new(u32::try_from(n).expect("small"));
    let part = |(i, bytes): (usize, &[u8])| {
        FrameOwned::Define(DefinePartOwned {
            at: small(i * size),
            len: small(record.len()),
            bytes: bytes.to_vec(),
        })
    };
    record.chunks(size).enumerate().map(part).collect()
}

/// The clock with `label`.
fn labelled(label: &str) -> DescribeOwned {
    let mut clock = clock(1, ClockOrigin::Boot);
    if let DescribeOwned::Clock(def) = &mut clock {
        def.label = label.into();
    }
    clock
}

/// The type `path` of the crate `krate`.
pub(super) fn type_ref(krate: &str, path: &str) -> TypeRefOwned {
    let ty = TypeRef {
        bundle: RefVec::Slice { slice: &[1, 2] },
        krate: FullVersion::new(krate, Version::new(0, 1, 0)),
        path,
        wire: None,
    };
    let mut buf = [0; 4096];
    let bytes = ty.to_ww_bytes(&mut buf).expect("it encodes");
    TypeRefOwned::from_ww_bytes_owned(bytes).expect("it reads")
}

/// The events track with items of `ty`.
fn typed(ty: TypeRefOwned) -> DescribeOwned {
    changed(|def| def.items = ItemsOwned::ShrinkWrap(ty))
}

/// The events track with items in the unit `ty`.
fn in_unit(ty: TypeRefOwned) -> DescribeOwned {
    changed(|def| {
        let ItemsOwned::Numbers { unit, .. } = &mut def.items else {
            panic!("numbers")
        };
        *unit = Some(ty);
    })
}

/// A relation called `name`.
fn relation(name: &str) -> RelationDefOwned {
    RelationDefOwned {
        name: name.into(),
        target: None,
        values: RelationValues::Stored,
        monotone: false,
        index: RelationIndex::None,
    }
}

/// Definitions with a text that reads from right to left, and which text it is.
fn misleading() -> Vec<(DescribeOwned, &'static str)> {
    let bad = "a\u{202e}b";
    let dimension = |name: &str, value: &str| DimensionOwned { name: name.into(), value: value.into() };
    vec![
        (labelled(bad), "the label of a clock"),
        (changed(|def| def.label = bad.into()), "the label of the track"),
        (changed(|def| def.dimensions = vec![dimension(bad, "cam")]), "the name of a dimension"),
        (changed(|def| def.dimensions = vec![dimension("input", bad)]), "the value of a dimension"),
        (changed(|def| def.relations = vec![relation(bad)]), "the name of a relation"),
        (typed(type_ref("units", bad)), "the type of the items"),
        (typed(type_ref(bad, "Volt")), "the type of the items"),
        (in_unit(type_ref("units", bad)), "the unit"),
    ]
}

#[test]
fn a_text_of_an_output_that_misleads_is_refused() {
    for (definition, text) in misleading() {
        let mut r = output(Limits::DEFAULT);
        if matches!(definition, DescribeOwned::Track(_)) {
            r.take_one(define(record(&made().definitions[CLOCK_DEF]))).expect("the clock");
        }
        let fault = refused(&mut r, define(record(&definition)));
        assert!(matches!(fault.why, Wrong::Content(_)), "{text}: {fault}");
        let why = fault.source().expect("a cause").to_string();
        assert_eq!(why, format!("{text} has a character that misleads: U+202E"), "the text is named");
        let number = matches!(definition, DescribeOwned::Track(_)).then(|| track(EVENTS));
        assert_eq!(fault.track, number, "{text}: the track is named");
    }
}

/// Definitions with each text `more` bytes over the most it may have, which text it is, and that most.
fn at_the_limit(more: usize) -> Vec<(DescribeOwned, &'static str, usize)> {
    // two bytes each: the limit counts bytes, not characters
    let text = |at_most: usize| format!("{}{}", "ж".repeat(at_most / 2), "a".repeat(more));
    let dimension = |name: &str, value: &str| DimensionOwned { name: name.into(), value: value.into() };
    let api = |krate: &str| ItemsOwned::WireWeaver {
        api: type_ref(krate, "").krate,
        bundle: vec![1, 2],
        path: vec![],
        keys: vec![],
        item: None,
        wire: None,
    };
    vec![
        (labelled(&text(1024)), "the label of a clock", 1024),
        (changed(|def| def.label = text(1024)), "the label of the track", 1024),
        (changed(|def| def.dimensions = vec![dimension(&text(256), "cam")]), "the name of a dimension", 256),
        (
            changed(|def| def.dimensions = vec![dimension("input", &text(1024))]),
            "the value of a dimension",
            1024,
        ),
        (changed(|def| def.relations = vec![relation(&text(64))]), "the name of a relation", 64),
        (typed(type_ref("units", &text(1024))), "the type of the items", 1024),
        (typed(type_ref(&text(256), "Volt")), "the type of the items", 256),
        (changed(|def| def.items = api(&text(256))), "the API of the items", 256),
        (in_unit(type_ref("units", &text(1024))), "the unit", 1024),
    ]
}

#[test]
fn a_text_of_an_output_has_a_most_that_it_may_have() {
    let with_clock = |definition: &DescribeOwned, mut r: Receiver| -> Receiver {
        if matches!(definition, DescribeOwned::Track(_)) {
            r.take_one(define(record(&made().definitions[CLOCK_DEF]))).expect("the clock");
        }
        r
    };
    for (definition, text, at_most) in at_the_limit(0) {
        let mut r = with_clock(&definition, output(Limits::DEFAULT));
        assert!(r.take_one(define(record(&definition))).expect(text).is_some(), "{text} of {at_most} bytes is taken");
    }
    for (definition, text, at_most) in at_the_limit(1) {
        let fault = refused(&mut with_clock(&definition, output(Limits::DEFAULT)), define(record(&definition)));
        assert!(matches!(fault.why, Wrong::Content(_)), "{text}: {fault}");
        let why = fault.source().expect("a cause").to_string();
        let len = at_most + 1;
        assert_eq!(why, format!("{text} has {len} bytes, at most {at_most} are taken"), "the text is named");
    }
    let label = "a".repeat(5000);
    let mut r = defined(Limits::DEFAULT, &[]);
    for definition in [labelled(&label), changed(|def| def.label = label.clone())] {
        assert!(
            r.take_one(define(record(&definition))).expect("a recording may hold any text").is_some(),
            "it is taken"
        );
    }
}

#[test]
fn a_text_of_an_output_in_any_script_is_taken() {
    let mut r = output(Limits::DEFAULT);
    r.take_one(define(record(&labelled("часы 時計")))).expect("a clock");
    let ohms = changed(|def| def.label = "Widerstand (kΩ)".into());
    r.take_one(define(record(&ohms))).expect("a track");
}

#[test]
fn a_text_of_an_input_is_taken_as_it_is() {
    let bad = "a\u{202e}b";
    let mut r = defined(Limits::DEFAULT, &[]);
    for definition in [labelled(bad), changed(|def| def.label = bad.into())] {
        let news = r.take_one(define(record(&definition))).expect("a recording may hold any text");
        assert_eq!(news, Some(News::Define(Box::new(definition))), "unchanged");
    }
}

#[test]
fn definitions_of_the_tape_itself_are_refused() {
    let layout = record(&DescribeOwned::Layout(Layout::UNALIGNED));
    let fault = refused(&mut output(Limits::DEFAULT), define(layout));
    assert!(matches!(&fault.why, Wrong::Definition(e) if matches!(**e, DescribeError::WriterOwned)), "{fault}");
}

#[test]
fn a_value_is_no_definition_of_a_feed() {
    let ty = TypeRef {
        bundle: RefVec::Slice { slice: &[1, 2] },
        krate: FullVersion::new("test", Version::new(0, 1, 0)),
        path: "Settings",
        wire: None,
    };
    let item = Describe::Item(TypedItem { ty, value: RefVec::Slice { slice: &[3] } });
    let mut buf = [0; 256];
    let bytes = item.to_ww_bytes(&mut buf).expect("it encodes").to_vec();
    let fault = refused(&mut output(Limits::DEFAULT), define(bytes));
    assert!(matches!(fault.why, Wrong::Mismatch("the definitions that a feed carries")), "{fault}");
}

#[test]
fn a_definition_that_does_not_read_is_refused() {
    let mut half = record(&made().definitions[EVENTS_DEF]);
    half.truncate(half.len() / 2);
    let fault = refused(&mut output(Limits::DEFAULT), define(half));
    assert!(matches!(fault.why, Wrong::Content(_)), "{fault}");
}

#[test]
fn a_definition_of_a_later_kind_is_refused() {
    let fault = refused(&mut output(Limits::DEFAULT), define(vec![0xff]));
    assert!(matches!(&fault.why, Wrong::Definition(e) if matches!(**e, DescribeError::Unknown)), "{fault}");
}

#[test]
fn tracks_without_numbered_items_are_refused() {
    let state = changed(|def| def.repeat = TrackRepeat::STATE);
    let bytes = changed(|def| (def.kind, def.items) = (TrackKindOwned::Bytes, ItemsOwned::RawBytes));
    for definition in [state, bytes] {
        let mut r = defined(Limits::DEFAULT, &made().definitions[..1]);
        let fault = refused(&mut r, define(record(&definition)));
        assert!(matches!(fault.why, Wrong::Content(_)), "{fault}");
        assert_eq!(fault.track, Some(track(EVENTS)), "the track is named");
    }
}

#[test]
fn a_track_before_its_clock_is_refused() {
    let fault = refused(&mut output(Limits::DEFAULT), define(record(&made().definitions[EVENTS_DEF])));
    let unknown = matches!(&fault.why, Wrong::Definition(e) if matches!(**e, DescribeError::UnknownClock { .. }));
    assert!(unknown, "{fault}");
    assert_eq!(fault.track, Some(track(EVENTS)), "the track is named");
}

#[test]
fn a_track_that_was_not_attached_is_refused() {
    let other = changed(|def| def.number = track(99));
    let fault = refused(&mut receiver(Limits::DEFAULT), define(record(&other)));
    assert!(matches!(fault.why, Wrong::NoTrack), "{fault}");
    assert_eq!(fault.track, Some(track(99)), "the track is named");
}

#[test]
fn an_output_defines_no_more_tracks_than_the_limit() {
    let mut r = output(Limits { tracks: Count::new(1), ..Limits::DEFAULT });
    let definitions = made().definitions;
    r.take_one(define(record(&definitions[CLOCK_DEF]))).expect("the clock");
    r.take_one(define(record(&definitions[EVENTS_DEF]))).expect("the first track");
    let fault = refused(&mut r, define(record(&definitions[IQ_DEF])));
    assert!(matches!(fault.why, Wrong::TooMuch { part: Part::Tracks, at_most: 1 }), "{fault}");
}

#[test]
fn a_definition_longer_than_the_limit_is_refused() {
    let clock = record(&made().definitions[CLOCK_DEF]);
    let len = u32::try_from(clock.len()).expect("small");
    let limits = Limits { definition: Fixed::new(len - 1), ..Limits::DEFAULT };
    let fault = refused(&mut output(limits), define(clock));
    assert!(matches!(fault.why, Wrong::Frame(Bad::TooLarge { part: Part::Definition, .. })), "{fault}");
}

#[test]
fn all_definitions_together_stay_within_their_limit() {
    let clock = record(&made().definitions[CLOCK_DEF]);
    let len = u32::try_from(clock.len()).expect("small");
    let mut r = output(Limits { definitions: Fixed::new(2 * len), ..Limits::DEFAULT });
    r.take_one(define(clock.clone())).expect("the first");
    // the same again takes no memory, but the time to read it
    r.take_one(define(clock.clone())).expect("up to the limit");
    let fault = refused(&mut r, define(clock));
    let too_much = matches!(fault.why, Wrong::TooMuch { part: Part::Definition, at_most } if at_most == u64::from(2 * len));
    assert!(too_much, "{fault}");
}

#[test]
fn the_number_of_definitions_is_bounded() {
    // four for each of the 4096 tracks that an attach may have
    let most = 16_384;
    let mut r = output(Limits::DEFAULT);
    for number in 1..=most {
        r.take_one(define(record(&clock(number, ClockOrigin::Boot)))).expect("within the bound");
    }
    let fault = refused(&mut r, define(record(&clock(most + 1, ClockOrigin::Boot))));
    assert!(matches!(fault.why, Wrong::TooMuch { part: Part::Definition, at_most: 16_384 }), "{fault}");
}

#[test]
fn a_definition_in_parts_is_given_once() {
    let mut r = output(Limits::DEFAULT);
    let clock = &made().definitions[CLOCK_DEF];
    let mut news = Vec::new();
    for part in parts(&record(clock), 3) {
        news.extend(r.take_one(part).expect("a part in its place"));
    }
    assert_eq!(news, [News::Define(Box::new(clock.clone()))], "the clock, once");
}

#[test]
fn a_definition_inside_another_is_refused() {
    let definitions = made().definitions;
    let mut r = output(Limits::DEFAULT);
    r.take_one(parts(&record(&definitions[CLOCK_DEF]), 3).remove(0)).expect("the first part");
    let fault = refused(&mut r, define(record(&definitions[EVENTS_DEF])));
    assert!(matches!(fault.why, Wrong::OutOfPlace { what: Place::Byte, expected: 3, got: 0 }), "{fault}");
}

#[test]
fn a_feed_does_not_finish_inside_a_definition() {
    let mut r = output(Limits::DEFAULT);
    r.take_one(parts(&record(&made().definitions[CLOCK_DEF]), 3).remove(0)).expect("the first part");
    let fault = refused(&mut r, FrameOwned::Finish);
    assert!(matches!(fault.why, Wrong::Mismatch("the definition that had begun")), "{fault}");
}

#[test]
fn the_same_definition_again_is_no_news() {
    let hash = ww_self::signature::api_hash(&[1, 2, 3]).to_vec();
    let bundle = |bytes| DescribeOwned::Bundle { hash: hash.clone(), bytes };
    let track_def = |label: &str| changed(|def| def.label = label.into());
    let mut renamed = clock(1, ClockOrigin::Boot);
    if let DescribeOwned::Clock(def) = &mut renamed {
        def.label = "other".into();
    }
    let other = [
        (made().definitions.remove(CLOCK_DEF), renamed),
        (track_def("events"), track_def("other")),
        (bundle(vec![1, 2, 3]), bundle(vec![1, 2, 4])),
    ];
    for (definition, otherwise) in other {
        let mut r = receiver(Limits::DEFAULT);
        r.take_one(define(record(&definition))).expect("a good definition");
        assert_eq!(r.take_one(define(record(&definition))).expect("the same again"), None, "nothing new");
        let fault = refused(&mut r, define(record(&otherwise)));
        assert!(matches!(fault.why, Wrong::Redefined), "{otherwise:?}: {fault}");
    }
}

#[test]
fn a_bundle_whose_bytes_do_not_have_its_hash_is_refused() {
    let honest: Vec<u8> = (0..40).collect();
    let hash = ww_self::signature::api_hash(&honest).to_vec();
    let bundle = |hash: &[u8], bytes: &[u8]| DescribeOwned::Bundle { hash: hash.to_vec(), bytes: bytes.to_vec() };
    let good = bundle(&hash, &honest);
    let mut bad: Vec<DescribeOwned> = (0..honest.len())
        .map(|i| {
            let mut bytes = honest.clone();
            bytes[i] ^= 1;
            bundle(&hash, &bytes)
        })
        .collect();
    // no hash, a part of it, and more than it
    bad.extend([&[][..], &hash[..4], &[hash.as_slice(), &[0]].concat()].map(|hash| bundle(hash, &honest)));
    let sides: [fn() -> Receiver; 2] = [|| receiver(Limits::DEFAULT), || output(Limits::DEFAULT)];
    for side in sides {
        let news = side().take_one(define(record(&good))).expect("an honest bundle");
        assert_eq!(news, Some(News::Define(Box::new(good.clone()))), "it is given");
        for bad in &bad {
            let mut r = side();
            let fault = refused(&mut r, define(record(bad)));
            assert!(matches!(fault.why, Wrong::Mismatch("the hash the bundle is known by")), "{bad:?}: {fault}");
            assert!(r.definitions().bundle(&hash).is_none(), "{bad:?} is not held");
        }
    }
}

#[test]
fn a_schema_whose_bytes_do_not_have_its_hash_is_refused() {
    // BLAKE3 of the two bytes `{}`
    let hash = [
        0x6e, 0x46, 0xdd, 0x10, 0xde, 0xfc, 0x9b, 0x56, 0xc2, 0x9a, 0x6e, 0xc5, 0x6b, 0x50, 0x8c, 0x21, 0xf5, 0x4c, 0x08, 0x19, 0x21, 0x94,
        0xe4, 0xdf, 0x25, 0xbf, 0x36, 0xf0, 0xc9, 0xc3, 0xc2, 0x79,
    ];
    let schema = |bytes: &[u8]| {
        DescribeOwned::Schema(SchemaOwned {
            hash: hash.to_vec(),
            media_type: "application/schema+json".into(),
            bytes: bytes.to_vec(),
        })
    };
    let sides: [fn() -> Receiver; 2] = [|| receiver(Limits::DEFAULT), || output(Limits::DEFAULT)];
    for side in sides {
        let news = side().take_one(define(record(&schema(b"{}")))).expect("an honest schema");
        assert_eq!(news, Some(News::Define(Box::new(schema(b"{}")))), "it is given");
        let fault = refused(&mut side(), define(record(&schema(b"[]"))));
        assert!(matches!(&fault.why, Wrong::Definition(e) if matches!(**e, DescribeError::Schema)), "{fault}");
    }
}

#[test]
fn a_map_that_comes_again_replaces_the_one_before() {
    let [clock, other] = [1, 2].map(|n| record(&clock(n, ClockOrigin::Boot)));
    let bytes = clock.len() + other.len() + record(&link(0)).len();
    let limits = Limits {
        definitions: Fixed::new(u32::try_from(bytes).expect("small")),
        ..Limits::DEFAULT
    };
    let mut r = output(limits);
    for clock in [clock, other] {
        r.take_one(define(clock)).expect("a clock");
    }
    for b0 in [10, 11, 10] {
        let map = link(b0);
        let news = r.take_one(define(record(&map))).expect("the clocks run apart, and the maps count as one");
        assert_eq!(news, Some(News::Define(Box::new(map.clone()))), "each is news");
        assert_eq!(r.take_one(define(record(&map))).expect("the same again"), None, "nothing new");
        let held = r.definitions().get(&Slot::Map { from: ClockNum::new(2), to: ClockNum::new(1) });
        assert_eq!(held, Some(record(&map).as_slice()), "the last one is held");
    }
}

#[test]
fn a_track_written_twice_is_held_as_one_written_once() {
    // held as it came, it would make every later definition walk all that the track needs
    let twice = changed(|def| def.defined_twice = true);
    let mut r = defined(Limits::DEFAULT, &made().definitions[..1]);
    let news = r.take_one(define(record(&twice))).expect("a good definition");
    assert_eq!(news, Some(News::Define(Box::new(twice.clone()))), "the news keeps the wish");
    let held = r.definitions().get(&Slot::Track { number: track(EVENTS) }).expect("the track is held");
    assert_eq!(held, record(&changed(|_| {})), "what is held does not");
    assert_eq!(r.take_one(define(record(&twice))).expect("the same again"), None, "nothing new");
    let fault = refused(&mut r, define(record(&changed(|_| {}))));
    assert!(matches!(fault.why, Wrong::Redefined), "without the wish it is another: {fault}");
}

#[test]
fn a_clock_of_an_epoch_comes_with_its_link() {
    let mut r = defined(Limits::DEFAULT, &made().definitions[..1]);
    let epoch = clock(2, ClockOrigin::Epoch);
    for definition in [epoch, link(1000)] {
        let news = r.take_one(define(record(&definition))).expect("the clock, then its link");
        assert_eq!(news, Some(News::Define(Box::new(definition))), "each at once");
    }
    assert!(r.definitions().has_clock(ClockNum::new(2)), "the clock is held");
    let on_epoch = changed(|def| def.clock = ClockNum::new(2));
    r.take_one(define(record(&on_epoch))).expect("a track on that clock");
}

#[test]
fn a_clock_of_an_epoch_without_its_link_is_refused() {
    let first = &made().definitions[..1];
    let epoch = define(record(&clock(2, ClockOrigin::Epoch)));
    // another clock, a map that is no link, and a track
    for next in [clock(3, ClockOrigin::Boot), link(0), made().definitions.remove(EVENTS_DEF)] {
        let mut r = defined(Limits::DEFAULT, first);
        r.take_one(epoch.clone()).expect("the clock");
        let fault = refused(&mut r, define(record(&next)));
        let unmapped = matches!(&fault.why, Wrong::Definition(e) if matches!(**e, DescribeError::EpochUnmapped { .. }));
        assert!(unmapped, "{next:?}: {fault}");
    }
    let mut r = defined(Limits::DEFAULT, first);
    r.take_one(epoch.clone()).expect("the clock");
    let fault = refused(&mut r, define(record(&first[0])));
    assert!(matches!(fault.why, Wrong::Mismatch("the link of the clock before it")), "one that is held: {fault}");
    let mut r = output(Limits::DEFAULT);
    r.take_one(define(record(&first[0]))).expect("the first clock");
    r.take_one(epoch).expect("the clock");
    let fault = refused(&mut r, FrameOwned::Finish);
    assert!(matches!(fault.why, Wrong::Mismatch("the link of the clock before it")), "at the end: {fault}");
}

#[test]
fn a_block_before_the_definition_of_its_track_is_refused() {
    let mut r = defined(Limits::DEFAULT, &made().definitions[..1]);
    let fault = refused(&mut r, FrameOwned::Block(events(0, 10)));
    assert!(matches!(fault.why, Wrong::NoTrack), "{fault}");
    assert_eq!(fault.track, Some(track(EVENTS)), "the track is named");
    let fault = refused(&mut output(Limits::DEFAULT), end(IQ, 0));
    assert!(matches!(fault.why, Wrong::NoTrack), "an output has no track before its definition: {fault}");
}
