//! Banks of digital signals between stores: every level at every tick is the one that was written (FEED-11).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use eventfull_core::{KeepRule, KeepWindow};
use eventfull_feed::{Begin, LevelsBatch, News, ReadItems as _, Source as _, WriteItems as _};
use eventfull_feed_api::{Gap, GapCause, HowOwned, Limits, Next, WantedOwned};
use eventfull_feed_store::{FeedEnd, LevelsRefused, SourceError, StoreReader, StoreSink, StoreSource, StoreTrack};
use eventfull_store::{
    BankChain, BankOptions, BankWriter, Behind, CloseAs, MEMORY_BYTES_MIN, MemoryBound, Pressure, Store, StoreOptions, StoreWriter,
};
use eventfull_time::Tick;
use exact_units::{Bytes, Fixed, Nanos};
use shrink_wrap::prelude::UNib32;
use ww_tape::bank::{LevelsDefOwned, SignalDefOwned, SignalLevels};
use ww_tape::levels::{GapCause as TapeCause, LevelBuf, Planes};
use ww_tape::{ItemNum, ItemsOwned, TrackDefOwned, TrackKindOwned, TrackNum};

use crate::feed::DELAY_MAX;
use crate::made::memory;
use crate::source::{Reads, add, instants, recorder, sent};

const SIGNALS: usize = 5;
/// The wires of each signal
const WIDTHS: [u32; SIGNALS] = [1, 1, 8, 33, 64];
const NUMBER: u32 = 7;

/// A bank on clock 1.
fn def(number: u32, name: &str) -> TrackDefOwned {
    let signal = |width: &u32| SignalDefOwned {
        width: UNib32(*width),
        levels: SignalLevels::Two,
        type_name: String::new(),
        value_names: UNib32(0),
    };
    TrackDefOwned {
        items: ItemsOwned::RawBytes,
        kind: TrackKindOwned::Levels(LevelsDefOwned {
            signals: WIDTHS.iter().map(signal).collect(),
            scopes: vec![],
            names: vec![],
            value_names: vec![],
            early: 0,
        }),
        ..instants(number, name)
    }
}

/// What a bank did: the level of each signal from each tick on, None where it is not known.
#[derive(Debug, Clone, Default, PartialEq)]
struct Story {
    steps: [BTreeMap<i64, Option<u64>>; SIGNALS],
    known_to: i64,
}

impl Story {
    fn set(&mut self, signal: usize, tick: i64, level: Option<u64>) {
        self.steps[signal].remove(&tick);
        if self.level(signal) != level {
            self.steps[signal].insert(tick, level);
        }
    }

    fn level(&self, signal: usize) -> Option<u64> {
        self.steps[signal].values().next_back().copied().flatten()
    }

    fn lose(&mut self) {
        (0..SIGNALS).for_each(|signal| self.set(signal, self.known_to, None));
    }

    fn add(&mut self, batch: &LevelsBatch) {
        assert!(batch.from.0 >= self.known_to, "no time comes twice");
        let mut room = LevelBuf::default();
        for (number, signal) in (0..).zip(0..SIGNALS) {
            let start = batch.start.level(number, &mut room).map(|l| l.value[0]);
            self.set(signal, batch.from.0, start);
        }
        for run in &batch.runs {
            let signal = usize::try_from(run.signal).expect("small");
            for (tick, level) in run.changes.changes().iter() {
                self.set(signal, tick, Some(level.value[0]));
            }
            if let Some((at, _)) = run.gap {
                self.set(signal, at.0, None);
            }
        }
        self.known_to = batch.to.0;
    }

    fn take(&mut self, news: &News) {
        match news {
            News::Levels(batch) => self.add(batch),
            News::Gap(gap) => {
                assert_eq!(gap.items, 0, "a gap of a bank counts nothing");
                self.lose();
            }
            News::Mark(mark) => self.known_to = mark.until.0,
            News::Define(_) | News::End(_) => {}
            other => panic!("not of a bank: {other:?}"),
        }
    }

    fn of(news: &[News]) -> Self {
        let mut story = Self::default();
        for news in news {
            story.take(news);
        }
        story
    }

    /// What `signals` of it do.
    fn only(&self, signals: &[usize]) -> Self {
        let mut all = self.clone();
        for signal in (0..SIGNALS).filter(|s| !signals.contains(s)) {
            all.steps[signal].clear();
        }
        all
    }
}

