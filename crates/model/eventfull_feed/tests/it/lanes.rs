//! Where a track may begin, go on and start again, up to the receiver on the other side (FEED-7).

use std::task::{Context, Poll, Waker};
use std::time::Duration;

use eventfull_feed::{
    Begin, EventRef, FeedReader, FeedWriter, LinkOptions, MemoryEnd, MemoryLink, Misuse, News, ReadItems as _, Receiver, WriteError,
    WriteItems as _,
};
use eventfull_feed_api::{Gap, GapCause, HowOwned, Input, Limits, Next, RunId};
use eventfull_time::Tick;
use exact_units::Fixed;
use ww_tape::{DescribeOwned, ItemNum, Magnitude, Ratio64, SeriesGrid, TrackKindOwned};

use crate::made::{EVENTS, IQ, made, track};
use crate::writer::{instant, misuse, related, unpackable};

const RUN: RunId = RunId { record: [4; 16], nonce: 1 };

/// A track of events with relations.
const RELATED: u32 = 3;

/// A writer and the receiver on the other side.
struct Way {
    link: MemoryLink,
    /// What a module takes of a recording; None for its output
    inputs: Option<Vec<Input>>,
    writer: FeedWriter<MemoryEnd>,
    reader: FeedReader<MemoryEnd>,
    came: Vec<News>,
}

/// The time of one sample: number, tick, scale.
type Timed = (u64, i64, Magnitude);

impl Way {
    fn new(inputs: Option<Vec<Input>>) -> Self {
        let options = LinkOptions {
            delay_max: Duration::ZERO,
            cut_permille: 0,
            break_permille: 0,
            ..LinkOptions::default()
        };
        let link = MemoryLink::new(1, options);
        let (near, far) = link.connect();
        let mut reader = FeedReader::new(far, Receiver::new(Limits::DEFAULT));
        let writer = if let Some(inputs) = &inputs {
            reader.begin_inputs(inputs);
            FeedWriter::inputs(near, &Limits::DEFAULT)
        } else {
            reader.begin_output(RUN, &[]);
            FeedWriter::new(near, &Limits::DEFAULT)
        };
        Self { link, inputs, writer, reader, came: Vec::new() }
    }

    fn output() -> Self {
        Self::new(None)
    }

    /// Inputs from the first item given with each track.
    fn inputs(tracks: &[(u32, u64)]) -> Self {
        let input = |(number, first): &(u32, u64)| Input {
            track: track(*number),
            run: RUN,
            first_item: ItemNum::new(*first),
            by_module: false,
        };
        Self::new(Some(tracks.iter().map(input).collect()))
    }

    fn define(mut self, more: &[DescribeOwned]) -> Self {
        self.define_all(more);
        self
    }

    /// Defines the clock and the events of the made run, and `more`.
    fn define_all(&mut self, more: &[DescribeOwned]) {
        for definition in made().definitions[..2].iter().chain(more) {
            self.writer.define(definition).expect("a definition");
        }
    }

    /// Sends and reads until nothing moves.
    fn read(&mut self) {
        let mut cx = Context::from_waker(Waker::noop());
        for _ in 0..100 {
            if let Poll::Ready(room) = self.writer.poll_room(&mut cx) {
                room.expect("the feed goes on");
            }
            while let Poll::Ready(news) = self.reader.poll_next(&mut cx) {
                let Some(news) = news.expect("the other side takes what the writer took") else {
                    break;
                };
                self.came.push(news);
            }
        }
    }

    /// Breaks the link and goes on over a new one, where the other side is, with blocks of at most `block` bytes.
    fn resume(&mut self, block: u32) -> Result<(), WriteError> {
        let (near, far) = self.link.connect();
        let go_on = if let Some(inputs) = &self.inputs {
            let positions = self.reader.resume_inputs(far, inputs);
            positions.iter().map(|p| Next { track: p.track, item: p.next_item, known_to: None }).collect()
        } else {
            self.reader.resume_output(far, RUN, &[])
        };
        let limits = Limits { block: Fixed::new(block), ..Limits::DEFAULT };
        self.writer.resume(near, &Begin { go_on, limits, delay_max: Duration::ZERO, wanted: vec![] })
    }

