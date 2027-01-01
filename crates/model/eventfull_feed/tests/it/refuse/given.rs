//! What a feed may define over all its attaches.

use crate::TakeOne as _;
use std::error::Error;

use eventfull_feed::{Fault, News, Receiver, Wrong};
use eventfull_feed_api::{Input, Limits, Part, RunId};
use exact_units::Fixed;
use ww_tape::{ClockMapOwned, ClockNum, ClockOrigin, DescribeOwned, MapSegment, Ratio64, Slot};

use super::definitions::{clock, output, parts};
use super::{RUN, define, inputs, receiver, refused};
use crate::made::record;

/// The most bytes of maps that take the place of another, for each run.
const REPLACED_MAX: usize = 16 << 20;
/// What a frame of these tests carries: within the default limit of 64 KiB.
const PART: usize = 60_000;
const OTHER: RunId = RunId { nonce: 2, ..RUN };

/// A map from clock 2 to clock 1 of `segments` segments, `ahead` ticks ahead.
fn map(segments: i64, ahead: i64) -> DescribeOwned {
    let one = Ratio64::new(1, 1).expect("a ratio");
    let segment = |i| MapSegment::new(i * 10, Some(i * 10 + 10), i * 10 + ahead, one, 0).expect("a segment");
    DescribeOwned::Map(ClockMapOwned {
        from: ClockNum::new(2),
        to: ClockNum::new(1),
        segments: (0..segments).map(segment).collect(),
    })
}

/// Takes `definition`, in parts where it is long.
fn tell(r: &mut Receiver, definition: &DescribeOwned) -> Result<Option<News>, Fault> {
    let mut news = None;
    for part in parts(&record(definition), PART) {
        news = r.take_one(part)?;
    }
    Ok(news)
}

/// Takes clocks 1 and 2.
fn clocks(r: &mut Receiver) {
    for n in [1, 2] {
        tell(r, &clock(n, ClockOrigin::Boot)).expect("a clock");
    }
}

/// Takes maps of `segments` segments, each other than the one before, from the one `from` ticks ahead on. Stops at a fault or
/// once `at_most` bytes of them were taken: these bytes, how far ahead the next one is, and the fault.
fn changes(r: &mut Receiver, segments: i64, from: i64, at_most: usize) -> (usize, i64, Option<Fault>) {
    let mut bytes = 0;
    for ahead in from.. {
        let map = map(segments, ahead);
        if bytes >= at_most {
            return (bytes, ahead, None);
        }
        match tell(r, &map) {
            Ok(news) => assert!(news.is_some(), "another map is news"),
            Err(fault) => return (bytes, ahead, Some(fault)),
        }
        bytes += record(&map).len();
        assert_eq!(r.definitions().len(), 3, "two clocks and one map are held");
    }
    unreachable!("maps without end")
}

/// Asserts that `fault`, at the change `ahead` of maps of `segments` segments, came after `bytes` and not later than it must.
fn assert_at_the_limit(fault: Option<Fault>, bytes: usize, (segments, ahead): (i64, i64), at_most: usize) {
    let fault = fault.expect("an end to the changes");
    assert!(matches!(fault.why, Wrong::Content(_)), "{fault}");
    let why = fault.source().expect("a cause").to_string();
    let said = format!("the map from clock 2 to clock 1 changes again: more than {at_most} bytes of maps took the place of another");
    assert_eq!(why, said, "the clocks are named");
    let next = record(&map(segments, ahead)).len();
    assert!(bytes <= at_most && bytes + next > at_most, "{bytes} bytes were taken, {next} more were refused");
}

#[test]
fn maps_that_replace_others_have_a_limit() {
    // many small ones and few large ones
    for segments in [100, 20_000] {
        let mut r = output(Limits::DEFAULT);
        clocks(&mut r);
        tell(&mut r, &map(segments, 1)).expect("the first map takes no place");
        let (bytes, ahead, fault) = changes(&mut r, segments, 2, usize::MAX);
        assert_at_the_limit(fault, bytes, (segments, ahead), REPLACED_MAX);
        let held = r.definitions().get(&Slot::Map { from: ClockNum::new(2), to: ClockNum::new(1) });
        assert_eq!(held.map(<[u8]>::len), Some(record(&map(segments, ahead - 1)).len()), "the last one taken is held");
    }
}

#[test]
fn a_resume_does_not_start_the_count_of_maps_anew() {
    let segments = 1000;
    let mut r = output(Limits::DEFAULT);
    clocks(&mut r);
    tell(&mut r, &map(segments, 1)).expect("the first map");
    let (mut bytes, mut ahead) = (0, 2);
    let fault = loop {
        let (more, next, fault) = changes(&mut r, segments, ahead, 5 << 20);
        (bytes, ahead) = (bytes + more, next);
        if fault.is_some() {
            break fault;
        }
        r.begin_output(RUN, &[]);
        clocks(&mut r);
        // the map of before the break again: it takes no other's place
        tell(&mut r, &map(segments, ahead - 1)).expect("an equal map");
    };
    assert_at_the_limit(fault, bytes, (segments, ahead), REPLACED_MAX);
    // the one refused was not kept as if it had come
    r.begin_output(RUN, &[]);
    clocks(&mut r);
    tell(&mut r, &map(segments, ahead)).expect_err("the limit holds in the next attach too");
    r.begin_output(OTHER, &[]);
    clocks(&mut r);
    tell(&mut r, &map(segments, ahead)).expect("the first map of a new run");
    let (bytes, _, fault) = changes(&mut r, segments, ahead + 1, 5 << 20);
    assert!(bytes >= 5 << 20 && fault.is_none(), "a new run counts anew: {fault:?}");
}