struct Random(u64);

impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) % n
    }

    fn small(&mut self, n: i64) -> i64 {
        self.below(n.unsigned_abs()).cast_signed()
    }
}

/// A bank being written, and what is true of it.
struct Writing {
    writer: StoreWriter,
    bank: BankWriter,
    track: StoreTrack,
    story: Story,
}

impl Writing {
    fn begin(store: &Store) -> Self {
        Self::begin_with(store, BankOptions::default())
    }

    fn begin_with(store: &Store, options: BankOptions) -> Self {
        let mut writer = recorder(store, "recorder");
        let def = def(1, "bank");
        let bank = writer.add_bank_track(&def, Tick(0), options).expect("a bank");
        let track = sent(&writer, NUMBER, &def);
        Self { writer, bank, track, story: Story::default() }
    }

    fn push(&mut self, signal: usize, tick: i64, level: u64) {
        let number = u32::try_from(signal).expect("small");
        self.bank.push(number, &[tick], Planes::of_value(&[level])).expect("in order");
        self.story.set(signal, tick, Some(level));
    }

    fn advance(&mut self, to: i64) {
        self.bank.advance(Tick(to)).expect("in order");
        self.story.known_to = to;
    }

    /// Something that a writer does.
    fn step(&mut self, random: &mut Random) {
        let from = self.story.known_to;
        match random.below(12) {
            0 => self.bank.seal().expect("a chunk"),
            1 if from > 0 => {
                self.story.lose();
                let at = from + 1 + random.small(40);
                let cause = [TapeCause::NOT_RECORDED, TapeCause::LOST][usize::try_from(random.below(2)).expect("small")];
                self.bank.restart(Tick(at), cause).expect("later");
                self.story.known_to = at;
            }
            _ => {
                let to = from + 1 + random.small(60);
                for (number, signal) in (0..).zip(0..SIGNALS) {
                    let mut ticks: Vec<i64> = (0..random.below(5)).map(|_| from + random.small(to - from)).collect();
                    ticks.sort_unstable();
                    for tick in &ticks {
                        let level = random.below(u64::MAX) >> (64 - WIDTHS[signal]);
                        self.push(signal, *tick, level);
                    }
                    if random.below(15) == 0 {
                        let at = ticks.last().copied().unwrap_or(from);
                        self.bank.gap(number, Tick(at), TapeCause::LOST).expect("in order");
                        self.story.set(signal, at, None);
                    }
                }
                self.advance(to);
            }
        }
    }

    fn close(self) -> (Story, StoreTrack) {
        let Self { mut writer, mut bank, track, story } = self;
        bank.seal().expect("the last chunk");
        drop(bank);
        writer.close(CloseAs::Closed).expect("it closes");
        (story, track)
    }
}

fn read(reader: &mut StoreReader) -> Vec<News> {
    let mut cx = Context::from_waker(Waker::noop());
    let mut news = Vec::new();
    while let Poll::Ready(read) = reader.poll_next(&mut cx) {
        match read.expect("the store reads") {
            Some(next) => news.push(next),
            None => break,
        }
    }
    news
}

fn reader(store: &Arc<Store>, track: StoreTrack) -> StoreReader {
    StoreReader::new(store, &[track], Pressure::Everything).expect("a reader")
}

