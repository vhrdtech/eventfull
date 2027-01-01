//! How a feed begins, ends and goes on after a break.

use crate::TakeOne as _;
use eventfull_feed::{News, Place, Receiver, Wrong};
use eventfull_feed_api::{EndOwned, FrameOwned, Gap, GapCause, HowOwned, Input, Late, Limits, Mark, Next, Position, RunId};
use eventfull_time::{Rate, Tick};
use ww_tape::samples::Scalar;
use ww_tape::{
    ClockDefOwned, ClockKey, ClockMapOwned, ClockNum, DescribeOwned, ElementDesc, EventsDef, ItemNum, ItemsOwned, Magnitude, MapSegment,
    Ratio64, SeriesGrid, TrackDefOwned, TrackKindOwned,
};

use super::definitions::type_ref;
use super::{CLOCK_DEF, EVENTS_DEF, RUN, define, end, events, halves, inputs, receiver, refused, samples};
use crate::made::{EVENTS, IQ, grid_of, made, record, track};

/// Every made definition, again.
fn define_all(r: &mut Receiver) {
    for d in &made().definitions {
        r.take_one(define(record(d))).expect("a definition that is right");
    }
}

/// The same inputs after a break, defined.
fn resume(r: &mut Receiver) -> Vec<Position> {
    let positions = r.begin_inputs(&inputs());
    define_all(r);
    positions
}

fn late(items: u64) -> Late {
    Late { track: track(EVENTS), items }
}

fn mark(until: i64) -> Mark {
    Mark { track: track(EVENTS), until: Tick(until) }
}

/// A receiver of the output `RUN` that has 40 of its events.
fn output() -> Receiver {
    let mut r = Receiver::new(Limits::DEFAULT);
    r.begin_output(RUN, &[]);
    define_all(&mut r);
    r.take_one(FrameOwned::Block(events(0, 40))).expect("a good block");
    r
}

/// The tracks whose run is over, said once.
fn left(r: &mut Receiver) -> Vec<u32> {
    let said = std::iter::from_fn(|| r.restarted());
    said.map(|n| {
        if let News::Restart(track) = n {
            track.get()
        } else {
            panic!("{n:?}")
        }
    })
    .collect()
}

#[test]
fn a_track_that_is_attached_no_more_is_over() {
    let mut r = receiver(Limits::DEFAULT);
    r.begin_inputs(&inputs()[..1]);
    assert_eq!(left(&mut r), [IQ], "the other one goes on");
    // a track without a definition was never news
    r.begin_inputs(&inputs());
    r.begin_inputs(&inputs()[..1]);
    assert_eq!(left(&mut r), [0_u32; 0], "nobody heard of it");
}

#[test]
fn nothing_is_taken_before_a_feed_begins() {
    let clock = define(record(&made().definitions[CLOCK_DEF]));
    let fault = refused(&mut Receiver::new(Limits::DEFAULT), clock);
    assert!(matches!(fault.why, Wrong::Mismatch("a feed that has not begun")), "{fault}");
}

#[test]
fn nothing_is_taken_after_a_fault_until_the_feed_begins_again() {
    let mut r = receiver(Limits::DEFAULT);
    refused(&mut r, FrameOwned::Block(events(3, 10)));
    let fault = refused(&mut r, FrameOwned::Block(events(0, 10)));
    assert!(matches!(fault.why, Wrong::Ended), "{fault}");
    resume(&mut r);
    assert!(r.take_one(FrameOwned::Block(events(0, 10))).expect("a feed that goes on").is_some(), "the items");
}

#[test]
fn a_feed_finishes_after_all_its_tracks() {
    let mut r = receiver(Limits::DEFAULT);
    r.take_one(end(EVENTS, 0)).expect("one end");
    r.take_one(end(IQ, 0)).expect("the other end");
    assert!(!r.is_finished(), "nobody said so yet");
    assert_eq!(r.take_one(FrameOwned::Finish).expect("every track has ended"), None, "no news");
    assert!(r.is_finished(), "it is over");
    let fault = refused(&mut r, FrameOwned::Finish);
    assert!(matches!(fault.why, Wrong::Ended), "{fault}");
}

#[test]
fn a_feed_that_finishes_before_its_tracks_is_refused() {
    let mut r = receiver(Limits::DEFAULT);
    r.take_one(end(EVENTS, 0)).expect("one end");
    let fault = refused(&mut r, FrameOwned::Finish);
    assert_eq!(fault.track, Some(track(IQ)), "the first track without an end");
    assert!(!r.is_finished(), "a fault is no finish");
}

