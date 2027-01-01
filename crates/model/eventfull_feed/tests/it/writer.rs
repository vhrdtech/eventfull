//! What an author writes arrives, and what was on the way when a link broke goes again (FEED-7).

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll, Wake, Waker};
use std::time::Duration;

use eventfull_feed::{
    Begin, Broken, Carrier, EventBatch, EventRef, FeedReader, FeedWriter, LinkOptions, MemoryEnd, MemoryLink, Misuse, News, Pump,
    PumpError, ReadError, ReadItems as _, Receiver, SampleBatch, SampleFlags, TrackForm, TrackShape, WriteError, WriteItems as _, halves,
};
use eventfull_feed_api::{
    Bad, EndOwned, FrameOwned, Gap, GapCause, HowOwned, Input, Late, Limits, Mark, Next, Part, REPLACED_MAPS_MAX, RunId, TRACKS_MAX,
};
use eventfull_time::Tick;
use exact_units::{Bytes, Count, Fixed};
use ww_tape::{
    ClockDefOwned, ClockKey, ClockMapOwned, ClockNum, ClockOrigin, DescribeOwned, ItemNum, Magnitude, MapSegment, Ratio64,
    RelationDefOwned, RelationIndex, RelationValues, Segment, SeriesGrid, TrackDefOwned, TrackNum, track_key,
};

use crate::by_time::Script;
use crate::made::{EVENTS, IQ, LOST, STRETCH, grid_of, made, record, track};

const RUN: RunId = RunId { record: [3; 16], nonce: 9 };

/// An event: number, start, end, flags, payload, relations.
type Event = (u64, i64, i64, u32, Vec<u8>, Vec<u64>);

/// What came of all tracks, item by item.
#[derive(Debug, Default, PartialEq)]
struct Got {
    events: Vec<Event>,
    /// Number, tick, values
    samples: Vec<(u64, i64, Vec<i16>)>,
    /// Those of samples with flags, by number
    flagged: BTreeMap<u64, u32>,
    /// First item, how many, why
    gaps: Vec<(u64, u64, GapCause)>,
    /// The last of each track
    marks: BTreeMap<u32, i64>,
    late: BTreeMap<u32, u64>,
    ends: BTreeMap<u32, (u64, HowOwned)>,
}

impl Got {
    fn add(&mut self, news: News) {
        match news {
            News::Define(_) => {}
            News::Restart(track) => panic!("track {track:?} has one run"),
            News::Events(b) => {
                let mark = self.marks.get(&b.track.get()).copied().unwrap_or(i64::MIN);
                for (i, payload) in b.items.payloads().enumerate() {
                    assert!(b.items.starts[i] >= mark, "an item at {} after a mark at {mark}", b.items.starts[i]);
                    let number = b.first_item.get() + u64::try_from(i).expect("small");
                    let relations = b.items.relations.iter().map(|r| r[i]).collect();
                    self.events
                        .push((number, b.items.starts[i], b.items.ends[i], b.items.flags[i], payload.to_vec(), relations));
                }
            }
            News::Samples(b) => {
                for (run, flags) in b.flags.runs() {
                    let numbers = run.map(|i| b.first_item.get() + u64::try_from(i).expect("small"));
                    self.flagged.extend(numbers.map(|number| (number, flags)));
                }
                let period = Ratio64::new(8, 1).expect("a period");
                let values = b.values.get::<i16>().expect("the element of the track");
                for (number, sample) in (b.first_item.get()..).zip(values.chunks(2)) {
                    let tick = b.grid.tick(period, ItemNum::new(number)).expect("a tick within the run");
                    self.samples.push((number, tick, sample.to_vec()));
                }
            }
            News::Levels(b) => panic!("these tests have no bank: {b:?}"),
            News::Gap(g) => self.gaps.push((g.first_item.get(), g.items, g.cause)),
            News::Mark(m) => {
                self.marks.insert(m.track.get(), m.until.0);
            }
            News::Late(l) => {
                self.late.insert(l.track.get(), l.items);
            }
            News::End(e) => {
                self.ends.insert(e.track.get(), (e.items.get(), e.how));
            }
        }
    }

    fn payloads(&self) -> Vec<&[u8]> {
        self.events.iter().map(|e| e.4.as_slice()).collect()
    }
}

/// The flags of the samples `range` of the made run: runs that touch, runs apart, and samples without.
fn flags_of(range: Range<usize>) -> SampleFlags {
    let mut flags = SampleFlags::default();
    for (at, sample) in range.enumerate() {
        let word = match sample % 97 {
            10..30 => 1,
            30..33 => 6,
            _ => 0,
        };
        flags.push(at..at + 1, word);
    }
    flags
}

