//! A bank of digital signals arrives with its levels, and goes on by its time (FEED-11).

use crate::TakeOne as _;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use eventfull_feed::{
    BankLevels, Begin, CutLimits, CutPart, Cutter, Fault, FeedReader, FeedWriter, LevelsBatch, LevelsRun, LinkOptions, Look, MemoryEnd,
    MemoryLink, Misuse, News, ReadError, ReadItems as _, Receiver, TrackForm, TrackShape, WantedError, WriteError, WriteItems as _, Wrong,
};
use eventfull_feed_api::{
    Bad, BlockPartOwned, EndOwned, FrameOwned, Gap, GapCause, HowOwned, Input, Limits, Mark, Next, Position, RunId, WantedOwned,
};
use eventfull_signal::{GapCause as Unknown, Levels, Strength};
use eventfull_time::Tick;
use exact_units::Fixed;
use shrink_wrap::prelude::UNib32;
use ww_tape::bank::{LevelsDefOwned, SignalDefOwned, SignalLevels};
use ww_tape::levels::LevelBuf;
use ww_tape::{DescribeOwned, ItemNum, TrackDefOwned, TrackKindOwned, TrackNum};

use crate::made::{made, record, track};

const RUN: RunId = RunId { record: [5; 16], nonce: 2 };
pub(crate) const BANK: u32 = 1;
/// The wires of each signal of the bank, and the levels they take
const SIGNALS: [(u32, SignalLevels); 4] = [
    (1, SignalLevels::Two),
    (8, SignalLevels::Four),
    (70, SignalLevels::Nine),
    (16, SignalLevels::Two),
];

/// The levels of a signal: its value, which wires are X or Z, which weak. None where it is not known.
type Level = Option<(Vec<u64>, Vec<u64>, Vec<u64>)>;

fn definition(signals: &[(u32, SignalLevels)]) -> DescribeOwned {
    let DescribeOwned::Track(def) = made().definitions.swap_remove(1) else {
        panic!("the events track is defined second");
    };
    let signal = |(width, levels): &(u32, SignalLevels)| SignalDefOwned {
        width: UNib32(*width),
        levels: *levels,
        type_name: String::new(),
        value_names: UNib32(0),
    };
    DescribeOwned::Track(TrackDefOwned {
        number: track(BANK),
        items: ww_tape::ItemsOwned::RawBytes,
        kind: TrackKindOwned::Levels(LevelsDefOwned {
            signals: signals.iter().map(signal).collect(),
            scopes: vec![],
            names: vec![],
            value_names: vec![],
            early: 0,
        }),
        ..def
    })
}

/// The definition of the bank that the tests use.
pub(crate) fn definition_of_bank() -> DescribeOwned {
    definition(&SIGNALS)
}

fn definitions() -> [DescribeOwned; 2] {
    [made().definitions.swap_remove(0), definition(&SIGNALS)]
}

fn form() -> TrackForm {
    TrackForm::read(&record(&definition(&SIGNALS))).expect("a track that a feed carries")
}

fn unknown() -> BankLevels {
    let TrackShape::Levels(shape) = form().shape else {
        panic!("the definition is of a bank");
    };
    BankLevels::unknown(shape)
}

fn levels(level: &Level) -> Option<Levels<'_>> {
    let (value, other, weak) = level.as_ref()?;
    Some(Levels {
        value,
        other: Some(other),
        strength: Some(Strength { weak, special: &[0, 0][..weak.len()] }),
    })
}

#[expect(clippy::unnecessary_wraps, reason = "a level that is known")]
fn owned(levels: Levels<'_>) -> Level {
    let zeros = || vec![0; levels.value.len()];
    let other = levels.other.map_or_else(zeros, <[u64]>::to_vec);
    Some((levels.value.to_vec(), other, levels.strength.map_or_else(zeros, |s| s.weak.to_vec())))
}

struct Random(u64);

impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) % n
    }

    /// A level that signal `signal` takes.
    #[expect(clippy::unnecessary_wraps, reason = "a level that is known")]
    fn level(&mut self, signal: usize) -> Level {
        let (width, set) = SIGNALS[signal];
        let mut plane = |on: bool| -> Vec<u64> {
            let words = usize::try_from(width.div_ceil(64)).expect("small");
            let masks = (0..words).map(|w| if w == 0 && width >= 64 { u64::MAX } else { (1 << (width % 64)) - 1 });
            masks.map(|mask| if on { self.below(u64::MAX) & mask } else { 0 }).collect()
        };
        let value = plane(true);
        // no wire is weak and X or Z at once here: W is its own level
        let (other, weak) = (plane(set != SignalLevels::Two), plane(set == SignalLevels::Nine));
        let weak = weak.iter().zip(&other).map(|(w, o)| w & !o).collect();
        Some((value, other, weak))
    }
}

/// What a bank did, by signal: the level from each tick on.
#[derive(Debug, Default, PartialEq)]
struct Story {
    steps: [BTreeMap<i64, Level>; 4],
    known_to: i64,
}

impl Story {
    fn level(&self, signal: usize) -> Level {
        self.steps[signal].values().next_back().cloned().flatten()
    }

    /// The last thing that `signal` does at `tick` counts.
    fn set(&mut self, signal: usize, tick: i64, level: Level) {
        self.steps[signal].remove(&tick);
        if self.level(signal) != level {
            self.steps[signal].insert(tick, level);
        }
    }

    fn lose(&mut self, tick: i64) {
        (0..4).for_each(|signal| self.set(signal, tick, None));
    }

    fn add(&mut self, batch: &LevelsBatch) {
        assert!(batch.from < batch.to, "a batch has a length");
        let mut room = LevelBuf::default();
        for signal in 0..4 {
            let at = u32::try_from(signal).expect("small");
            self.set(signal, batch.from.0, batch.start.level(at, &mut room).and_then(owned));
        }
        for run in &batch.runs {
            let signal = usize::try_from(run.signal).expect("small");
            for (i, tick) in run.changes.ticks().iter().enumerate() {
                assert!((batch.from.0..batch.to.0).contains(tick), "a change at {tick} is within its batch");
                self.set(signal, *tick, run.changes.level(i).and_then(owned));
            }
            if let Some((at, _)) = run.gap {
                self.set(signal, at.0, None);
            }
        }
        self.known_to = batch.to.0;
    }
}

/// What the other side made of a feed.
#[derive(Debug, Default)]
struct Got {
    story: Story,
    changes: u64,
    /// The batches and marks that said something
    said: usize,
    end: Option<u64>,
}

impl Got {
    fn add(&mut self, news: News) {
        match news {
            News::Define(_) => {}
            News::Levels(batch) => {
                assert_eq!(batch.first_item.get(), self.changes, "the changes follow on");
                self.changes += u64::try_from(batch.len()).expect("small");
                self.story.add(&batch);
                self.said += 1;
            }
            News::Gap(gap) => {
                assert_eq!(gap.items, 0, "a gap of a bank counts nothing");
                self.story.lose(self.story.known_to);
            }
            News::Mark(mark) => {
                assert!(mark.until.0 > self.story.known_to, "a mark says something new");
                self.story.known_to = mark.until.0;
                self.said += 1;
            }
            News::End(end) => self.end = Some(end.items.get()),
            other => panic!("not of a bank: {other:?}"),
        }
    }
}

/// A batch from `from` to `to` after `story`, which then has it too.
fn batch(random: &mut Random, story: &mut Story, from: i64, to: i64) -> LevelsBatch {
    let mut start = unknown();
    for signal in 0..4 {
        start.set(u32::try_from(signal).expect("small"), levels(&story.level(signal)));
    }
    let mut runs = vec![];
    for (number, signal) in (0_u32..).zip(0..4) {
        let words = usize::try_from(SIGNALS[signal].0.div_ceil(64)).expect("small");
        let mut ticks: Vec<i64> = (0..random.below(6))
            .map(|_| from + i64::try_from(random.below((to - from).unsigned_abs())).expect("small"))
            .collect();
        ticks.sort_unstable();
        let mut run = LevelsRun::new(number, words);
        for tick in ticks {
            if random.below(12) == 0 {
                run.gap = Some((Tick(tick), Unknown::Lost));
                story.set(signal, tick, None);
                runs.push(std::mem::replace(&mut run, LevelsRun::new(number, words)));
            } else {
                let level = random.level(signal);
                run.changes.push(tick, levels(&level).expect("a level"));
                story.set(signal, tick, level);
            }
        }
        if !run.changes.is_empty() {
            runs.push(run);
        }
    }
    story.known_to = to;
    LevelsBatch {
        track: track(BANK),
        first_item: ItemNum::ZERO,
        from: Tick(from),
        to: Tick(to),
        start,
        runs,
    }
}