/// A bank sent while it is written, over links that break at random: what arrives, what the store's own reader gives and what a
/// copy of it holds are all what was written.
fn live(seed: u64) {
    let mut random = Random(seed);
    let (store, other) = (memory(), memory());
    let mut w = Writing::begin(&store);
    let limits = if seed.is_multiple_of(3) {
        Limits {
            block: Fixed::new(4096),
            frame: Fixed::new(512),
            unpacked: Fixed::new(1 << 16),
            ..Limits::DEFAULT
        }
    } else {
        Limits::DEFAULT
    };
    let mut reads = Reads::with(&store, vec![w.track], Pressure::Everything, limits);
    let mut here = reader(&store, w.track);
    let mut sink = StoreSink::for_app(recorder(&other, "copy"), &reads.inputs).expect("a sink");
    let (mut arrived, mut in_process) = (vec![], vec![]);
    let mut now = Duration::ZERO;
    let steps = 60;
    for step in 0..=steps {
        if step < steps {
            w.step(&mut random);
        }
        now += DELAY_MAX * u32::try_from(random.below(3)).expect("small");
        let frames = if random.below(3) == 0 {
            usize::try_from(random.below(6)).expect("small")
        } else {
            usize::MAX
        };
        arrived.extend(reads.frames(frames, now));
        if random.below(6) == 0 {
            reads.resume();
        }
        if random.below(3) == 0 {
            in_process.extend(read(&mut here));
        }
    }
    // a pause at the very end would be told to nobody
    let end = w.story.known_to;
    w.push(0, end, 1);
    w.advance(end + 10);
    let (story, track) = w.close();
    arrived.extend(reads.all(now + DELAY_MAX));
    in_process.extend(read(&mut here));
    assert_eq!(Story::of(&arrived), story, "seed {seed}: over the feed");
    assert_eq!(Story::of(&in_process), story, "seed {seed}: in the process");
    assert!(
        matches!(arrived.last(), Some(News::End(end)) if end.how == HowOwned::Finished),
        "seed {seed}: its end"
    );
    assert_eq!(Story::of(&read(&mut reader(&store, track))), story, "seed {seed}: read from the closed run");

    for news in &arrived {
        write(&mut sink, news);
    }
    let copy = StoreTrack { run: sink.writer().id(), ..track };
    sink.close(FeedEnd::Finished).expect("the copy closes");
    assert_eq!(Story::of(&read(&mut reader(&other, copy))), story, "seed {seed}: the copy");
}

/// Has `sink` take `news` of a bank.
fn write(sink: &mut StoreSink, news: &News) {
    match news {
        News::Define(d) => sink.define(d).expect("a definition"),
        News::Levels(batch) => sink.push_levels(batch).expect("a batch that follows"),
        News::Gap(gap) => sink.gap(*gap).expect("a gap"),
        News::Mark(mark) => sink.mark(mark.track, mark.until).expect("a mark"),
        News::End(end) => sink.end(end.track, &end.how).expect("an end"),
        other => panic!("not of a bank: {other:?}"),
    }
}

#[test]
fn a_bank_arrives_as_it_was_written() {
    (0..150).for_each(live);
}

/// A bank whose signal 0 toggles at each of ten ticks, from tick 0 to 100, with the levels of the others said once.
fn toggling(store: &Store) -> Writing {
    let mut w = Writing::begin(store);
    (1..SIGNALS).for_each(|signal| w.push(signal, 0, 1));
    for i in 0..10 {
        w.push(0, i * 10, u64::from(i % 2 == 0));
    }
    w.advance(100);
    w
}

#[test]
fn open_changes_wait_no_longer_than_asked() {
    let store = memory();
    let mut w = toggling(&store);
    let mut reads = Reads::new(&store, vec![w.track]);
    assert_eq!(Story::of(&reads.all(Duration::ZERO)), Story::default(), "they may still become a chunk");
    assert_eq!(reads.sender.wake_at(), Some(DELAY_MAX));
    let mut news = reads.all(DELAY_MAX);
    assert_eq!(Story::of(&news), w.story, "the time is over");
    // nothing changes: only how far it is known is said
    w.advance(200);
    reads.all(DELAY_MAX);
    let quiet = reads.all(DELAY_MAX * 2);
    assert!(matches!(quiet.as_slice(), [News::Mark(mark)] if mark.until == Tick(200)), "{quiet:?}");
    news.extend(quiet);
    assert_eq!(Story::of(&news), w.story);
}

#[test]
fn a_bank_and_an_events_track_of_one_run_come_both() {
    let store = memory();
    let mut w = toggling(&store);
    let def = instants(2, "events");
    let mut events = add(&mut w.writer, &def);
    (0..30).for_each(|i| events.push(Tick(i), Tick(i), 0, &i.to_le_bytes()).expect("an event"));
    let mut reads = Reads::new(&store, vec![w.track, sent(&w.writer, 2, &def)]);
    drop(events);
    let (story, _) = w.close();
    let news = reads.all(DELAY_MAX);
    assert_eq!(crate::source::arrived(&news, 2), (0..30).collect::<Vec<_>>());
    let bank: Vec<News> = news.into_iter().filter(|n| n.track().is_some_and(|t| t.get() == NUMBER)).collect();
    assert_eq!(Story::of(&bank), story);
}