    fn start(&mut self, item: u64, tick: i64, scale: Magnitude) -> Result<(), WriteError> {
        self.writer.start_samples(track(IQ), SeriesGrid::start(item, tick, scale))
    }

    fn samples(&mut self, count: usize) -> Result<(), WriteError> {
        self.writer.push_samples(track(IQ), &vec![1_i16; count * 2])
    }

    /// The number, start and first relation of each event that came.
    fn events(&self) -> Vec<(u64, i64, Option<u64>)> {
        let mut events = Vec::new();
        for news in &self.came {
            if let News::Events(b) = news {
                let relation = |i: usize| b.items.relations.first().map(|r| r[i]);
                events.extend(
                    (b.first_item.get()..)
                        .zip(&b.items.starts)
                        .enumerate()
                        .map(|(i, (n, start))| (n, *start, relation(i))),
                );
            }
        }
        events
    }

    fn payloads(&self) -> Vec<Vec<u8>> {
        let batches = self.came.iter().filter_map(|n| if let News::Events(b) = n { Some(b) } else { None });
        batches.flat_map(|b| b.items.payloads().map(<[u8]>::to_vec)).collect()
    }

    /// The time of each sample that came, of a track with `period`.
    fn times(&self, period: Ratio64) -> Vec<Timed> {
        let mut times = Vec::new();
        for news in &self.came {
            if let News::Samples(b) = news {
                let count = b.values.get::<i16>().expect("the element of the track").len() / 2;
                for number in (b.first_item.get()..).take(count) {
                    let tick = b.grid.tick(period, ItemNum::new(number)).expect("a tick within the run");
                    times.push((number, tick, b.grid.scale));
                }
            }
        }
        times
    }

    fn gaps(&self) -> Vec<(u64, u64, GapCause)> {
        let gap = |n: &News| {
            if let News::Gap(g) = n {
                Some((g.first_item.get(), g.items, g.cause))
            } else {
                None
            }
        };
        self.came.iter().filter_map(gap).collect()
    }
}

fn period(ticks: u64, samples: u64) -> Ratio64 {
    Ratio64::new(ticks, samples).expect("a period")
}

/// The samples track with one sample each `period`.
fn series(period: Ratio64) -> DescribeOwned {
    let DescribeOwned::Track(mut def) = made().definitions.swap_remove(2) else {
        panic!("the samples track is defined third");
    };
    let TrackKindOwned::Series(grid) = &mut def.kind else {
        panic!("a series");
    };
    grid.period = period;
    DescribeOwned::Track(def)
}

fn gap(number: u32, first: u64, items: u64) -> Gap {
    Gap {
        track: track(number),
        first_item: ItemNum::new(first),
        items,
        cause: GapCause::Removed,
    }
}

#[test]
fn a_scale_changes_where_the_samples_go_on() {
    let period = period(8, 1);
    let mut way = Way::output().define(&[series(period)]);
    let milli = Magnitude::pow10(-3);
    way.start(0, 0, Magnitude::ONE).expect("the first stretch");
    way.samples(2).expect("samples at 0 and 8");
    way.start(2, 16, milli).expect("the tick after them, at another scale");
    way.samples(1).expect("a sample at 16");
    way.start(3, 24, milli).expect("the same scale at the next tick changes nothing");
    way.samples(1).expect("a sample at 24");
    way.read();
    let one = Magnitude::ONE;
    assert_eq!(
        way.times(period),
        [(0, 0, one), (1, 8, one), (2, 16, milli), (3, 24, milli)],
        "the other side took all"
    );
}