fn bank_gap(first_item: u64, cause: GapCause) -> Gap {
    Gap {
        track: track(BANK),
        first_item: ItemNum::new(first_item),
        items: 0,
        cause,
    }
}

fn begin(limits: Limits, go_on: Vec<Next>) -> Begin {
    Begin { go_on, limits, delay_max: Duration::ZERO, wanted: vec![] }
}

fn writer(near: MemoryEnd, limits: &Limits) -> FeedWriter<MemoryEnd> {
    let mut writer = FeedWriter::new(near, limits);
    for d in &definitions() {
        writer.define(d).expect("a definition");
    }
    writer
}

/// Reads all that is there; whether the link broke.
fn read(reader: &mut FeedReader<MemoryEnd>, cx: &mut Context<'_>, got: &mut Got) -> bool {
    loop {
        match reader.poll_next(cx) {
            Poll::Ready(Ok(Some(news))) => got.add(news),
            Poll::Ready(Err(ReadError::Broken(_))) => return true,
            Poll::Ready(Err(e)) => panic!("the receiver refused: {e:?}"),
            Poll::Ready(Ok(None)) | Poll::Pending => return false,
        }
    }
}

/// A bank written over a link that breaks: how often it did.
fn over_a_bad_link(seed: u64) -> u32 {
    let mut random = Random(seed);
    let limits = if seed.is_multiple_of(2) {
        Limits::DEFAULT
    } else {
        Limits {
            block: Fixed::new(4096),
            frame: Fixed::new(1024),
            unpacked: Fixed::new(1 << 16),
            ..Limits::DEFAULT
        }
    };
    let link = MemoryLink::new(seed, LinkOptions { break_permille: 30, ..LinkOptions::default() });
    let (near, far) = link.connect();
    let mut writer = writer(near, &limits);
    let mut reader = FeedReader::new(far, Receiver::new(limits));
    reader.begin_output(RUN, &[]);
    let (mut want, mut got, mut breaks) = (Story::default(), Got::default(), 0);
    let mut cx = Context::from_waker(Waker::noop());
    let (mut left, mut at) = (40, 0);
    for _ in 0..100_000 {
        let mut broken = false;
        if left > 0 && random.below(3) == 0 {
            left -= 1;
            let to = at + 1 + i64::try_from(random.below(50)).expect("small");
            match random.below(8) {
                0 => {
                    writer.gap(bank_gap(0, GapCause::NotRecorded)).expect("a gap");
                    want.lose(at);
                }
                1 | 2 => {
                    writer.mark(track(BANK), Tick(to)).expect("a mark");
                    want.known_to = to;
                    at = to;
                }
                _ => {
                    writer.push_levels(&batch(&mut random, &mut want, at, to)).expect("a batch");
                    at = to;
                }
            }
            if left == 0 {
                writer.end(track(BANK), &HowOwned::Finished).expect("an end");
            }
        }
        let polled = if left == 0 {
            writer.poll_finish(&mut cx)
        } else {
            writer.poll_room(&mut cx)
        };
        match polled {
            Poll::Ready(Ok(())) if left == 0 => {
                assert_eq!(got.story, want, "seed {seed}");
                assert_eq!(got.end, Some(got.changes), "seed {seed}: the end counts what came");
                return breaks;
            }
            Poll::Ready(Err(WriteError::Broken(_))) => broken = true,
            Poll::Ready(Ok(())) | Poll::Pending => {}
            Poll::Ready(Err(e)) => panic!("seed {seed}: refused: {e:?}"),
        }
        if read(&mut reader, &mut cx, &mut got) || broken {
            breaks += 1;
            let (a, b) = link.connect();
            let go_on = reader.resume_output(b, RUN, &[]);
            writer.resume(a, &begin(limits, go_on)).expect("all that was not taken is kept");
        } else if let Some(at) = link.next_arrival() {
            link.advance_to(at);
        }
    }
    panic!("seed {seed}: the feed stands still");
}

