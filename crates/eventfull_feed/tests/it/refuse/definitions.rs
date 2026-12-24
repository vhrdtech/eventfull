//! Definitions that a feed does not carry, or not then.

use eventfull_feed::{News, Place, Receiver, Wrong};
use eventfull_feed_api::{Bad, DefinePartOwned, FrameOwned, Limits, Part};
use exact_units::{Count, Fixed};
use shrink_wrap::prelude::*;
use ww_tape::{
    ClockDefOwned, ClockKey, ClockMapOwned, ClockNum, ClockOrigin, Describe, DescribeError, DescribeOwned, FullVersion, ItemsOwned, Layout,
    MapSegment, Ratio64, Slot, TrackDefOwned, TrackKindOwned, TrackRepeat, TypeRef, TypedItem, Version,
};

use super::{CLOCK_DEF, EVENTS_DEF, IQ_DEF, RUN, define, defined, end, events, receiver, refused};
use crate::made::{EVENTS, IQ, made, record, track};

/// A receiver of an output, whose tracks are there once they are defined.
fn output(limits: Limits) -> Receiver {
    let mut r = Receiver::new(limits);
    assert!(r.begin_output(RUN).is_empty(), "nothing is held at first");
    r
}

/// The events track with `change` made to its definition.
fn changed(change: impl FnOnce(&mut TrackDefOwned)) -> DescribeOwned {
    let mut definition = made().definitions.remove(EVENTS_DEF);
    let DescribeOwned::Track(def) = &mut definition else {
        panic!("the events track")
    };
    change(def);
    definition
}

fn clock(number: u32, origin: ClockOrigin) -> DescribeOwned {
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
fn parts(record: &[u8], size: usize) -> Vec<FrameOwned> {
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
    r.take(define(record(&definitions[CLOCK_DEF]))).expect("the clock");
    r.take(define(record(&definitions[EVENTS_DEF]))).expect("the first track");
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
    r.take(define(clock.clone())).expect("the first");
    // the same again takes no memory, but the time to read it
    r.take(define(clock.clone())).expect("up to the limit");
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
        r.take(define(record(&clock(number, ClockOrigin::Boot)))).expect("within the bound");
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
        news.extend(r.take(part).expect("a part in its place"));
    }
    assert_eq!(news, [News::Define(Box::new(clock.clone()))], "the clock, once");
}

#[test]
fn a_definition_inside_another_is_refused() {
    let definitions = made().definitions;
    let mut r = output(Limits::DEFAULT);
    r.take(parts(&record(&definitions[CLOCK_DEF]), 3).remove(0)).expect("the first part");
    let fault = refused(&mut r, define(record(&definitions[EVENTS_DEF])));
    assert!(matches!(fault.why, Wrong::OutOfPlace { what: Place::Byte, expected: 3, got: 0 }), "{fault}");
}

#[test]
fn a_feed_does_not_finish_inside_a_definition() {
    let mut r = output(Limits::DEFAULT);
    r.take(parts(&record(&made().definitions[CLOCK_DEF]), 3).remove(0)).expect("the first part");
    let fault = refused(&mut r, FrameOwned::Finish);
    assert!(matches!(fault.why, Wrong::Mismatch("the definition that had begun")), "{fault}");
}

#[test]
fn the_same_definition_again_is_no_news() {
    let bundle = |bytes| DescribeOwned::Bundle { hash: vec![7; 32], bytes };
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
        r.take(define(record(&definition))).expect("a good definition");
        assert_eq!(r.take(define(record(&definition))).expect("the same again"), None, "nothing new");
        let fault = refused(&mut r, define(record(&otherwise)));
        assert!(matches!(fault.why, Wrong::Redefined), "{otherwise:?}: {fault}");
    }
}

#[test]
fn a_track_written_twice_is_held_as_one_written_once() {
    // held as it came, it would make every later definition walk all that the track needs
    let twice = changed(|def| def.defined_twice = true);
    let mut r = defined(Limits::DEFAULT, &made().definitions[..1]);
    let news = r.take(define(record(&twice))).expect("a good definition");
    assert_eq!(news, Some(News::Define(Box::new(twice.clone()))), "the news keeps the wish");
    let held = r.definitions().get(&Slot::Track { number: track(EVENTS) }).expect("the track is held");
    assert_eq!(held, record(&changed(|_| {})), "what is held does not");
    assert_eq!(r.take(define(record(&twice))).expect("the same again"), None, "nothing new");
    let fault = refused(&mut r, define(record(&changed(|_| {}))));
    assert!(matches!(fault.why, Wrong::Redefined), "without the wish it is another: {fault}");
}

#[test]
fn a_clock_of_an_epoch_comes_with_its_link() {
    let mut r = defined(Limits::DEFAULT, &made().definitions[..1]);
    let epoch = clock(2, ClockOrigin::Epoch);
    for definition in [epoch, link(1000)] {
        let news = r.take(define(record(&definition))).expect("the clock, then its link");
        assert_eq!(news, Some(News::Define(Box::new(definition))), "each at once");
    }
    assert!(r.definitions().has_clock(ClockNum::new(2)), "the clock is held");
    let on_epoch = changed(|def| def.clock = ClockNum::new(2));
    r.take(define(record(&on_epoch))).expect("a track on that clock");
}

#[test]
fn a_clock_of_an_epoch_without_its_link_is_refused() {
    let first = &made().definitions[..1];
    let epoch = define(record(&clock(2, ClockOrigin::Epoch)));
    // another clock, a map that is no link, and a track
    for next in [clock(3, ClockOrigin::Boot), link(0), made().definitions.remove(EVENTS_DEF)] {
        let mut r = defined(Limits::DEFAULT, first);
        r.take(epoch.clone()).expect("the clock");
        let fault = refused(&mut r, define(record(&next)));
        let unmapped = matches!(&fault.why, Wrong::Definition(e) if matches!(**e, DescribeError::EpochUnmapped { .. }));
        assert!(unmapped, "{next:?}: {fault}");
    }
    let mut r = defined(Limits::DEFAULT, first);
    r.take(epoch.clone()).expect("the clock");
    let fault = refused(&mut r, define(record(&first[0])));
    assert!(matches!(fault.why, Wrong::Mismatch("the link of the clock before it")), "one that is held: {fault}");
    let mut r = output(Limits::DEFAULT);
    r.take(define(record(&first[0]))).expect("the first clock");
    r.take(epoch).expect("the clock");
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