#[test]
fn only_the_signals_wanted_are_sent() {
    let store = memory();
    let w = toggling(&store);
    let want = |track: u32, signals: Vec<u32>| vec![WantedOwned { track: TrackNum::new(track), signals }];
    let mut reads = Reads::new(&store, vec![w.track]);
    let begin = |wanted| Begin {
        go_on: vec![],
        limits: Limits::DEFAULT,
        delay_max: Duration::ZERO,
        wanted,
    };
    reads.sender.begin(&begin(want(NUMBER, vec![0, 3]))).expect("signals it has");
    let (story, track) = w.close();
    assert_eq!(Story::of(&reads.all(DELAY_MAX)), story.only(&[0, 3]), "the others are not known");
    let mut source = StoreSource::new(Arc::clone(&store), vec![track], Pressure::Everything);
    source.inputs().expect("its inputs");
    let why = source.begin(&begin(want(NUMBER, vec![5]))).expect_err("there are 5");
    assert!(matches!(why, SourceError::Levels { why: LevelsRefused::Wanted(_), .. }), "{why:?}");
    let why = source.begin(&begin(want(3, vec![0]))).expect_err("no such track");
    assert!(matches!(why, SourceError::Levels { why: LevelsRefused::Wanted(_), .. }), "{why:?}");
}

#[test]
fn a_time_that_is_not_known_or_was_not_attached_is_refused() {
    let store = memory();
    let w = toggling(&store);
    let refused = |from: Option<i64>, known_to: i64| {
        let track = StoreTrack { known_to: from.map(Tick), ..w.track };
        let mut source = StoreSource::new(Arc::clone(&store), vec![track], Pressure::Everything);
        source.inputs().expect("its inputs");
        let next = Next {
            track: track.number,
            item: ItemNum::ZERO,
            known_to: Some(Tick(known_to)),
        };
        source.begin(&Begin {
            go_on: vec![next],
            limits: Limits::DEFAULT,
            delay_max: Duration::ZERO,
            wanted: vec![],
        })
    };
    refused(None, 100).expect("all that is known");
    let why = refused(None, 101).expect_err("it is known up to 100");
    assert!(
        matches!(why, SourceError::Levels { why: LevelsRefused::Past { known_to: Some(Tick(100)), .. }, .. }),
        "{why:?}"
    );
    refused(Some(50), 50).expect("where it was attached");
    let why = refused(Some(50), 49).expect_err("it goes back");
    assert!(matches!(why, SourceError::Levels { why: LevelsRefused::Before { .. }, .. }), "{why:?}");
}

#[test]
fn a_bank_goes_on_at_the_tick_asked_for() {
    let store = memory();
    let mut w = toggling(&store);
    w.bank.seal().expect("a chunk");
    let track = StoreTrack { known_to: Some(Tick(45)), ..w.track };
    let news = read(&mut reader(&store, track));
    let Some(News::Levels(batch)) = news.iter().find(|n| matches!(n, News::Levels(_))) else {
        panic!("levels: {news:?}");
    };
    assert_eq!((batch.from, batch.to), (Tick(45), Tick(100)));
    assert_eq!(
        batch.start.level(0, &mut LevelBuf::default()).expect("known").value,
        [1],
        "the level in force there"
    );
    assert_eq!(batch.runs.len(), 1);
    assert_eq!(batch.runs[0].changes.ticks(), [50, 60, 70, 80, 90]);
}

#[test]
fn a_bank_whose_start_was_dropped_says_so_and_states_its_levels() {
    let bound = MemoryBound::dropping(MEMORY_BYTES_MIN);
    let store = Arc::new(Store::memory(StoreOptions::deterministic(), bound).expect("a memory store"));
    let mut w = Writing::begin(&store);
    let mut reads = Reads::new(&store, vec![w.track]);
    w.push(0, 0, 1);
    w.advance(10);
    let first = reads.all(DELAY_MAX);
    let mut random = Random(1);
    // far more than the store keeps, while nothing is read
    while store.evicted(w.track.run, w.track.id).is_empty() {
        let from = w.story.known_to;
        let ticks: Vec<i64> = (from..from + 4096).collect();
        let levels: Vec<u64> = ticks.iter().map(|_| random.below(u64::MAX)).collect();
        w.bank.push(4, &ticks, Planes::of_value(&levels)).expect("in order");
        w.bank.advance(Tick(from + 4096)).expect("in order");
        w.story.known_to = from + 4096;
    }
    drop(first);
    let news = reads.all(DELAY_MAX * 2);
    let of_bank: Vec<&News> = news.iter().filter(|n| n.track().is_some()).collect();
    let at = of_bank
        .iter()
        .position(|n| matches!(n, News::Gap(Gap { cause: GapCause::MemoryLimit, items: 0, .. })));
    let Some(News::Levels(batch)) = at.and_then(|at| of_bank.get(at + 1)) else {
        panic!("a gap, then levels");
    };
    assert_eq!(batch.start.level(0, &mut LevelBuf::default()).expect("known").value, [1], "it is still high");
}