/// The made run as news in batches of `step` items, the tracks in turn.
fn whole_run(step: usize) -> Vec<News> {
    let made = made();
    let mut news: Vec<News> = made.definitions.iter().map(|d| News::Define(Box::new(d.clone()))).collect();
    let form = TrackForm::read(&record(&made.definitions[2])).expect("a track that a feed carries");
    let TrackShape::Series { shape, period } = form.shape else {
        panic!("the third definition is of a series");
    };
    let wide = |n: usize| u64::try_from(n).expect("small");
    let (lost, stretch) = (300..340, usize::try_from(STRETCH).expect("small"));
    assert_eq!(wide(lost.start)..wide(lost.end), LOST, "the events that are gone");
    let (mut event, mut sample) = (0, 0);
    while event < 1000 || sample < 2000 {
        if event == lost.start {
            let gap = Gap {
                track: track(EVENTS),
                first_item: ItemNum::new(LOST.start),
                items: 40,
                cause: GapCause::Removed,
            };
            news.push(News::Gap(gap));
            event = lost.end;
        }
        let until = (event + step).min(if event < lost.start { lost.start } else { 1000 });
        if event < until {
            let items = made.events.part(event..until).expect("events there are");
            news.push(News::Events(EventBatch {
                track: track(EVENTS),
                first_item: ItemNum::new(wide(event)),
                items,
            }));
            let until = Tick(i64::try_from(until * 10).expect("small"));
            news.push(News::Mark(Mark { track: track(EVENTS), until }));
            news.push(News::Late(Late { track: track(EVENTS), items: wide(event) + 1 }));
        }
        event = until;
        let until = (sample + step).min(if sample < stretch { stretch } else { 2000 });
        if sample < until {
            let (first_item, grid) = (ItemNum::new(wide(sample)), grid_of(wide(sample)));
            news.push(News::Samples(SampleBatch {
                track: track(IQ),
                first_item,
                first_tick: grid.tick(period, first_item).expect("a tick within the run"),
                grid,
                shape,
                values: made.samples[sample * 2..until * 2].to_vec().into(),
                flags: flags_of(sample..until),
            }));
        }
        sample = until;
    }
    for (number, items, how) in [
        (EVENTS, 1000, HowOwned::Failed("the cable is out".into())),
        (IQ, 2000, HowOwned::Finished),
    ] {
        news.push(News::End(EndOwned { track: track(number), items: ItemNum::new(items), how }));
    }
    news
}

/// Writes a whole run over a link that breaks by `seed` and resumes; how often it broke.
fn whole_run_over(seed: u64) -> u32 {
    let news = whole_run(1 + usize::try_from(seed % 90).expect("small"));
    let mut want = Got::default();
    news.iter().cloned().for_each(|n| want.add(n));
    assert!(want.flagged.len() > 400, "many samples are flagged");

    let link = MemoryLink::new(seed, LinkOptions { frames_max: 8, ..LinkOptions::default() });
    let limits = Limits { frame: Fixed::new(900), ..Limits::DEFAULT };
    let (near, far) = link.connect();
    let mut writer = FeedWriter::new(near, &limits).with_waiting_max(Bytes::new(3000));
    let mut reader = FeedReader::new(far, Receiver::new(limits));
    assert_eq!(reader.begin_output(RUN, &[]), [], "nothing is held at first");
    let mut script = Script { news: news.into(), closed: true };
    let mut pump = Pump::default();
    let (mut got, mut written, mut breaks) = (Got::default(), false, 0);
    let mut cx = Context::from_waker(Waker::noop());
    // far more rounds than frames: a feed that stands still fails here
    for _ in 0..100_000 {
        let mut broken = false;
        if !written {
            match pump.poll(&mut cx, &mut script, &mut writer) {
                Poll::Ready(Ok(())) => written = true,
                Poll::Ready(Err(PumpError::Write(WriteError::Broken(_)))) => broken = true,
                Poll::Pending => {}
                Poll::Ready(Err(e)) => panic!("seed {seed}: refused: {e:?}"),
            }
        }
        if written && !broken {
            match writer.poll_finish(&mut cx) {
                Poll::Ready(Ok(())) => {
                    assert_eq!(got, want, "seed {seed}: what came is what was written, each item once");
                    return breaks;
                }
                // also when only the word that all was taken is lost
                Poll::Ready(Err(WriteError::Broken(_))) => broken = true,
                Poll::Pending => {}
                Poll::Ready(Err(e)) => panic!("seed {seed}: the end was refused: {e:?}"),
            }
        }
        if read(&mut reader, &mut cx, &mut got) || broken {
            breaks += 1;
            let (a, b) = link.connect();
            let go_on = reader.resume_output(b, RUN, &[]);
            writer
                .resume(a, &Begin { go_on, limits, delay_max: Duration::ZERO, wanted: vec![] })
                .expect("all that was not taken is kept");
        } else if let Some(at) = link.next_arrival() {
            link.advance_to(at);
        }
    }
    panic!("seed {seed}: the feed stands still");
}

/// Reads all that is there; whether the link broke.
fn read<C: Carrier>(reader: &mut FeedReader<C>, cx: &mut Context<'_>, got: &mut Got) -> bool {
    loop {
        match reader.poll_next(cx) {
            Poll::Ready(Ok(Some(news))) => got.add(news),
            Poll::Ready(Err(ReadError::Broken(_))) => return true,
            Poll::Ready(Err(e)) => panic!("the receiver refused: {e:?}"),
            Poll::Ready(Ok(None)) | Poll::Pending => return false,
        }
    }
}

#[test]
fn a_whole_run_arrives_once_over_a_link_that_breaks() {
    let breaks: u32 = (0..200).map(whole_run_over).sum();
    assert!(breaks > 100, "the links broke {breaks} times: too few to show anything");
}

/// Whether a task was woken.
#[derive(Default)]
struct Woken(AtomicBool);

impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl Woken {
    fn new() -> (Arc<Self>, Waker) {
        let woken = Arc::new(Self::default());
        (Arc::clone(&woken), Waker::from(woken))
    }

    /// Whether it was since the last time this was asked.
    fn take(&self) -> bool {
        self.0.swap(false, Ordering::Relaxed)
    }
}

/// A writer with the made tracks defined and the reader of the other side, over a link that neither delays nor breaks.
struct Pair {
    link: MemoryLink,
    limits: Limits,
    writer: FeedWriter<MemoryEnd>,
    reader: FeedReader<MemoryEnd>,
    got: Got,
}

impl Pair {
    fn new(limits: Limits) -> Self {
        Self::keeping(limits, Bytes::new(1 << 20))
    }

    /// One whose writer has no room while it keeps `waiting_max`.
    fn keeping(limits: Limits, waiting_max: Bytes<u64>) -> Self {
        let options = LinkOptions {
            delay_max: Duration::ZERO,
            cut_permille: 0,
            break_permille: 0,
            ..LinkOptions::default()
        };
        let link = MemoryLink::new(1, options);
        let (near, far) = link.connect();
        let mut writer = FeedWriter::new(near, &limits).with_waiting_max(waiting_max);
        for definition in made().definitions {
            writer.define(&definition).expect("a definition");
        }
        let mut reader = FeedReader::new(far, Receiver::new(limits));
        reader.begin_output(RUN, &[]);
        Self { link, limits, writer, reader, got: Got::default() }
    }