#[test]
fn a_resume_goes_on_at_the_next_whole_item() {
    let mut r = receiver(Limits::DEFAULT);
    r.take_one(FrameOwned::Block(events(0, 40))).expect("a good block");
    let [a, _] = halves(&samples(0, 10, grid_of(0)));
    r.take_one(FrameOwned::Block(a)).expect("the first half");
    let at = |n, item| Position {
        track: track(n),
        run: RUN,
        next_item: ItemNum::new(item),
        known_to: None,
    };
    assert_eq!(resume(&mut r), [at(EVENTS, 40), at(IQ, 0)], "the half block does not count");
    let whole = r.take_one(FrameOwned::Block(samples(0, 10, grid_of(0)))).expect("the block from its start");
    assert!(whole.is_some(), "the half before the break is gone");
}

/// The inputs, the events from item `first` on.
fn from_item(first: u64) -> [Input; 2] {
    let [events, iq] = inputs();
    [Input { first_item: ItemNum::new(first), ..events }, iq]
}

#[test]
fn a_track_without_items_starts_where_a_later_attach_says() {
    let at = |n, item| Position {
        track: track(n),
        run: RUN,
        next_item: ItemNum::new(item),
        known_to: None,
    };
    let mut r = receiver(Limits::DEFAULT);
    // a mark is no item, and holds on
    r.take_one(FrameOwned::Mark(mark(0))).expect("a mark");
    assert_eq!(r.begin_inputs(&from_item(7)), [at(IQ, 0)], "no position before the first item");
    // the number may change until an item comes
    assert_eq!(r.begin_inputs(&from_item(9)), [at(IQ, 0)], "still no item");
    assert_eq!(left(&mut r), [0_u32; 0], "it is the same track");
    define_all(&mut r);
    assert_eq!(r.take_one(FrameOwned::Mark(mark(0))).expect("the mark again"), None, "no news");
    r.take_one(FrameOwned::Block(events(9, 10))).expect("the first items");
    assert_eq!(r.begin_inputs(&from_item(9)), [at(EVENTS, 19), at(IQ, 0)], "it goes on after them");
    assert_eq!(r.begin_inputs(&from_item(30)), [at(EVENTS, 19), at(IQ, 0)], "a track with items stays where it is");
}

#[test]
fn a_track_that_starts_later_is_defined_as_before() {
    let mut r = receiver(Limits::DEFAULT);
    r.begin_inputs(&from_item(7));
    let [clock, events] = otherwise(|_, t| t.label = "other".into());
    r.take_one(define(record(&clock))).expect("the clock");
    let fault = refused(&mut r, define(record(&events)));
    assert!(matches!(fault.why, Wrong::Redefined), "{fault}");
}

#[test]
fn a_gap_or_an_end_holds_a_track_where_it_is() {
    let gap = Gap {
        track: track(EVENTS),
        first_item: ItemNum::ZERO,
        items: 3,
        cause: GapCause::Removed,
    };
    for (frame, next) in [(FrameOwned::Gap(gap), 3), (end(EVENTS, 0), 0)] {
        let mut r = receiver(Limits::DEFAULT);
        r.take_one(frame).expect("a good frame");
        let position = r.begin_inputs(&from_item(7)).first().map(|p| (p.track, p.next_item.get()));
        assert_eq!(position, Some((track(EVENTS), next)), "it is named where it was");
    }
}

#[test]
fn a_resume_keeps_the_times() {
    let mut r = receiver(Limits::DEFAULT);
    r.take_one(FrameOwned::Block(events(0, 40))).expect("a good block");
    resume(&mut r);
    let fault = refused(&mut r, FrameOwned::Block(events(40, 10)));
    assert!(matches!(fault.why, Wrong::Order), "before the last item: {fault}");
    let mut r = receiver(Limits::DEFAULT);
    r.take_one(FrameOwned::Mark(mark(1))).expect("a mark");
    resume(&mut r);
    let fault = refused(&mut r, FrameOwned::Block(events(0, 10)));
    assert!(matches!(fault.why, Wrong::Order), "before the mark: {fault}");
    let mut r = receiver(Limits::DEFAULT);
    r.take_one(FrameOwned::Block(samples(0, 10, grid_of(0)))).expect("a good block");
    resume(&mut r);
    let close = samples(10, 10, SeriesGrid::start(10, 75, Magnitude::ONE));
    let fault = refused(&mut r, FrameOwned::Block(close));
    assert!(matches!(fault.why, Wrong::Grid(_)), "another grid without a gap: {fault}");
}