#[test]
fn a_map_that_differs_after_a_resume_takes_the_place_of_the_one_before() {
    // one change in each attach
    let segments = 20_000;
    let mut r = output(Limits::DEFAULT);
    let mut bytes = 0;
    for ahead in 1..1000 {
        r.begin_output(RUN, &[]);
        clocks(&mut r);
        let map = map(segments, ahead);
        if let Err(fault) = tell(&mut r, &map) {
            assert_at_the_limit(Some(fault), bytes, (segments, ahead), REPLACED_MAX);
            return;
        }
        if ahead > 1 {
            bytes += record(&map).len();
        }
    }
    panic!("{bytes} bytes of maps, one for each attach");
}

#[test]
fn an_equal_map_costs_nothing() {
    let mut r = output(Limits::DEFAULT);
    clocks(&mut r);
    let map = map(20_000, 1);
    tell(&mut r, &map).expect("the first map");
    let times = 2 * REPLACED_MAX / record(&map).len();
    for _ in 0..times {
        assert_eq!(tell(&mut r, &map).expect("the same again"), None, "nothing new");
    }
}

#[test]
fn the_maps_of_inputs_have_a_limit_for_each_run() {
    let segments = 1000;
    let mut r = receiver(Limits::DEFAULT);
    let [events, iq] = inputs();
    let two = [events, Input { run: OTHER, ..iq }];
    r.begin_inputs(&two);
    clocks(&mut r);
    tell(&mut r, &map(segments, 1)).expect("the first map");
    let (before, ahead, fault) = changes(&mut r, segments, 2, REPLACED_MAX);
    assert!(fault.is_none(), "one run may replace as much: {fault:?}");
    r.begin_inputs(&two);
    clocks(&mut r);
    tell(&mut r, &map(segments, 1)).expect("the first map of an attach");
    let (after, ahead, fault) = changes(&mut r, segments, ahead, usize::MAX);
    assert_at_the_limit(fault, before + after, (segments, ahead), 2 * REPLACED_MAX);
    // a run that was not there before
    r.begin_inputs(&[events, Input { run: RunId { nonce: 3, ..RUN }, ..iq }]);
    clocks(&mut r);
    tell(&mut r, &map(segments, 1)).expect("the first map");
    let (_, _, fault) = changes(&mut r, segments, 2, REPLACED_MAX);
    assert!(fault.is_none(), "it counts anew: {fault:?}");
}

#[test]
fn a_run_defines_no_more_over_all_its_attaches_than_in_one() {
    let clock = |n| clock(n, ClockOrigin::Boot);
    let bytes: usize = (1..=3).map(|n| record(&clock(n)).len()).sum();
    let limits = Limits {
        definitions: Fixed::new(u32::try_from(bytes).expect("small")),
        ..Limits::DEFAULT
    };
    let mut r = output(limits);
    for n in 1..=3 {
        r.begin_output(RUN, &[]);
        tell(&mut r, &clock(n)).expect("another clock in each attach");
    }
    r.begin_output(RUN, &[]);
    for n in 1..=3 {
        tell(&mut r, &clock(n)).expect("those that came before cost nothing");
    }
    // refused in each attach, not only in the first
    for _ in 0..2 {
        r.begin_output(RUN, &[]);
        let fault = refused(&mut r, define(record(&clock(4))));
        let too_much =
            matches!(fault.why, Wrong::TooMuch { part: Part::Definition, at_most } if at_most == u64::from(limits.definitions.get()));
        assert!(too_much, "{fault}");
    }
    r.begin_output(OTHER, &[]);
    tell(&mut r, &clock(4)).expect("a new run");
}

#[test]
fn the_number_of_definitions_is_bounded_over_all_attaches() {
    // as many as one attach may have
    let most = 16_384;
    let mut r = output(Limits::DEFAULT);
    for number in 1..=most {
        tell(&mut r, &clock(number, ClockOrigin::Boot)).expect("within the bound");
    }
    r.begin_output(RUN, &[]);
    let fault = refused(&mut r, define(record(&clock(most + 1, ClockOrigin::Boot))));
    assert!(matches!(fault.why, Wrong::TooMuch { part: Part::Definition, at_most: 16_384 }), "{fault}");
    r.begin_output(RUN, &[]);
    tell(&mut r, &clock(most, ClockOrigin::Boot)).expect("one that came before");
}