    /// Writes an event at `tick`.
    fn push(&mut self, tick: i64, payload: &[u8]) -> Result<(), WriteError> {
        self.writer.push(track(EVENTS), instant(tick, payload))
    }

    /// Sends what was written; whether there is room for more.
    fn send(&mut self) -> bool {
        let mut cx = Context::from_waker(Waker::noop());
        self.writer.poll_room(&mut cx).map(|r| r.expect("the feed goes on")).is_ready()
    }

    /// Reads all that was sent, and sends what then has room, until nothing moves.
    fn read(&mut self) {
        let mut cx = Context::from_waker(Waker::noop());
        // each round takes a full link
        for _ in 0..100 {
            self.send();
            assert!(!read(&mut self.reader, &mut cx, &mut self.got), "the link holds");
        }
        self.send();
    }

    /// Goes on over a new link from `items`, by track.
    fn resume(&mut self, items: &[(u32, u64)]) -> Result<(), WriteError> {
        let (near, far) = self.link.connect();
        self.reader.resume_output(far, RUN, &[]);
        self.go_on(near, items)
    }

    /// The same with `receiver` on the other side, begun already.
    fn restart(&mut self, items: &[(u32, u64)], receiver: Receiver) -> Result<(), WriteError> {
        let (near, far) = self.link.connect();
        self.reader = FeedReader::new(far, receiver);
        self.go_on(near, items)
    }

    fn go_on(&mut self, near: MemoryEnd, items: &[(u32, u64)]) -> Result<(), WriteError> {
        let go_on = items
            .iter()
            .map(|(n, item)| Next { track: track(*n), item: ItemNum::new(*item), known_to: None })
            .collect();
        self.writer.resume(
            near,
            &Begin {
                go_on,
                limits: self.limits,
                delay_max: Duration::ZERO,
                wanted: vec![],
            },
        )
    }
}

pub(crate) fn instant(tick: i64, payload: &[u8]) -> EventRef<'_> {
    EventRef {
        start: Tick(tick),
        end: Tick(tick),
        flags: 0,
        payload,
        relations: &[],
    }
}