#[test]
fn an_end_is_news_once_over_a_resume() {
    let ended = || {
        let mut r = receiver(Limits::DEFAULT);
        assert!(matches!(r.take_one(end(EVENTS, 0)), Ok(Some(News::End(_)))), "the first time");
        resume(&mut r);
        r
    };
    let mut r = ended();
    r.take_one(end(IQ, 0)).expect("the other end");
    let fault = refused(&mut r, FrameOwned::Finish);
    assert_eq!(fault.track, Some(track(EVENTS)), "the end is still to be said again");
    let mut r = ended();
    assert_eq!(r.take_one(FrameOwned::Mark(mark(5))).expect("a mark"), None, "no news after the end");
    assert_eq!(r.take_one(FrameOwned::Late(late(5))).expect("a count"), None, "no news after the end");
    assert_eq!(r.take_one(end(EVENTS, 0)).expect("the end again"), None, "no news the second time");
    r.take_one(end(IQ, 0)).expect("the other end");
    r.take_one(FrameOwned::Finish).expect("every end came in this attach");
    let fault = refused(&mut ended(), FrameOwned::Block(events(0, 10)));
    assert!(matches!(fault.why, Wrong::Ended), "no items after the end: {fault}");
    let gap = Gap {
        track: track(EVENTS),
        first_item: ItemNum::ZERO,
        items: 1,
        cause: GapCause::Removed,
    };
    let fault = refused(&mut ended(), FrameOwned::Gap(gap));
    assert!(matches!(fault.why, Wrong::Ended), "no gap after the end: {fault}");
}

/// The end of the events after `items`, failed for `why`.
fn failed(items: u64, why: &str) -> EndOwned {
    EndOwned {
        track: track(EVENTS),
        items: ItemNum::new(items),
        how: HowOwned::Failed(why.into()),
    }
}

#[test]
fn the_reason_of_an_output_is_fit_to_be_shown() {
    let said = failed(40, " no\r\n\tdisk\u{202e} left\u{200b}\n");
    let news = output().take_one(FrameOwned::End(said)).expect("an end");
    assert_eq!(news, Some(News::End(failed(40, "no disk left"))), "one line, nothing that misleads");
}

#[test]
fn the_reason_of_an_input_is_given_as_it_is() {
    let said = failed(0, " no\ndisk\u{202e}");
    let news = receiver(Limits::DEFAULT).take_one(FrameOwned::End(said.clone())).expect("an end");
    assert_eq!(news, Some(News::End(said)), "unchanged");
}

/// The clock and the events track, with `change` made to them.
fn otherwise(change: impl FnOnce(&mut ClockDefOwned, &mut TrackDefOwned)) -> [DescribeOwned; 2] {
    let mut definitions = made().definitions;
    let (DescribeOwned::Track(mut def), DescribeOwned::Clock(mut clock)) = (definitions.remove(EVENTS_DEF), definitions.remove(CLOCK_DEF))
    else {
        panic!("a clock and the events track")
    };
    change(&mut clock, &mut def);
    [DescribeOwned::Clock(clock), DescribeOwned::Track(def)]
}

/// A clock of 1 MHz, whose resolution is a tick.
fn slower(clock: &mut ClockDefOwned) {
    clock.rate = Rate::new(Magnitude::pow10(6));
    clock.resolution = exact_units::MagnitudeOf::new(Magnitude::pow10(-6));
}