#[test]
fn a_bank_arrives_once_over_a_link_that_breaks() {
    let breaks: u32 = (0..200).map(over_a_bad_link).sum();
    assert!(breaks > 100, "the links broke {breaks} times: too few to show anything");
}

/// A receiver of the output with the bank defined.
fn receiver(limits: Limits) -> Receiver {
    let mut r = Receiver::new(limits);
    r.begin_output(RUN, &[]);
    redefine(&mut r);
    r
}

fn redefine(r: &mut Receiver) {
    for bytes in definitions().iter().map(record) {
        let len = Fixed::new(u32::try_from(bytes.len()).expect("small"));
        let define = eventfull_feed_api::DefinePartOwned { at: Fixed::new(0), len, bytes };
        r.take_one(FrameOwned::Define(define)).expect("a definition that is right");
    }
}

/// A batch in which signal 0 is at the level `first`, then toggles at each of `ticks`.
pub(crate) fn toggles(from: i64, to: i64, first: u64, ticks: &[i64]) -> LevelsBatch {
    let mut start = unknown();
    start.set(0, Some(Levels::of_bits(&[first])));
    let mut run = LevelsRun::new(0, 1);
    for (i, tick) in (1..).zip(ticks) {
        run.changes.push(*tick, Levels::of_bits(&[(first + i) % 2]));
    }
    let runs = if ticks.is_empty() { vec![] } else { vec![run] };
    LevelsBatch {
        track: track(BANK),
        first_item: ItemNum::ZERO,
        from: Tick(from),
        to: Tick(to),
        start,
        runs,
    }
}

/// The one block of `batch`, in one frame, its first change numbered `first_item`.
fn frame(batch: LevelsBatch, first_item: u64) -> BlockPartOwned {
    let mut cutter = Cutter::new(CutLimits::of(&Limits::DEFAULT));
    let batch = LevelsBatch { first_item: ItemNum::new(first_item), ..batch };
    let mut cut = cutter.levels(&form(), batch, None).expect("a batch that cuts");
    let (Some(CutPart::Block(block)), true) = (cut.pop(), cut.is_empty()) else {
        panic!("one block");
    };
    let len = Fixed::new(u32::try_from(block.bytes.len()).expect("small"));
    BlockPartOwned {
        track: track(BANK),
        first_item: block.first_item,
        at: Fixed::new(0),
        len,
        bytes: block.bytes.to_vec(),
    }
}

fn take(r: &mut Receiver, batch: LevelsBatch, first_item: u64) -> Result<Option<News>, Fault> {
    r.take_one(FrameOwned::Block(frame(batch, first_item)))
}

fn mark(until: i64) -> FrameOwned {
    FrameOwned::Mark(Mark { track: track(BANK), until: Tick(until) })
}

/// The ticks at which signal 0 changes in `news`, with its first and last tick.
fn changes(news: Option<News>) -> (i64, i64, Vec<i64>) {
    let Some(News::Levels(batch)) = news else {
        panic!("levels: {news:?}");
    };
    let ticks = batch.runs.iter().flat_map(|r| r.changes.ticks().iter().copied()).collect();
    (batch.from.0, batch.to.0, ticks)
}

#[test]
fn blocks_that_leave_a_hole_or_go_back_are_refused() {
    let defined = || {
        let mut r = receiver(Limits::DEFAULT);
        take(&mut r, toggles(10, 20, 0, &[12]), 0).expect("the first may start anywhere");
        r
    };
    let refused = |first_item, from| take(&mut defined(), toggles(from, from + 5, 1, &[]), first_item).expect_err("refused").why;
    assert!(matches!(refused(1, 21), Wrong::Mismatch(_)), "a hole nobody spoke of");
    assert!(matches!(refused(1, 19), Wrong::Order), "what came before");
    assert!(matches!(refused(2, 20), Wrong::OutOfPlace { .. }), "another number");
    let mut r = defined();
    r.take_one(mark(30)).expect("a mark");
    assert!(
        matches!(take(&mut r, toggles(25, 40, 1, &[]), 1).expect_err("refused").why, Wrong::Order),
        "before the mark"
    );
    let mut r = defined();
    r.take_one(FrameOwned::Gap(bank_gap(1, GapCause::SourceLost))).expect("a gap");
    take(&mut r, toggles(99, 120, 1, &[]), 1).expect("later, behind a gap");
    let counts = Gap { items: 1, ..bank_gap(1, GapCause::SourceLost) };
    assert!(matches!(defined().take_one(FrameOwned::Gap(counts)).expect_err("refused").why, Wrong::Mismatch(_)));
}