/// `len` bytes that do not pack, others for each `i`.
pub(crate) fn unpackable(len: u32, i: u32) -> Vec<u8> {
    let mut state = u64::from(i) << 32 | u64::from(len);
    let mut next = || {
        // splitmix64: no byte tells the next, so nothing repeats
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mixed = (state ^ (state >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (mixed ^ (mixed >> 31)).to_le_bytes()[0]
    };
    (0..len).map(|_| next()).collect()
}

#[test]
fn there_is_no_room_until_the_other_side_took_enough() {
    let mut pair = Pair::keeping(Limits::DEFAULT, Bytes::new(500));
    assert!(pair.send(), "definitions take no room of the items");
    let payload = unpackable(600, 0);
    pair.push(10, &payload).expect("one item may go past the limit");
    let (woken, waker) = Woken::new();
    let mut cx = Context::from_waker(&waker);
    assert!(pair.writer.poll_room(&mut cx).is_pending(), "sent, and not taken yet");
    woken.take();
    let mut quiet = Context::from_waker(Waker::noop());
    assert!(!read(&mut pair.reader, &mut quiet, &mut pair.got), "the link holds");
    assert!(woken.take(), "the task is woken once it is taken");
    assert!(pair.writer.poll_room(&mut cx).is_ready(), "nothing is kept any more");
    assert_eq!(pair.got.payloads(), [payload.as_slice()], "the item came");
}

#[test]
fn what_was_not_taken_goes_again_over_the_next_link() {
    let mut pair = Pair::new(Limits::DEFAULT);
    for tick in 0..3 {
        pair.push(tick, &[u8::try_from(tick).expect("small")]).expect("an event");
    }
    pair.send();
    pair.push(3, &[3]).expect("an event not sent yet");
    // all that was on the way is lost
    pair.resume(&[]).expect("everything is still kept");
    pair.read();
    assert_eq!(pair.got.payloads(), [&[0], &[1], &[2], &[3]], "each item once, in order");
}

#[test]
fn a_feed_goes_on_within_a_block_and_within_a_gap() {
    let gap = Gap {
        track: track(EVENTS),
        first_item: ItemNum::new(5),
        items: 10,
        cause: GapCause::FellBehind,
    };
    for (from, payloads, gaps) in [(2, vec![2, 3, 4, 15], (5, 10)), (8, vec![15], (8, 7))] {
        let mut pair = Pair::new(Limits::DEFAULT);
        for tick in 0..5_u8 {
            pair.push(tick.into(), &[tick]).expect("an event");
        }
        pair.writer.gap(gap).expect("a gap");
        pair.push(15, &[15]).expect("an event after the gap");
        pair.send();
        let input = |number, first| Input {
            track: track(number),
            run: RUN,
            first_item: ItemNum::new(first),
            by_module: false,
        };
        let mut receiver = Receiver::new(Limits::DEFAULT);
        receiver.begin_inputs(&[input(EVENTS, from), input(IQ, 0)]);
        pair.restart(&[(EVENTS, from)], receiver).expect("an item that was sent and not taken");
        pair.read();
        let got: Vec<u8> = pair.got.payloads().iter().map(|p| p[0]).collect();
        assert_eq!(got, payloads, "from item {from} on");
        assert_eq!(
            pair.got.gaps,
            [(gaps.0, gaps.1, GapCause::FellBehind)],
            "from item {from} on: what is left of the gap"
        );
    }
}

#[test]
fn a_position_never_sent_or_taken_long_ago_is_refused_and_the_right_one_goes_on() {
    let mut pair = Pair::new(Limits::DEFAULT);
    for tick in 0..3 {
        pair.push(tick, &[1]).expect("an event");
    }
    pair.read();
    let ahead = pair.resume(&[(EVENTS, 4)]).expect_err("item 3 was never sent");
    assert!(matches!(ahead, WriteError::Ahead { asked, .. } if asked.get() == 4), "{ahead:?}");
    let unknown = pair.resume(&[(9, 1)]).expect_err("track 9 is not defined");
    assert!(matches!(unknown, WriteError::Ahead { track, .. } if track.get() == 9), "{unknown:?}");
    let gone = pair.resume(&[(EVENTS, 1)]).expect_err("items 0 to 2 were taken");
    assert!(matches!(gone, WriteError::Gone { asked, .. } if asked.get() == 1), "{gone:?}");
    let mut cx = Context::from_waker(Waker::noop());
    let stopped = pair.writer.poll_room(&mut cx);
    assert!(matches!(stopped, Poll::Ready(Err(WriteError::Stopped))), "nothing goes until a resume succeeds");

    pair.push(3, &[2]).expect("an event is taken meanwhile");
    pair.resume(&[(EVENTS, 3)]).expect("where the other side is");
    pair.read();
    assert_eq!(pair.got.payloads(), [&[1], &[1], &[1], &[2]], "each item once");
}

#[test]
fn blocks_are_cut_anew_for_a_side_that_takes_less() {
    let mut pair = Pair::new(Limits::DEFAULT);
    for i in 0..200 {
        pair.push(i64::from(i), &unpackable(64, i)).expect("an event");
    }
    pair.send();
    pair.limits = Limits { block: Fixed::new(3000), ..Limits::DEFAULT };
    let mut receiver = Receiver::new(pair.limits);
    receiver.begin_output(RUN, &[]);
    pair.restart(&[], receiver).expect("everything is still kept");
    pair.read();
    let want: Vec<Vec<u8>> = (0..200).map(|i| unpackable(64, i)).collect();
    assert_eq!(pair.got.payloads(), want, "12800 bytes in blocks of 3000 at most");
}

/// How a write did not fit its track.
pub(crate) fn misuse(done: Result<(), WriteError>) -> Misuse {
    match done {
        Err(WriteError::Track { why, .. }) => why,
        other => panic!("not refused for its track: {other:?}"),
    }
}

/// Track 3, of events with a value that never decreases and one that may, on the clock of the made run.
pub(crate) fn related() -> DescribeOwned {
    let DescribeOwned::Track(def) = made().definitions.swap_remove(1) else {
        panic!("the events track is defined second");
    };
    let relation = |name: &str, monotone| RelationDefOwned {
        name: name.into(),
        target: None,
        values: RelationValues::Stored,
        monotone,
        index: RelationIndex::None,
    };
    DescribeOwned::Track(TrackDefOwned {
        number: track(3),
        key: track_key(0xfeed, &[Segment::Name("related")]),
        relations: vec![relation("parent", true), relation("key", false)],
        ..def
    })
}

/// Events that do not fit are refused.
fn misuse_events(w: &mut FeedWriter<MemoryEnd>, events: TrackNum, iq: TrackNum) {
    assert_eq!(misuse(w.push(track(9), instant(0, &[]))), Misuse::NotDefined, "a track nobody defined");
    assert_eq!(misuse(w.push(iq, instant(0, &[]))), Misuse::Kind, "an event into samples");
    assert_eq!(
        misuse(w.start_samples(events, SeriesGrid::start(0, 0, Magnitude::ONE))),
        Misuse::Kind,
        "samples into events"
    );
    assert_eq!(
        misuse(w.push(events, EventRef { relations: &[1], ..instant(0, &[]) })),
        Misuse::Columns,
        "a value it does not keep"
    );
    w.push(events, instant(10, &[1])).expect("an event");
    assert_eq!(misuse(w.push(events, instant(9, &[]))), Misuse::Order, "before the last one");
    assert_eq!(
        misuse(w.push(events, EventRef { end: Tick(11), ..instant(12, &[]) })),
        Misuse::Order,
        "over before it starts"
    );
    w.mark(events, Tick(20)).expect("a mark");
    assert_eq!(misuse(w.push(events, instant(19, &[]))), Misuse::Order, "before the mark");
    let gap = Gap {
        track: events,
        first_item: ItemNum::new(5),
        items: 1,
        cause: GapCause::Damaged,
    };
    assert_eq!(misuse(w.gap(gap)), Misuse::Gap, "item 1 is next");
    let empty = w.gap(Gap { first_item: ItemNum::new(1), items: 0, ..gap });
    assert!(matches!(empty, Err(WriteError::Refused(Bad::Empty(Part::Gap)))), "{empty:?}");
}

/// Samples that do not fit are refused.
fn misuse_samples(w: &mut FeedWriter<MemoryEnd>, iq: TrackNum) {
    assert_eq!(misuse(w.push_samples(iq, &[1_i16, 2])), Misuse::NoStretch, "samples without a time");
    w.start_samples(iq, SeriesGrid::start(0, 0, Magnitude::ONE)).expect("a stretch");
    assert_eq!(misuse(w.push_samples(iq, &[1_u8, 2])), Misuse::Kind, "numbers of another type");
    assert_eq!(misuse(w.push_samples(iq, &[1_i16, 2, 3])), Misuse::Uneven, "half a sample");
    w.push_samples(iq, &[1_i16, 2, 3, 4]).expect("two samples");
    let start = |w: &mut FeedWriter<MemoryEnd>, item, tick| w.start_samples(iq, SeriesGrid::start(item, tick, Magnitude::ONE));
    assert_eq!(misuse(start(w, 2, 8)), Misuse::Order, "at the tick of the last sample");
    assert_eq!(misuse(start(w, 3, 90)), Misuse::Overflow, "the grid begins after the next sample");
    start(w, 2, i64::MAX).expect("long after the last sample");
    assert_eq!(misuse(w.push_samples(iq, &[5_i16, 6, 7, 8])), Misuse::Overflow, "the second is past the last tick");
}

/// What comes after the end of a track is refused, and so is a finish before it.
fn misuse_ends(w: &mut FeedWriter<MemoryEnd>, events: TrackNum) {
    let mut cx = Context::from_waker(Waker::noop());
    let Poll::Ready(unfinished) = w.poll_finish(&mut cx) else {
        panic!("a feed whose tracks go on cannot finish");
    };
    assert_eq!(misuse(unfinished), Misuse::NotEnded, "the tracks go on");
    w.push(events, instant(20, &[2])).expect("an event at the mark");
    w.end(events, &HowOwned::Finished).expect("an end");
    w.end(events, &HowOwned::Finished).expect("the same end again changes nothing");
    assert_eq!(misuse(w.end(events, &HowOwned::Cancelled)), Misuse::Ended, "another end");
    assert_eq!(misuse(w.push(events, instant(30, &[]))), Misuse::Ended, "an event after the end");
    assert_eq!(misuse(w.mark(events, Tick(30))), Misuse::Ended, "a mark after the end");
}

#[test]
fn a_write_that_does_not_fit_is_refused_and_the_rest_arrives() {
    let mut pair = Pair::new(Limits::DEFAULT);
    let (events, iq) = (track(EVENTS), track(IQ));
    misuse_events(&mut pair.writer, events, iq);
    misuse_samples(&mut pair.writer, iq);
    misuse_ends(&mut pair.writer, events);

    pair.read();
    assert_eq!(pair.got.payloads(), [&[1], &[2]], "the events that fit");
    assert_eq!(pair.got.samples, [(0, 0, vec![1, 2]), (1, 8, vec![3, 4])], "the samples that fit");
    assert_eq!(pair.got.ends, BTreeMap::from([(EVENTS, (2, HowOwned::Finished))]), "the end said first");
}

#[test]
fn a_relation_that_never_decreases_is_held_to_it() {
    let mut pair = Pair::new(Limits::DEFAULT);
    pair.writer.define(&related()).expect("a track with relations");
    let at = |relations: &'static [u64]| EventRef { relations, ..instant(0, &[]) };
    assert_eq!(misuse(pair.writer.push(track(3), at(&[5]))), Misuse::Columns, "a value is missing");
    pair.writer.push(track(3), at(&[5, 9])).expect("an event");
    assert_eq!(misuse(pair.writer.push(track(3), at(&[4, 9]))), Misuse::Order, "its parent goes back");
    pair.writer.push(track(3), at(&[5, 2])).expect("the other value may go back");
    pair.read();
    let relations: Vec<&[u64]> = pair.got.events.iter().map(|e| e.5.as_slice()).collect();
    assert_eq!(relations, [&[5, 9], &[5, 2]], "the values of what fits");
}

#[test]
fn an_item_too_large_for_any_block_is_refused_and_the_rest_arrives() {
    let mut pair = Pair::new(Limits { block: Fixed::new(4000), ..Limits::DEFAULT });
    pair.push(0, &[1; 100]).expect("an event");
    let large = pair.push(1, &[2; 5000]).expect_err("larger than a block");
    assert!(
        matches!(large, WriteError::Track { item, why: Misuse::TooLarge, .. } if item.get() == 1),
        "{large:?}"
    );
    pair.push(1, &[3; 100]).expect("one that fits");
    pair.read();
    assert_eq!(pair.got.payloads(), [&[1; 100], &[3; 100]], "the feed goes on");

    let tight = Limits { unpacked: Fixed::new(3), ..Limits::DEFAULT };
    let mut pair = Pair::new(tight);
    pair.writer.start_samples(track(IQ), SeriesGrid::start(0, 0, Magnitude::ONE)).expect("a stretch");
    assert_eq!(misuse(pair.writer.push_samples(track(IQ), &[1_i16, 2])), Misuse::TooLarge, "a sample of 4 bytes");
}

#[test]
fn a_definition_again_changes_nothing_and_another_is_refused() {
    let mut pair = Pair::new(Limits::DEFAULT);
    for definition in made().definitions {
        pair.writer.define(&definition).expect("the same again");
    }
    let DescribeOwned::Track(def) = made().definitions.swap_remove(1) else {
        panic!("the events track is defined second");
    };
    let other = DescribeOwned::Track(TrackDefOwned { label: "other".into(), ..def.clone() });
    let refused = pair.writer.define(&other);
    assert!(matches!(refused, Err(WriteError::Redefined)), "{refused:?}");
    let one = bundle(b"one");
    pair.writer.define(&one).expect("a bundle");
    let DescribeOwned::Bundle { hash, .. } = one else {
        panic!("a bundle");
    };
    let refused = pair.writer.define(&DescribeOwned::Bundle { hash, bytes: b"two".to_vec() });
    assert!(matches!(refused, Err(WriteError::Redefined)), "other bytes by the same hash: {refused:?}");
    let nowhere = TrackDefOwned { number: track(4), clock: ClockNum::new(8), ..def };
    let refused = pair.writer.define(&DescribeOwned::Track(nowhere));
    assert!(matches!(refused, Err(WriteError::Definition(_))), "no clock 8: {refused:?}");
    pair.push(0, &[1]).expect("the track is as it was");
    pair.read();
    assert_eq!(pair.got.payloads(), [&[1]], "the feed goes on");
}

/// A bundle of `bytes` under their hash.
fn bundle(bytes: &[u8]) -> DescribeOwned {
    DescribeOwned::Bundle {
        hash: ww_self::signature::api_hash(bytes).to_vec(),
        bytes: bytes.to_vec(),
    }
}

/// All definitions that come now.
fn definitions(pair: &mut Pair) -> Vec<DescribeOwned> {
    let mut cx = Context::from_waker(Waker::noop());
    let mut came = Vec::new();
    // each round takes a full link
    for _ in 0..100 {
        pair.send();
        while let Poll::Ready(news) = pair.reader.poll_next(&mut cx) {
            match news.expect("the other side takes them") {
                Some(News::Define(definition)) => came.push(*definition),
                other => panic!("only definitions were written: {other:?}"),
            }
        }
    }
    came
}

#[test]
fn a_map_defined_again_replaces_the_one_before() {
    let clock = DescribeOwned::Clock(ClockDefOwned {
        number: ClockNum::new(2),
        key: ClockKey::new(2),
        rate: eventfull_time::Rate::new(Magnitude::pow10(9)),
        resolution: exact_units::MagnitudeOf::new(Magnitude::pow10(-9)),
        origin: ClockOrigin::Boot,
        label: "device".into(),
        owner: [0; 32],
    });
    let map = |b0| {
        DescribeOwned::Map(ClockMapOwned {
            from: ClockNum::new(2),
            to: ClockNum::new(1),
            segments: vec![MapSegment::new(0, None, b0, Ratio64::ONE, 0).expect("a segment")],
        })
    };
    let mut all = made().definitions;
    all.extend([clock.clone(), map(1000)]);
    let bytes: usize = all.iter().map(|d| record(d).len()).sum();
    // no room for another map beside the first
    let limits = Limits {
        definitions: Fixed::new(u32::try_from(bytes).expect("small")),
        ..Limits::DEFAULT
    };
    let mut pair = Pair::new(limits);
    pair.writer.define(&clock).expect("a clock");
    for b0 in [1000, 1001, 1000] {
        pair.writer.define(&map(b0)).expect("the clocks run apart");
        assert_eq!(definitions(&mut pair).last(), Some(&map(b0)), "each arrives");
    }
    pair.writer.define(&map(1000)).expect("the same again");
    assert_eq!(definitions(&mut pair), [], "it changes nothing");
    pair.writer.define(&map(1002)).expect("not sent yet");
    let receiver = begun(limits);
    pair.restart(&[], receiver).expect("goes on");
    all.pop();
    all.push(map(1002));
    assert_eq!(definitions(&mut pair), all, "a new link starts with the last one only");
}

/// What the other side ends the feed for, the author hears at the map, and may go on without it.
#[test]
fn a_map_that_changes_too_often_is_refused_before_it_is_sent() {
    let clock = DescribeOwned::Clock(ClockDefOwned {
        number: ClockNum::new(2),
        key: ClockKey::new(2),
        rate: eventfull_time::Rate::new(Magnitude::pow10(9)),
        resolution: exact_units::MagnitudeOf::new(Magnitude::pow10(-9)),
        origin: ClockOrigin::Boot,
        label: "device".into(),
        owner: [0; 32],
    });
    let map = |b0| {
        let segment = |at: i64| MapSegment::new(at * 1000, Some(at * 1000 + 1000), b0 + at * 1000, Ratio64::ONE, 0).expect("a segment");
        DescribeOwned::Map(ClockMapOwned {
            from: ClockNum::new(2),
            to: ClockNum::new(1),
            segments: (0..8000).map(segment).collect(),
        })
    };
    let mut pair = Pair::new(Limits::DEFAULT);
    pair.writer.define(&clock).expect("a clock");
    let len = record(&map(1)).len();
    let changes = REPLACED_MAPS_MAX.get() as usize / len;
    for shift in [1, 2].into_iter().cycle().take(changes + 1) {
        pair.writer.define(&map(shift)).expect("within the limit");
        definitions(&mut pair);
    }
    let refused = pair.writer.define(&map(3));
    assert!(matches!(refused, Err(WriteError::Refused(_))), "one more: {refused:?}");
    pair.writer.define(&made().definitions[0]).expect("the feed goes on");
    assert!(!definitions(&mut pair).contains(&map(3)), "it was not sent");
}

/// A receiver of the output [RUN] that holds nothing.
fn begun(limits: Limits) -> Receiver {
    let mut receiver = Receiver::new(limits);
    receiver.begin_output(RUN, &[]);
    receiver
}

/// A track whose label turns round the text that follows it.
fn misleading() -> DescribeOwned {
    let DescribeOwned::Track(def) = related() else {
        panic!("a track");
    };
    DescribeOwned::Track(TrackDefOwned { label: "a\u{202e}b".into(), ..def })
}

#[test]
fn an_output_with_a_label_that_misleads_is_refused_and_the_feed_goes_on() {
    let mut pair = Pair::new(Limits::DEFAULT);
    let refused = pair.writer.define(&misleading());
    assert!(matches!(refused, Err(WriteError::Text(_))), "the other side would end the feed: {refused:?}");
    pair.push(0, &[1]).expect("another track");
    pair.read();
    assert_eq!(pair.got.payloads(), [&[1]], "the feed goes on");
}

#[test]
fn inputs_go_with_any_label_and_as_many_tracks_as_were_asked_for() {
    let options = LinkOptions {
        delay_max: Duration::ZERO,
        cut_permille: 0,
        break_permille: 0,
        ..LinkOptions::default()
    };
    let (near, far) = MemoryLink::new(1, options).connect();
    // the limit is on the tracks an output defines
    let limits = Limits { tracks: Count::new(1), ..Limits::DEFAULT };
    let mut writer = FeedWriter::inputs(near, &limits);
    let mut receiver = Receiver::new(limits);
    receiver.begin_inputs(&[EVENTS, IQ, 3].map(|n| Input {
        track: track(n),
        run: RUN,
        first_item: ItemNum::ZERO,
        by_module: false,
    }));
    let mut reader = FeedReader::new(far, receiver);
    let mut definitions = made().definitions;
    definitions.push(misleading());
    for definition in &definitions {
        writer.define(definition).expect("a recording may hold it");
    }
    let mut cx = Context::from_waker(Waker::noop());
    let mut came = Vec::new();
    // each round takes a full link
    for _ in 0..100 {
        if let Poll::Ready(room) = writer.poll_room(&mut cx) {
            room.expect("the link holds");
        }
        while let Poll::Ready(news) = reader.poll_next(&mut cx) {
            match news.expect("the other side takes them") {
                Some(News::Define(definition)) => came.push(*definition),
                other => panic!("only definitions were written: {other:?}"),
            }
        }
    }
    assert_eq!(came, definitions, "each as it was written");
}

#[test]
fn definitions_past_the_limits_of_the_other_side_are_refused() {
    let DescribeOwned::Track(def) = related() else {
        panic!("a track");
    };
    let long = bundle(&[1; 2000]);
    let limits = Limits { definition: Fixed::new(1500), ..Limits::DEFAULT };
    let refused = Pair::new(limits).writer.define(&long);
    assert!(
        matches!(refused, Err(WriteError::Refused(Bad::TooLarge { part: Part::Definition, .. }))),
        "one: {refused:?}"
    );
    let limits = Limits { definitions: Fixed::new(1500), ..Limits::DEFAULT };
    let refused = Pair::new(limits).writer.define(&long);
    assert!(
        matches!(refused, Err(WriteError::Refused(Bad::TooLarge { part: Part::Definition, .. }))),
        "all: {refused:?}"
    );

    let mut pair = Pair::new(Limits { tracks: Count::new(2), ..Limits::DEFAULT });
    let refused = pair.writer.define(&DescribeOwned::Track(def));
    assert!(
        matches!(refused, Err(WriteError::Refused(Bad::TooLarge { part: Part::Tracks, .. }))),
        "a third track: {refused:?}"
    );
    pair.push(0, &[1]).expect("the tracks there are");
    pair.read();
    assert_eq!(pair.got.payloads(), [&[1]], "the feed goes on");
}

#[test]
fn more_definitions_than_a_side_keeps_are_refused() {
    let DescribeOwned::Clock(host) = made().definitions.swap_remove(0) else {
        panic!("the clock is defined first");
    };
    let mut pair = Pair::new(Limits::DEFAULT);
    let clock = |n: u32| {
        let clock = ClockDefOwned {
            number: ClockNum::new(n),
            key: ClockKey::new((1 << 32) | u64::from(n)),
            ..host.clone()
        };
        DescribeOwned::Clock(clock)
    };
    // beside the clock and the two tracks there are
    let most = 4 * u32::try_from(TRACKS_MAX).expect("small") - 3;
    for n in 0..most {
        pair.writer.define(&clock(n + 10)).expect("a clock");
    }
    let refused = pair.writer.define(&clock(most + 10));
    assert!(
        matches!(refused, Err(WriteError::Refused(Bad::TooLarge { part: Part::Definition, .. }))),
        "{refused:?}"
    );
}

#[test]
fn an_epoch_clock_is_followed_by_the_map_to_the_clock_before_it() {
    let DescribeOwned::Clock(host) = made().definitions.swap_remove(0) else {
        panic!("the clock is defined first");
    };
    let epoch = ClockDefOwned {
        number: ClockNum::new(2),
        key: ClockKey::new(2),
        origin: ClockOrigin::Epoch,
        ..host
    };
    let link = DescribeOwned::Map(ClockMapOwned {
        from: ClockNum::new(2),
        to: ClockNum::new(1),
        segments: vec![MapSegment::new(0, None, 5000, Ratio64::ONE, 0).expect("a segment")],
    });
    let mut pair = Pair::new(Limits::DEFAULT);
    pair.writer.define(&DescribeOwned::Clock(epoch)).expect("its map comes next");
    let refused = pair.writer.define(&related());
    assert!(matches!(refused, Err(WriteError::Definition(_))), "a track before that map: {refused:?}");
    pair.writer.define(&link).expect("the map");
    pair.writer.define(&related()).expect("now the track");
    pair.writer.push(track(3), EventRef { relations: &[0, 0], ..instant(0, &[1]) }).expect("an event");
    pair.read();
    assert_eq!(pair.got.payloads(), [&[1]], "the other side took them all");
}

#[test]
fn a_finished_feed_waits_until_the_other_side_took_the_last_frame() {
    let mut pair = Pair::new(Limits::DEFAULT);
    for number in [EVENTS, IQ] {
        pair.writer.end(track(number), &HowOwned::Finished).expect("an end");
    }
    let mut cx = Context::from_waker(Waker::noop());
    assert!(pair.writer.poll_finish(&mut cx).is_pending(), "nothing is taken yet");
    let late = pair.writer.define(&related());
    assert!(matches!(late, Err(WriteError::Stopped)), "nothing follows any more: {late:?}");
    // the link breaks with the end on the way
    pair.resume(&[]).expect("the end is still there");
    assert!(pair.writer.poll_finish(&mut cx).is_pending(), "sent again, not taken yet");
    assert!(!read(&mut pair.reader, &mut cx, &mut pair.got), "the link holds");
    assert!(matches!(pair.writer.poll_finish(&mut cx), Poll::Ready(Ok(()))), "now it is");
    assert_eq!(pair.got.ends.len(), 2, "both ends came");
}

#[test]
fn a_pump_writes_the_end_of_a_track_once() {
    let mut pair = Pair::new(Limits::DEFAULT);
    let end = |how| News::End(EndOwned { track: track(EVENTS), items: ItemNum::ZERO, how });
    // the feed read from says each end again after a resume
    let news = vec![end(HowOwned::Finished), end(HowOwned::Cancelled)];
    let mut script = Script { news: news.into(), closed: true };
    let mut cx = Context::from_waker(Waker::noop());
    let pumped = Pump::default().poll(&mut cx, &mut script, &mut pair.writer);
    assert!(matches!(pumped, Poll::Ready(Ok(()))), "another end would be refused: {pumped:?}");
}

/// A carrier that knows the last waker it was given, and nothing else.
#[derive(Default)]
struct OneWaker(Option<Waker>);

impl Carrier for OneWaker {
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Broken>> {
        self.0 = Some(cx.waker().clone());
        Poll::Pending
    }

    fn send(&mut self, _: FrameOwned) -> Result<(), Broken> {
        // it wakes its task, as a frame that arrives would
        self.0.take().into_iter().for_each(Waker::wake);
        Ok(())
    }

    fn poll_receive(&mut self, cx: &mut Context<'_>) -> Poll<Result<FrameOwned, Broken>> {
        self.0 = Some(cx.waker().clone());
        Poll::Pending
    }

    fn taken(&self) -> u64 {
        0
    }
}

#[test]
fn a_carrier_in_two_halves_wakes_the_tasks_of_both() {
    let (mut reading, mut writing) = halves(OneWaker::default());
    let ((reader, one), (writer, two)) = (Woken::new(), Woken::new());
    assert!(reading.poll_receive(&mut Context::from_waker(&one)).is_pending(), "nothing arrives");
    assert!(writing.poll_ready(&mut Context::from_waker(&two)).is_pending(), "no room");
    writing.send(FrameOwned::Finish).expect("a carrier that takes all");
    assert!(reader.take(), "the task that reads, though the other asked last");
    assert!(writer.take(), "the task that writes");
}

#[test]
fn a_reader_and_a_writer_share_one_carrier() {
    let options = LinkOptions {
        delay_max: Duration::ZERO,
        break_permille: 0,
        ..LinkOptions::default()
    };
    let (near, far) = MemoryLink::new(5, options).connect();
    let mut cx = Context::from_waker(Waker::noop());
    let ends = [near, far].map(|end| {
        let (reading, writing) = halves(end);
        let mut writer = FeedWriter::new(writing, &Limits::DEFAULT);
        made().definitions.iter().for_each(|d| writer.define(d).expect("a definition"));
        let mut reader = FeedReader::new(reading, Receiver::new(Limits::DEFAULT));
        reader.begin_output(RUN, &[]);
        (reader, writer)
    });
    let [(mut reader_a, mut writer_a), (mut reader_b, mut writer_b)] = ends;
    writer_a.push(track(EVENTS), instant(0, &[1])).expect("an event");
    writer_b.push(track(EVENTS), instant(0, &[2])).expect("an event");
    let (mut at_a, mut at_b) = (Got::default(), Got::default());
    for _ in 0..10 {
        assert!(!matches!(writer_a.poll_room(&mut cx), Poll::Ready(Err(_))), "the link holds");
        assert!(!matches!(writer_b.poll_room(&mut cx), Poll::Ready(Err(_))), "the link holds");
        assert!(!read(&mut reader_a, &mut cx, &mut at_a), "the link holds");
        assert!(!read(&mut reader_b, &mut cx, &mut at_b), "the link holds");
    }
    assert_eq!(
        (at_a.payloads(), at_b.payloads()),
        (vec![&[2][..]], vec![&[1][..]]),
        "each got what the other wrote"
    );
}

#[test]
fn a_reader_lets_others_run_within_a_long_block() {
    let options = LinkOptions {
        frames_max: 1000,
        delay_max: Duration::ZERO,
        cut_permille: 0,
        break_permille: 0,
    };
    let (near, far) = MemoryLink::new(1, options).connect();
    let limits = Limits { frame: Fixed::new(1024), ..Limits::DEFAULT };
    let mut writer = FeedWriter::new(near, &limits);
    for definition in made().definitions {
        writer.define(&definition).expect("a definition");
    }
    // more than 200 frames, one item
    let payload = unpackable(200 << 10, 0);
    writer.push(track(EVENTS), instant(0, &payload)).expect("an event");
    let mut quiet = Context::from_waker(Waker::noop());
    assert!(!matches!(writer.poll_room(&mut quiet), Poll::Ready(Err(_))), "the link holds");

    let mut reader = FeedReader::new(far, Receiver::new(limits));
    reader.begin_output(RUN, &[]);
    let (woken, waker) = Woken::new();
    let mut cx = Context::from_waker(&waker);
    let (mut got, mut turns) = (Got::default(), 0);
    while got.events.is_empty() {
        woken.take();
        match reader.poll_next(&mut cx) {
            Poll::Ready(news) => got.add(news.expect("the link holds").expect("the track goes on")),
            Poll::Pending => {
                assert!(woken.take(), "frames are left, so the task has to run again");
                turns += 1;
            }
        }
    }
    assert!(turns >= 2, "200 frames in one poll hold the thread: {turns} turns");
    assert_eq!(got.payloads(), [payload.as_slice()], "the item came");
}

#[test]
fn a_pump_lets_others_run_within_many_news() {
    let mut pair = Pair::new(Limits::DEFAULT);
    let news = (0..200).map(|n| News::Late(Late { track: track(EVENTS), items: n })).collect();
    let mut script = Script { news, closed: true };
    let mut pump = Pump::default();
    let (woken, waker) = Woken::new();
    let mut cx = Context::from_waker(&waker);
    let mut turns = 0;
    loop {
        woken.take();
        match pump.poll(&mut cx, &mut script, &mut pair.writer) {
            Poll::Ready(done) => break done.expect("the feed goes on"),
            Poll::Pending => {
                assert!(woken.take(), "news are left, so the task has to run again");
                turns += 1;
            }
        }
    }
    assert!(turns >= 2, "200 news in one poll hold the thread: {turns} turns");
}