#[test]
fn a_track_is_the_same_after_a_resume() {
    let numbers = |scalar, unit| ItemsOwned::Numbers { element: ElementDesc::of_scalar(scalar, 1), unit };
    let others = [
        ("the kind", otherwise(|_, t| t.kind = TrackKindOwned::Events(EventsDef::INSTANTS))),
        ("the item type", otherwise(|_, t| t.items = numbers(Scalar::I8, None))),
        ("the unit", otherwise(|_, t| t.items = numbers(Scalar::U8, Some(type_ref("units", "Volt"))))),
        ("the label", otherwise(|_, t| t.label = "other".into())),
        ("the wish to be written twice", otherwise(|_, t| t.defined_twice = true)),
        (
            "the number of the clock",
            otherwise(|c, t| (c.number, t.clock) = (ClockNum::new(2), ClockNum::new(2))),
        ),
        ("the key of the clock", otherwise(|c, _| c.key = ClockKey::new(2))),
        ("the rate of the clock", otherwise(|c, _| slower(c))),
    ];
    for (what, [clock, events]) in others {
        // the second resume shows that the first one kept what it compares with
        for resumes in [1, 2] {
            let mut r = receiver(Limits::DEFAULT);
            for _ in 1..resumes {
                resume(&mut r);
            }
            r.begin_inputs(&inputs());
            r.take_one(define(record(&clock))).expect("a clock alone says nothing of a track");
            let fault = refused(&mut r, define(record(&events)));
            assert!(matches!(fault.why, Wrong::Redefined), "{what}, resume {resumes}: {fault}");
            assert_eq!(fault.track, Some(track(EVENTS)), "{what}: the track is named");
        }
    }
}

#[test]
fn a_track_of_an_output_is_the_same_after_a_resume() {
    let [clock, events] = otherwise(|c, _| slower(c));
    let mut r = output();
    r.begin_output(RUN, &[]);
    r.take_one(define(record(&clock))).expect("a clock alone says nothing of a track");
    let fault = refused(&mut r, define(record(&events)));
    assert!(matches!(fault.why, Wrong::Redefined), "{fault}");
    // another run may define it otherwise
    let mut r = output();
    r.begin_output(RunId { nonce: 2, ..RUN }, &[]);
    for definition in [clock, events] {
        assert!(r.take_one(define(record(&definition))).expect("a new run").is_some(), "it is news");
    }
}

#[test]
fn the_maps_of_a_clock_may_grow_over_a_resume() {
    let [clock, events] = otherwise(|_, _| ());
    let [other, _] = otherwise(|c, _| (c.number, c.key) = (ClockNum::new(2), ClockKey::new(2)));
    let one = Ratio64::new(1, 1).expect("a ratio");
    let mut r = receiver(Limits::DEFAULT);
    for after in [10, 11] {
        r.begin_inputs(&inputs());
        let map = DescribeOwned::Map(ClockMapOwned {
            from: ClockNum::new(1),
            to: ClockNum::new(2),
            segments: vec![MapSegment::new(0, None, after, one, 0).expect("a segment")],
        });
        for definition in [&clock, &other, &map, &events] {
            r.take_one(define(record(definition))).expect("the track is what it was");
        }
    }
}

#[test]
fn a_resume_waits_for_the_definitions_again() {
    let mut r = receiver(Limits::DEFAULT);
    r.begin_inputs(&inputs());
    let fault = refused(&mut r, FrameOwned::Block(events(0, 10)));
    assert!(matches!(fault.why, Wrong::NoTrack), "{fault}");
}

#[test]
fn another_run_of_an_input_starts_from_its_beginning() {
    let mut r = receiver(Limits::DEFAULT);
    r.take_one(FrameOwned::Block(events(0, 40))).expect("a good block");
    r.take_one(FrameOwned::Late(late(3))).expect("a count");
    let other = inputs().map(|i| Input { run: RunId { nonce: 2, ..RUN }, ..i });
    assert!(r.begin_inputs(&other).is_empty(), "nothing is held of it");
    assert_eq!(left(&mut r), [EVENTS, IQ], "the runs of before are over");
    define_all(&mut r);
    assert!(r.take_one(FrameOwned::Block(events(0, 40))).expect("its first items").is_some(), "the items");
    assert_eq!(r.take_one(FrameOwned::Late(late(1))).expect("its count"), Some(News::Late(late(1))), "counted anew");
}

#[test]
fn an_output_goes_on_in_the_same_run_only() {
    let mut r = output();
    let at = |n, item| Next { track: track(n), item: ItemNum::new(item), known_to: None };
    assert_eq!(r.begin_output(RUN, &[]), [at(EVENTS, 40), at(IQ, 0)], "the same run goes on");
    assert_eq!(left(&mut r), [0_u32; 0], "no run is over");
    assert!(r.begin_output(RunId { nonce: 2, ..RUN }, &[]).is_empty(), "another run has no position");
    assert_eq!(left(&mut r), [EVENTS, IQ], "the run of before is over");
    define_all(&mut r);
    assert!(r.take_one(FrameOwned::Block(events(0, 40))).expect("its first items").is_some(), "the items");
}