#[test]
fn samples_start_on_their_grid_or_more_than_a_period_later() {
    let period = period(8, 1);
    let mut way = Way::output().define(&[series(period)]);
    let one = Magnitude::ONE;
    way.start(0, 0, one).expect("the first stretch");
    way.samples(2).expect("samples at 0 and 8");
    for tick in [0, 8, 9, 15] {
        assert_eq!(misuse(way.start(2, tick, one)), Misuse::Order, "the other side refuses a start at {tick}");
    }
    way.start(2, 17, one).expect("more than a period after 8");
    way.samples(1).expect("a sample at 17");
    way.writer.gap(gap(IQ, 3, 2)).expect("a gap");
    assert_eq!(misuse(way.start(5, 25, one)), Misuse::Order, "a period after 17, and off its grid");
    way.start(5, 41, one).expect("where the grid is after the gap");
    way.samples(1).expect("a sample at 41");
    way.writer.mark(track(IQ), Tick(100)).expect("a mark");
    assert_eq!(misuse(way.start(6, 99, one)), Misuse::Order, "before the mark");
    way.start(6, 100, one).expect("at the mark");
    way.samples(1).expect("a sample at 100");
    way.read();
    assert_eq!(
        way.times(period),
        [(0, 0, one), (1, 8, one), (2, 17, one), (5, 41, one), (6, 100, one)],
        "the other side took all"
    );
}

#[test]
fn two_samples_may_share_a_tick() {
    let period = period(1, 2);
    let mut way = Way::output().define(&[series(period)]);
    way.start(0, 0, Magnitude::ONE).expect("a stretch");
    for n in 0..5 {
        way.samples(1).unwrap_or_else(|e| panic!("sample {n}: {e:?}"));
    }
    way.read();
    let ticks: Vec<i64> = way.times(period).iter().map(|t| t.1).collect();
    assert_eq!(ticks, [0, 0, 1, 1, 2], "two samples a tick");
}

#[test]
fn inputs_begin_at_their_first_item_whenever_the_link_breaks() {
    /// What was written when the link breaks the first time.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    enum Before {
        Nothing,
        Defined,
        Begun,
        Items,
        Taken,
    }
    for before in [Before::Nothing, Before::Defined, Before::Begun, Before::Items, Before::Taken] {
        let mut way = Way::inputs(&[(EVENTS, 100)]);
        let block = Limits::DEFAULT.block.get();
        let begin = |way: &mut Way| {
            let first = way.writer.begin_track(track(EVENTS), ItemNum::new(100)).expect("where the attach says");
            assert_eq!(first.get(), 100, "{before:?}: inputs keep their numbers");
        };
        let push = |way: &mut Way, tick| way.writer.push(track(EVENTS), instant(tick, &[])).expect("an event");
        if before >= Before::Defined {
            way.define_all(&[]);
        }
        if before >= Before::Begun {
            begin(&mut way);
        }
        if before >= Before::Items {
            push(&mut way, 0);
        }
        if before == Before::Taken {
            way.read();
        }
        way.resume(block).unwrap_or_else(|e| panic!("{before:?}: {e:?}"));
        way.define_all(&[]);
        if before < Before::Begun {
            begin(&mut way);
        }
        if before < Before::Items {
            push(&mut way, 0);
        }
        push(&mut way, 1);
        way.read();
        way.resume(block).unwrap_or_else(|e| panic!("{before:?}, the second time: {e:?}"));
        push(&mut way, 2);
        way.read();
        assert_eq!(
            way.events(),
            [(100, 0, None), (101, 1, None), (102, 2, None)],
            "{before:?}: each item once, by its number"
        );
    }
}

#[test]
fn inputs_that_begin_elsewhere_than_the_other_side_waits_are_refused() {
    let mut way = Way::inputs(&[(EVENTS, 100)]);
    way.resume(Limits::DEFAULT.block.get()).expect("nothing is written yet");
    way.define_all(&[]);
    let ahead = way.writer.begin_track(track(EVENTS), ItemNum::new(99)).expect_err("before the items asked for");
    assert!(matches!(ahead, WriteError::Ahead { asked, .. } if asked.get() == 100), "{ahead:?}");
    let gone = way
        .writer
        .begin_track(track(EVENTS), ItemNum::new(101))
        .expect_err("item 100 would be missing in silence");
    assert!(matches!(gone, WriteError::Gone { asked, .. } if asked.get() == 100), "{gone:?}");
    way.writer.begin_track(track(EVENTS), ItemNum::new(100)).expect("the item asked for");
}