#[test]
fn a_bank_whose_start_a_keep_rule_let_go_of_says_so_and_states_its_levels() {
    let store = memory();
    let options = BankOptions { chain: BankChain::Pieces, ..BankOptions::default() };
    let mut w = Writing::begin_with(&store, options);
    store.set_current(w.track.run).expect("a run of the store");
    let window = KeepWindow { age: Some(Nanos::new(1000)), bytes: None };
    let rule = KeepRule::new(window, Bytes::new(1), Bytes::new(64 << 20));
    assert_eq!(
        store.set_keep_rule(None, (w.track.run, w.track.id), rule).expect("a rule").kept_by,
        None,
        "it takes effect"
    );
    w.push(0, 3, 1);
    w.push(2, 3, 7);
    let mut reads = Reads::new(&store, vec![w.track]);
    // signal 2 counts on, and nothing is read until the start is long gone
    for chunk in 1..3000 {
        w.push(2, chunk * 10 + 3, chunk.unsigned_abs() % 200 + 8);
        w.advance(chunk * 10 + 10);
        w.bank.seal().expect("a chunk");
    }
    let holes = store.dropped_by_rules(w.track.run, w.track.id);
    let dropped_to = holes.first().expect("the rule let go of the start").span.end();
    let news = reads.all(DELAY_MAX * 2);
    let of_bank: Vec<&News> = news.iter().filter(|n| matches!(n, News::Gap(_) | News::Levels(_))).collect();
    let [News::Gap(gap), News::Levels(batch), ..] = of_bank.as_slice() else {
        panic!("a gap, then levels: {:?}", of_bank.first());
    };
    assert_eq!((gap.cause, gap.items), (GapCause::MemoryLimit, 0), "what the rule let go of is not missing");
    assert_eq!(batch.from, dropped_to, "what is left begins where the hole ends");
    let level = |signal| batch.start.level(signal, &mut LevelBuf::default()).map(|l| l.value[0]);
    assert_eq!(level(0), Some(1), "it went high before the hole and nothing changed it");
    assert_eq!(level(1), None, "nobody ever said its level");
    let end = Story::of(&news);
    assert_eq!((end.level(2), end.known_to), (w.story.level(2), w.story.known_to), "up to the newest");
}

#[test]
fn a_pause_is_told_as_one() {
    let store = memory();
    let mut w = toggling(&store);
    w.bank.restart(Tick(500), TapeCause::NOT_RECORDED).expect("later");
    w.push(0, 510, 1);
    w.advance(520);
    let (_, track) = w.close();
    let news = read(&mut reader(&store, track));
    let causes: Vec<_> = news.iter().filter_map(|n| if let News::Gap(gap) = n { Some(gap.cause) } else { None }).collect();
    assert_eq!(causes, [GapCause::NotRecorded]);
}

#[test]
fn a_slow_reader_in_real_time_goes_on_near_the_newest_tick() {
    let store = memory();
    let mut w = toggling(&store);
    let pressure = Pressure::RealTime { behind_max: Behind::Ticks(1000) };
    let mut reads = Reads::with(&store, vec![w.track], pressure, Limits::DEFAULT);
    reads.all(Duration::ZERO);
    assert_eq!(Story::of(&reads.all(DELAY_MAX)), w.story, "it is up to date");
    for i in 1..100 {
        w.push(0, i * 1000, u64::from(i % 2 == 0));
        w.advance(i * 1000 + 1);
    }
    let mut news = reads.all(DELAY_MAX * 3);
    news.extend(reads.all(DELAY_MAX * 4));
    assert!(news.iter().any(|n| matches!(n, News::Gap(gap) if gap.cause == GapCause::FellBehind)), "{news:?}");
    let last = Story::of(&news);
    assert_eq!((last.known_to, last.level(0)), (99_001, Some(0)));
}