#[test]
fn an_output_does_not_finish_without_a_track_it_had() {
    let mut r = output();
    r.begin_output(RUN, &[]);
    let fault = refused(&mut r, FrameOwned::Finish);
    assert_eq!(
        (fault.track, fault.item),
        (Some(track(EVENTS)), Some(ItemNum::new(40))),
        "the track and where it is"
    );
}

#[test]
fn a_late_count_that_goes_back_is_refused() {
    let mut r = receiver(Limits::DEFAULT);
    assert_eq!(r.take_one(FrameOwned::Late(late(3))).expect("a count"), Some(News::Late(late(3))), "it grew");
    assert_eq!(r.take_one(FrameOwned::Late(late(3))).expect("the same count"), None, "nothing new");
    let fault = refused(&mut r, FrameOwned::Late(late(2)));
    let back = matches!(fault.why, Wrong::OutOfPlace { what: Place::Late, expected: 3, got: 2 });
    assert!(back, "{fault}");
}

#[test]
fn a_late_count_of_a_track_not_defined_is_refused() {
    let other = Late { track: track(99), items: 1 };
    let fault = refused(&mut receiver(Limits::DEFAULT), FrameOwned::Late(other));
    assert!(matches!(fault.why, Wrong::NoTrack), "never attached: {fault}");
    let mut r = Receiver::new(Limits::DEFAULT);
    r.begin_inputs(&inputs());
    let fault = refused(&mut r, FrameOwned::Late(late(1)));
    assert!(matches!(fault.why, Wrong::NoTrack), "not defined yet: {fault}");
}

/// Numbers by a seed (splitmix64).
struct Numbers(u64);

impl Numbers {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) % n
    }
}

/// Late counts, marks and breaks by `seed` against what they must give; how often one was news and how often refused.
fn late_and_marks(seed: u64) -> (u32, u32) {
    let mut numbers = Numbers(seed);
    let mut r = receiver(Limits::DEFAULT);
    // the last said in this attach, and the most given over all of them
    let (mut late_said, mut late_given) = (0, 0);
    let (mut mark_said, mut mark_given) = (None, None);
    let (mut news, mut faults) = (0, 0);
    for step in 0..200 {
        let at = format!("seed {seed}, step {step}");
        let begin_again = match numbers.below(20) {
            0 => true,
            1..=10 => {
                let items = (late_said + numbers.below(40)).saturating_sub(1);
                let got = r.take_one(FrameOwned::Late(late(items)));
                if items < late_said {
                    let fault = got.expect_err(&at);
                    assert!(matches!(fault.why, Wrong::OutOfPlace { what: Place::Late, .. }), "{at}: {fault}");
                    faults += 1;
                } else {
                    let grew = items > late_given;
                    assert_eq!(got.expect(&at), grew.then(|| News::Late(late(items))), "{at}: news only when it grew");
                    news += u32::from(grew);
                    late_said = items;
                    late_given = late_given.max(items);
                }
                items < late_said
            }
            _ => {
                let step = i64::try_from(numbers.below(40)).expect("small");
                let until = mark_said.unwrap_or(-100) + step - 1;
                let got = r.take_one(FrameOwned::Mark(mark(until)));
                let back = mark_said.is_some_and(|m| until < m);
                if back {
                    let fault = got.expect_err(&at);
                    assert!(matches!(fault.why, Wrong::Order), "{at}: {fault}");
                    faults += 1;
                } else {
                    let grew = mark_given.is_none_or(|m| until > m);
                    assert_eq!(got.expect(&at), grew.then(|| News::Mark(mark(until))), "{at}: news only when it moved");
                    news += u32::from(grew);
                    mark_said = Some(until);
                    mark_given = mark_given.max(Some(until));
                }
                back
            }
        };
        if begin_again {
            resume(&mut r);
            (late_said, mark_said) = (0, None);
        }
    }
    (news, faults)
}

#[test]
fn late_counts_and_marks_only_grow_over_any_breaks() {
    let (mut news, mut faults) = (0, 0);
    for seed in 0..100 {
        let (n, f) = late_and_marks(seed);
        news += n;
        faults += f;
    }
    assert!(news > 100, "{news} times news: too few to show anything");
    assert!(faults > 100, "{faults} refused: too few to show anything");
}