#[test]
fn hostile_blocks_are_refused() {
    let good = frame(toggles(10, 20, 0, &[12, 15]), 0);
    // any byte turned over: the checksums see it, and nothing is taken
    for at in 0..good.bytes.len() {
        let mut bad = good.clone();
        bad.bytes[at] ^= 0x10;
        receiver(Limits::DEFAULT).take_one(FrameOwned::Block(bad)).expect_err("a broken block");
    }
    // a bank of other signals under the same track
    let other = definition(&[(1, SignalLevels::Two), (9, SignalLevels::Two)]);
    let other = TrackForm::read(&record(&other)).expect("a bank");
    let TrackShape::Levels(shape) = &other.shape else {
        panic!("a bank");
    };
    let start = BankLevels::unknown(Arc::clone(shape));
    let batch = LevelsBatch { start, runs: vec![], ..toggles(0, 5, 0, &[]) };
    let cut = Cutter::new(CutLimits::of(&Limits::DEFAULT)).levels(&other, batch, None).expect("it cuts");
    let [CutPart::Block(block)] = cut.as_slice() else {
        panic!("one block");
    };
    let len = Fixed::new(u32::try_from(block.bytes.len()).expect("small"));
    let lie = BlockPartOwned { len, bytes: block.bytes.to_vec(), ..good.clone() };
    receiver(Limits::DEFAULT).take_one(FrameOwned::Block(lie)).expect_err("another bank");
    // a small block that unpacks to more than the other side takes
    let ticks: Vec<i64> = (0..30_000).collect();
    let large = frame(toggles(0, 30_000, 0, &ticks), 0);
    assert!(large.bytes.len() < 10_000, "it is {} bytes", large.bytes.len());
    let limits = Limits { unpacked: Fixed::new(1 << 16), ..Limits::DEFAULT };
    let why = receiver(limits).take_one(FrameOwned::Block(large)).expect_err("too large").why;
    assert!(matches!(why, Wrong::Frame(Bad::TooLarge { at_most: 65_536, .. })), "{why:?}");
}

#[test]
fn what_happens_where_a_block_ends_waits_for_the_next_one() {
    let mut r = receiver(Limits::DEFAULT);
    let end = take(&mut r, toggles(0, 10, 0, &[4, 10]), 0).expect("a block");
    assert_eq!(changes(end), (0, 10, vec![4]), "more of tick 10 may come");
    let next = take(&mut r, toggles(10, 20, 0, &[10, 15]), 2).expect("the next");
    assert_eq!(changes(next), (10, 20, vec![10, 10, 15]), "both blocks' changes at tick 10");
    take(&mut r, toggles(20, 30, 0, &[30]), 4).expect("a block");
    assert_eq!(changes(r.take_one(mark(40)).expect("a mark")), (30, 40, vec![30]), "nothing more of tick 30 came");
    // held back when the link breaks: it comes again
    take(&mut r, toggles(40, 50, 1, &[50]), 5).expect("a block");
    assert_eq!(
        r.begin_output(RUN, &[]),
        [Next {
            track: track(BANK),
            item: ItemNum::new(5),
            known_to: Some(Tick(50))
        }]
    );
    redefine(&mut r);
    let again = take(&mut r, toggles(50, 60, 1, &[50]), 5).expect("from there");
    assert_eq!(changes(again), (50, 60, vec![50]));
}