/// An event at `tick` with parent `parent`.
fn push_related(way: &mut Way, tick: i64, parent: u64) -> Result<(), WriteError> {
    let item = EventRef { relations: &[parent, 0], ..instant(tick, &[]) };
    way.writer.push(track(RELATED), item)
}

#[test]
fn a_relation_of_a_recording_may_start_again() {
    let mut way = Way::inputs(&[(EVENTS, 0), (RELATED, 0)]).define(&[related()]);
    for (tick, parent) in [(0, 5), (1, 6), (2, 1), (3, 2)] {
        push_related(&mut way, tick, parent).expect("as it was recorded");
    }
    way.read();
    let want = [(0, 0, Some(5)), (1, 1, Some(6)), (2, 2, Some(1)), (3, 3, Some(2))];
    assert_eq!(way.events(), want, "the values as they were");
}

#[test]
fn a_relation_of_an_output_may_start_again_after_a_gap() {
    let mut way = Way::output().define(&[related()]);
    push_related(&mut way, 0, 5).expect("an event");
    assert_eq!(misuse(push_related(&mut way, 1, 4)), Misuse::Order, "it never decreases");
    way.writer.gap(gap(RELATED, 1, 1)).expect("a gap");
    push_related(&mut way, 1, 4).expect("what was lost may have started it again");
    way.read();
    assert_eq!(way.events(), [(0, 0, Some(5)), (2, 1, Some(4))], "both came");
}

#[test]
fn an_input_too_large_for_the_other_side_is_a_gap() {
    let mut way = Way::inputs(&[(EVENTS, 0)]).define(&[]);
    way.resume(4096).expect("nothing is written yet");
    for (tick, len) in [(0, 10), (1, 9000), (2, 9000), (3, 10)] {
        way.writer.push(track(EVENTS), instant(tick, &unpackable(len, 0))).expect("as it was recorded");
    }
    way.writer.end(track(EVENTS), &HowOwned::Finished).expect("an end");
    way.read();
    assert_eq!(way.payloads(), [unpackable(10, 0), unpackable(10, 0)], "the items that fit");
    let left_out: Vec<u64> = way.gaps().iter().flat_map(|(first, items, _)| *first..first + items).collect();
    assert_eq!(left_out, [1, 2], "the others are named");
    assert!(way.gaps().iter().all(|g| g.2 == GapCause::TooLarge), "and why: {:?}", way.gaps());
    assert!(matches!(way.came.last(), Some(News::End(e)) if e.items.get() == 4), "the track ends after them all");
}

#[test]
fn items_not_cut_yet_fit_the_smaller_blocks_of_the_next_link() {
    let mut way = Way::output().define(&[]);
    let payloads: Vec<Vec<u8>> = (0..200).map(|i| unpackable(64, i)).collect();
    for (tick, payload) in (0..).zip(&payloads) {
        way.writer.push(track(EVENTS), instant(tick, payload)).expect("an event");
    }
    // nothing was sent, so no block was cut
    way.resume(4096).expect("each item fits");
    way.read();
    assert_eq!(way.payloads(), payloads, "each item once");
}

#[test]
fn a_resume_says_that_an_item_not_cut_yet_does_not_fit_and_keeps_it() {
    let mut way = Way::output().define(&[]);
    way.writer.push(track(EVENTS), instant(0, &[1])).expect("an event");
    way.writer.push(track(EVENTS), instant(1, &unpackable(9000, 0))).expect("it fits the first link");
    let refused = way.resume(4096).expect_err("it does not fit the second");
    assert!(
        matches!(refused, WriteError::Track { item, why: Misuse::TooLarge, .. } if item.get() == 1),
        "{refused:?}"
    );
    way.resume(Limits::DEFAULT.block.get()).expect("it fits the third");
    way.read();
    assert_eq!(way.payloads(), [vec![1], unpackable(9000, 0)], "nothing was lost");
}