#[test]
fn what_happens_where_a_block_ends_comes_before_a_gap_or_an_end() {
    let at_the_end = || {
        let mut r = receiver(Limits::DEFAULT);
        let first = take(&mut r, toggles(0, 10, 0, &[4, 10]), 0).expect("a block");
        assert_eq!(changes(first), (0, 10, vec![4]));
        r
    };
    let mut r = at_the_end();
    let mut said = r.take(FrameOwned::Gap(bank_gap(2, GapCause::SourceLost))).expect("a gap");
    assert_eq!(said.len(), 2, "both at once: a caller cannot take one of them for all");
    assert_eq!(changes(said.next()), (10, 11, vec![10]), "the last tick");
    assert!(matches!(said.next(), Some(News::Gap(_))), "then the gap");
    assert!(said.is_empty(), "once");
    // the source goes on right there: that tick is not given a second time
    let next = take(&mut r, toggles(10, 20, 1, &[12]), 2).expect("a block behind the gap");
    assert_eq!(changes(next), (11, 20, vec![12]));
    // the same change again after a new link
    let mut r = at_the_end();
    assert_eq!(r.take(FrameOwned::Gap(bank_gap(2, GapCause::SourceLost))).expect("a gap").count(), 2);
    r.begin_output(RUN, &[]);
    redefine(&mut r);
    assert!(take(&mut r, toggles(10, 10, 0, &[10]), 2).expect("it comes again").is_none(), "it was given");
    let told = r.take_one(mark(30)).expect("a mark");
    let Some(News::Levels(batch)) = &told else {
        panic!("the levels behind the gap: {told:?}")
    };
    assert_eq!(owned(batch.start.level(0, &mut LevelBuf::default()).expect("known")).expect("known").0, [1]);
    assert_eq!(changes(told), (11, 30, vec![]));

    let mut r = at_the_end();
    let end = EndOwned {
        track: track(BANK),
        items: ItemNum::new(2),
        how: HowOwned::Finished,
    };
    let mut said = r.take(FrameOwned::End(end)).expect("an end");
    assert_eq!(changes(said.next()), (10, 11, vec![10]), "the last tick");
    assert!(matches!(said.next(), Some(News::End(_))), "then the end");
}

#[test]
fn a_gap_is_news_once_and_a_mark_does_not_end_it() {
    let mut r = receiver(Limits::DEFAULT);
    take(&mut r, toggles(0, 10, 0, &[]), 0).expect("a block");
    let gap = |r: &mut Receiver| r.take_one(FrameOwned::Gap(bank_gap(0, GapCause::MemoryLimit))).expect("a gap");
    assert!(matches!(gap(&mut r), Some(News::Gap(_))));
    assert!(gap(&mut r).is_none(), "said already");
    assert!(matches!(r.take_one(mark(50)).expect("a mark"), Some(News::Mark(_))));
    assert!(gap(&mut r).is_none(), "it still is");
    take(&mut r, toggles(70, 80, 0, &[]), 0).expect("its levels are stated again, later");
    assert!(matches!(gap(&mut r), Some(News::Gap(_))), "another one");
}

/// A writer and its reader over a link that holds.
struct Pair {
    link: MemoryLink,
    writer: FeedWriter<MemoryEnd>,
    reader: FeedReader<MemoryEnd>,
    got: Got,
}

impl Pair {
    fn new() -> Self {
        let options = LinkOptions {
            delay_max: Duration::ZERO,
            cut_permille: 0,
            break_permille: 0,
            ..LinkOptions::default()
        };
        let link = MemoryLink::new(1, options);
        let (near, far) = link.connect();
        let mut reader = FeedReader::new(far, Receiver::new(Limits::DEFAULT));
        reader.begin_output(RUN, &[]);
        Self {
            link,
            writer: writer(near, &Limits::DEFAULT),
            reader,
            got: Got::default(),
        }
    }

    fn run(&mut self) {
        let mut cx = Context::from_waker(Waker::noop());
        for _ in 0..50 {
            assert!(!matches!(self.writer.poll_room(&mut cx), Poll::Ready(Err(_))), "the feed goes on");
            assert!(!read(&mut self.reader, &mut cx, &mut self.got), "the link holds");
        }
    }

    fn resume(&mut self, change: impl FnOnce(&mut Begin)) -> Result<(), WriteError> {
        let (near, far) = self.link.connect();
        let mut begin = begin(Limits::DEFAULT, self.reader.resume_output(far, RUN, &[]));
        change(&mut begin);
        self.writer.resume(near, &begin)
    }
}

#[test]
fn a_restart_between_a_mark_and_a_block_loses_nothing() {
    // the reader goes on
    let mut p = Pair::new();
    p.writer.push_levels(&toggles(0, 10, 0, &[3])).expect("a batch");
    p.writer.mark(track(BANK), Tick(25)).expect("a mark");
    p.run();
    p.resume(|begin| {
        let next = Next {
            track: track(BANK),
            item: ItemNum::new(1),
            known_to: Some(Tick(25)),
        };
        assert_eq!(begin.go_on, [next], "it goes on at the mark");
    })
    .expect("it goes on");
    p.writer.push_levels(&toggles(25, 30, 1, &[26])).expect("a batch");
    p.run();
    let ticks: Vec<i64> = p.got.story.steps[0].keys().copied().collect();
    assert_eq!((ticks, p.got.story.known_to, p.got.changes), (vec![0, 3, 26], 30, 2));
    // a new writer, as of an input whose source was started again, goes on where the reader says
    let mut r = Receiver::new(Limits::DEFAULT);
    let input = Input {
        track: track(BANK),
        run: RUN,
        first_item: ItemNum::ZERO,
        by_module: false,
    };
    r.begin_inputs(&[input]);
    redefine(&mut r);
    take(&mut r, toggles(0, 10, 0, &[3]), 0).expect("a block");
    r.take_one(mark(25)).expect("a mark");
    let position = Position {
        track: track(BANK),
        run: RUN,
        next_item: ItemNum::new(1),
        known_to: Some(Tick(25)),
    };
    assert_eq!(r.begin_inputs(&[input]), [position]);
    redefine(&mut r);
    assert_eq!(changes(take(&mut r, toggles(25, 30, 1, &[26]), 1).expect("a block")), (25, 30, vec![26]));
    r.take_one(FrameOwned::End(EndOwned {
        track: track(BANK),
        items: ItemNum::new(2),
        how: HowOwned::Finished,
    }))
    .expect("the end");
}

#[test]
fn a_time_that_was_never_sent_or_is_gone_is_named() {
    let ask = |p: &mut Pair, known_to: Option<i64>| {
        p.resume(|begin| {
            begin.go_on = known_to
                .map(|t| Next { track: track(BANK), item: ItemNum::ZERO, known_to: Some(Tick(t)) })
                .into_iter()
                .collect();
        })
    };
    let sent = || {
        let mut p = Pair::new();
        p.writer.push_levels(&toggles(0, 10, 0, &[])).expect("a batch");
        p.writer.push_levels(&toggles(10, 20, 0, &[])).expect("a batch");
        p.run();
        p
    };
    assert!(matches!(ask(&mut sent(), Some(21)), Err(WriteError::AheadInTime { asked: Tick(21), .. })));
    assert!(matches!(ask(&mut sent(), Some(5)), Err(WriteError::GoneInTime { asked: Some(Tick(5)), .. })));
    assert!(matches!(ask(&mut sent(), None), Err(WriteError::GoneInTime { asked: None, .. })));
}

#[test]
fn only_the_signals_wanted_come() {
    let want = |signals: Vec<u32>, of: u32| WantedOwned { track: track(of), signals };
    let mut p = Pair::new();
    p.resume(|begin| begin.wanted = vec![want(vec![1, 3], BANK)]).expect("signals it has");
    let (mut random, mut story) = (Random(7), Story::default());
    for at in 0..20 {
        p.writer.push_levels(&batch(&mut random, &mut story, at * 50, at * 50 + 50)).expect("a batch");
    }
    p.run();
    assert_eq!(p.got.story.steps[1], story.steps[1]);
    assert_eq!(p.got.story.steps[3], story.steps[3]);
    for signal in [0, 2] {
        assert!(p.got.story.steps[signal].is_empty(), "signal {signal} was not wanted, so it is not known");
    }
    let refused = p.resume(|begin| begin.wanted = vec![want(vec![1, 4], BANK)]);
    let past = WantedError::NoSignal { track: track(BANK), signal: 4, signals: 4 };
    assert!(matches!(refused, Err(WriteError::Wanted(e)) if e == past), "past the last signal");
    let events = TrackForm::read(&record(&made().definitions[1])).expect("events");
    assert_eq!(events.check_wanted(&[0]), Err(WantedError::NoBank(track(BANK))), "a track that is no bank");
}

#[test]
fn a_chunk_goes_as_it_is_or_from_a_tick_on() {
    let chunk = frame(toggles(0, 100, 0, &[10, 50, 90]), 7).bytes;
    let mut cutter = Cutter::new(CutLimits::of(&Limits::DEFAULT));
    let mut cut = |from: i64, wanted: Option<&[u32]>| {
        let cut = cutter
            .levels_chunk(&form(), (ItemNum::new(40), Tick(from)), &chunk, wanted, Look::Items)
            .expect("it cuts");
        let [CutPart::Block(block)] = cut.as_slice() else {
            panic!("one block: {cut:?}");
        };
        assert_eq!((block.first_item, block.known_to), (ItemNum::new(40), Some(Tick(100))));
        (block.bytes.to_vec(), block.next_item.get())
    };
    assert_eq!(cut(0, None), (chunk.clone(), 43), "the bytes are the same");
    assert_eq!(cut(50, None).1, 42, "the change at tick 50 is part of it");
    assert_eq!(cut(0, Some(&[1])).1, 40, "nothing of signal 1");
}

#[test]
fn a_batch_that_does_not_fit_is_refused() {
    let mut p = Pair::new();
    p.writer.push_levels(&toggles(0, 10, 0, &[3])).expect("a batch");
    let misuse = |batch: LevelsBatch, p: &mut Pair| match p.writer.push_levels(&batch) {
        Err(WriteError::Track { why, .. }) => why,
        other => panic!("not refused: {other:?}"),
    };
    assert_eq!(misuse(toggles(11, 20, 1, &[]), &mut p), Misuse::Order, "a hole");
    assert_eq!(misuse(toggles(9, 20, 1, &[]), &mut p), Misuse::Order, "what came before");
    assert_eq!(misuse(toggles(10, 20, 1, &[20]), &mut p), Misuse::Order, "a change at its end");
    assert_eq!(misuse(toggles(10, 10, 1, &[]), &mut p), Misuse::Order, "no time at all");
    let counts = Gap { items: 2, ..bank_gap(1, GapCause::Damaged) };
    assert!(matches!(p.writer.gap(counts), Err(WriteError::Track { why: Misuse::Gap, .. })));
    let _: TrackNum = track(BANK);
}

#[test]
fn a_tick_sent_again_behind_a_gap_leaves_no_hole_in_the_numbers() {
    let mut r = receiver(Limits::DEFAULT);
    take(&mut r, toggles(0, 10, 0, &[4, 10]), 0).expect("a block");
    let gap = FrameOwned::Gap(bank_gap(2, GapCause::SourceLost));
    assert_eq!(r.take(gap.clone()).expect("a gap").count(), 2, "the change at tick 10, then the gap");
    let next = r.begin_output(RUN, &[]);
    assert_eq!((next[0].item, next[0].known_to), (ItemNum::new(2), Some(Tick(10))), "where it goes on");
    redefine(&mut r);
    // the source sends the change at tick 10 again, as its third, and one more
    let batch = take(&mut r, toggles(10, 20, 0, &[10, 12]), 2).expect("a block behind the gap");
    let Some(News::Levels(batch)) = batch else {
        panic!("levels: {batch:?}")
    };
    assert_eq!(
        (batch.first_item, batch.len()),
        (ItemNum::new(2), 1),
        "the change at tick 12 follows the two before"
    );
    let end = EndOwned {
        track: track(BANK),
        items: ItemNum::new(4),
        how: HowOwned::Finished,
    };
    let end = r.take(FrameOwned::End(end)).expect("an end").next();
    assert!(
        matches!(&end, Some(News::End(end)) if end.items == ItemNum::new(3)),
        "three changes were given: {end:?}"
    );
}
