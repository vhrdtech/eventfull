//! A module that puts out what the steps say, and what its sink took.

use std::collections::{BTreeMap, VecDeque};
use std::convert::Infallible;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use eventfull_core::RunId;
use eventfull_feed::{
    BankLevels, EventBatch, EventItems, LevelsBatch, LevelsRun, News, Pump, PumpError, ReadItems, SampleBatch, SampleFlags, SampleValues,
    TrackForm, TrackShape,
};
use eventfull_feed_api::{EndOwned, Gap, GapCause, HowOwned, Input, Late, Mark};
use eventfull_feed_store::{FeedEnd, FeedNumbers, ItemRefused, SinkError, StoreSink, StoreTrack};
use eventfull_signal::{GapCause as BankGap, Levels};
use eventfull_store::Store;
use eventfull_store::describe::{clock_to_tape, track_def_id};
use eventfull_time::{ClockKey, Tick};
use exact_units::Bytes;
use shrink_wrap::SerializeShrinkWrapOwned as _;
use ww_tape::levels::LevelBuf;
use ww_tape::samples::Scalar;
use ww_tape::{
    ClockDefOwned, ClockMapOwned, ClockNum, DescribeOwned, ElementDesc, ItemNum, Magnitude, MapSegment, Ratio64, SampleShape, SeriesGrid,
    TrackDefOwned, TrackNum,
};

use super::project::{DEVICES, Project, RECORDED_NAME, clock, device, run_of, track_def};
use super::read::{Maybe, Reader, Took, Written, check, pieces, read_now};
use super::steps::{Cause, End, Ends, Kind, Loses, Many, Owner, Payload, Recording, Said, Segments, Step, TickAt, Whose};

/// The most a module may write: under what a store in memory holds, and over the 16 MiB of replaced maps that the store
/// takes.
const WRITTEN_MAX: Bytes<u64> = Bytes::new(24 << 20);

/// Segments of a large map, and the ticks of each.
const SEGMENTS: i64 = 2048;
const SEGMENT_TICKS: i64 = 16;

/// Bytes of a large payload.
const LARGE: usize = 32 << 10;

/// Up to this many pieces the whole output is read again after each step.
const READ_AGAIN_MAX: usize = 512;

/// The row of an origin that tells of late items, not of items left out.
const LATE_ROW: &str = "late";

/// Gives a sink the news it holds. After them it is not at its end: more may come.
struct OneByOne(VecDeque<News>);

impl ReadItems for OneByOne {
    type Error = Infallible;

    fn poll_next(&mut self, _: &mut Context<'_>) -> Poll<Result<Option<News>, Infallible>> {
        self.0.pop_front().map_or(Poll::Pending, |news| Poll::Ready(Ok(Some(news))))
    }
}

/// Gives all of `news` to `sink` through `pump`.
pub(super) fn give(pump: &mut Pump, sink: &mut StoreSink, news: Vec<News>) -> Result<(), SinkError> {
    let mut said = OneByOne(news.into());
    let mut cx = Context::from_waker(Waker::noop());
    while !said.0.is_empty() {
        match pump.poll(&mut cx, &mut said, sink) {
            Poll::Pending => {}
            Poll::Ready(Ok(())) => break,
            Poll::Ready(Err(PumpError::Write(refused))) => return Err(refused),
            Poll::Ready(Err(PumpError::Read(never))) => match never {},
        }
    }
    Ok(())
}

/// Where a track of the module stands.
struct Going {
    def: TrackDefOwned,
    kind: Kind,
    /// The number of the next item
    next: u64,
    /// The start of the last item
    last: Option<i64>,
    mark: Option<i64>,
    /// The grid of the last samples
    grid: Option<SeriesGrid>,
    /// The level of the signal of a bank; None where it is not known
    level: Option<u8>,
    /// A bank had a gap since its last levels
    in_gap: bool,
    /// How many items came too late, as said last
    late_items: u64,
    ended: bool,
}

/// A run that a module puts out.
pub(super) struct Module {
    pub run: RunId,
    /// None once the run is closed
    sink: Option<StoreSink>,
    pump: Pump,
    sources: Vec<Input>,
    clocks: BTreeMap<u8, ClockDefOwned>,
    tracks: BTreeMap<u8, Going>,
    took: Took,
    maybe: Maybe,
    /// Why the sink ended the feed
    pub refused: Option<String>,
    /// Goes on where it is over each [Step::Break]
    reader: Option<Reader>,
    /// How many maps came, so that none is the one before
    maps: i64,
}

impl Module {
    pub fn begin(project: &Project, name: &str) -> Self {
        let writer = project.begin(name);
        let (run, sources) = (writer.id(), project.inputs());
        let sink = StoreSink::for_module(writer, &sources).expect("a sink for a module").with_bytes_max(WRITTEN_MAX);
        Self {
            run,
            sink: Some(sink),
            pump: Pump::default(),
            sources,
            clocks: BTreeMap::new(),
            tracks: BTreeMap::new(),
            took: Took::default(),
            maybe: Maybe::default(),
            refused: None,
            reader: None,
            maps: 0,
        }
    }

    /// The tracks that the run has, each under its number.
    pub fn sent(&self) -> Vec<StoreTrack> {
        let tracks = self.tracks.values().map(|t| StoreTrack {
            number: t.def.number,
            run: self.run,
            id: track_def_id(&t.def),
            first_item: ItemNum::ZERO,
            known_to: None,
        });
        tracks.collect()
    }

    /// Whether `track` is one of events.
    pub fn is_events(&self, track: TrackNum) -> bool {
        self.tracks.values().any(|t| t.def.number == track && t.kind == Kind::Events)
    }

    /// Does `step` where it is one of the module, or of those who read it. Whether it did something.
    pub fn step(&mut self, step: Step, project: &Project) -> bool {
        match step {
            Step::Read => self.read(project),
            Step::Break => {
                let tracks = self.sent();
                self.reader = Some(match self.reader.take() {
                    Some(reader) => reader.attach_again(&project.store, tracks),
                    None => Reader::attach(&project.store, tracks),
                });
            }
            _ if self.sink.is_none() => return false,
            _ => {
                let Some(news) = self.news(step, project) else {
                    return false;
                };
                self.say(step, &news);
            }
        }
        true
    }

    fn read(&mut self, project: &Project) {
        let tracks = self.sent();
        let reader = self.reader.get_or_insert_with(|| Reader::attach(&project.store, tracks));
        reader.read();
    }

    /// Gives `news` of `step` to the sink. A refusal closes the run.
    ///
    /// Panics where the sink refuses for the order of the items: that is kept here.
    fn say(&mut self, step: Step, news: &News) {
        let sink = self.sink.as_mut().expect("the run is open");
        match give(&mut self.pump, sink, vec![news.clone()]) {
            Ok(()) => {
                self.took.take(news);
                self.note(step, news);
            }
            Err(refused) => {
                let wrong = matches!(&refused, SinkError::Item { why: ItemRefused::Order, .. });
                assert!(!wrong, "{step:?} keeps the order of its track, and is refused: {refused}");
                if let Some(track) = news.track() {
                    let pieces = pieces(news);
                    self.maybe = Maybe { track: track.get(), pieces };
                }
                let why = refused.to_string();
                assert!(!why.is_empty(), "the refusal of {step:?} says why");
                self.close(FeedEnd::Stopped { why: &why });
                self.refused = Some(why);
            }
        }
    }

    /// Closes the run, whatever came. Nothing happens to one that is closed.
    pub fn close(&mut self, end: FeedEnd<'_>) {
        let Some(sink) = self.sink.take() else {
            return;
        };
        let closed = sink.close(end).expect("a run closes, whatever came");
        assert_eq!(closed.id, self.run, "the run that was closed");
    }

    /// Panics unless what the store says of the run is what the sink took.
    pub fn check(&self, project: &Project) {
        project.check_definitions("the output of the module", self.run, &self.sources);
        let pieces: usize = self.took.tracks.values().map(Vec::len).sum();
        if self.sink.is_none() || pieces <= READ_AGAIN_MAX {
            self.compare("a reader of the run", &read_now(&project.store, &self.sent()));
        }
        for sent in self.sent() {
            self.check_numbers(project, sent);
        }
    }

    /// Panics unless `got` is what the sink took.
    pub fn compare(&self, who: &str, got: &Took) {
        let written = if self.sink.is_some() { Written::Open } else { Written::Closed };
        check(who, got, &self.took, &self.maybe, written);
    }

    fn check_numbers(&self, project: &Project, sent: StoreTrack) {
        let numbers = FeedNumbers::read(&project.store, self.run, sent.id).expect("the numbers of a fed track");
        if let Some(source) = numbers.source() {
            let known = source == self.run || self.sources.iter().any(|i| run_of(i.run) == source);
            assert!(known, "track {} has the numbers of a run that is no input: {source:?}", sent.number.get());
        }
    }

    /// What is left to check of a closed run: the reader of the live output has everything, and the run says what it lacks.
    pub fn check_closed(&mut self, project: &Project) {
        assert!(self.sink.is_none(), "the run is closed");
        if let Some(mut reader) = self.reader.take() {
            // what the project says now, and what a reader hears that was there before
            reader.read();
            let mut reader = reader.attach_again(&project.store, self.sent());
            reader.read();
            assert!(reader.finished, "every track of a closed run ends");
            self.compare("the reader of the live output", &reader.took);
        }
        let described = project.store.described(self.run).expect("the run has definitions");
        for (track, id) in self.sent().iter().map(|s| (s.number.get(), s.id)) {
            let left_out = self.took.left_out(track);
            if left_out == 0 {
                continue;
            }
            let rows = described.track_origins.get(&id).map(Vec::as_slice).unwrap_or_default();
            let mut others = rows.iter().filter(|(name, _)| name != LATE_ROW);
            let said = others.any(|(_, value)| value.split(|c: char| !c.is_ascii_digit()).any(|n| n == left_out.to_string()));
            assert!(said, "track {track} lacks {left_out} items, and its origin does not say so: {rows:?}");
        }
    }

    /// What `step` says; None where a receiver would not let it through.
    fn news(&mut self, step: Step, project: &Project) -> Option<News> {
        match step {
            Step::Clock { number, whose, said } => {
                let def = clock_to_tape(u32::from(number), &said_clock(whose, said));
                let known = self.clocks.get(&number).is_some_and(|known| *known != def);
                (!known).then(|| define(DescribeOwned::Clock(def)))
            }
            Step::Map { from, to, ahead, segments } => self.map((from, to), ahead, segments),
            Step::Track { number, clock, kind, owner } => {
                let known = self.tracks.contains_key(&number) || !self.clocks.contains_key(&clock);
                (!known).then(|| define(DescribeOwned::Track(self.def((number, clock), kind, owner, project))))
            }
            Step::Restart { track } => Some(News::Restart(TrackNum::new(u32::from(track)))),
            Step::Events { track, at, count, ends, payload } => {
                let going = self.any(track).filter(|t| t.kind == Kind::Events)?;
                going.events(at, count, (ends, payload))
            }
            Step::Samples { track, at, count } => self.any(track).filter(|t| t.kind == Kind::Series)?.samples(at, count),
            Step::Levels { track, at, count, lose } => self.any(track).filter(|t| t.kind == Kind::Bank)?.levels(at, count, lose),
            Step::Gap { track, items, cause } => self.any(track)?.gap(items, cause),
            Step::Mark { track, until } => self.any(track)?.marked(until),
            Step::Late { track, items } => self.any(track)?.late(items),
            Step::End { track, how } => self.any(track).map(|t| t.end(how)),
            Step::Hide { .. } | Step::Read | Step::Break | Step::Reopen | Step::Repeat { .. } => None,
        }
    }

    /// Keeps where the feed stands after `news` of `step` was taken.
    fn note(&mut self, step: Step, news: &News) {
        if let News::Define(definition) = news {
            match (step, definition.as_ref()) {
                (Step::Clock { number, .. }, DescribeOwned::Clock(def)) => {
                    self.clocks.insert(number, def.clone());
                }
                (Step::Track { number, kind, .. }, DescribeOwned::Track(def)) => {
                    self.tracks.insert(number, Going::new(def.clone(), kind));
                }
                _ => {}
            }
            return;
        }
        let Some(going) = self.tracks.values_mut().find(|t| Some(t.def.number) == news.track()) else {
            return;
        };
        match news {
            News::Events(batch) => {
                going.next += length(batch.items.len());
                going.last = batch.items.starts.last().copied();
            }
            News::Samples(batch) => {
                going.next += length(batch.len());
                going.grid = Some(batch.grid);
                going.last = batch.grid.tick(Ratio64::ONE, ItemNum::new(going.next - 1));
            }
            News::Levels(batch) => {
                going.next += length(batch.len());
                going.mark = Some(batch.to.0);
                going.in_gap = false;
                let end = batch.levels_at_end();
                let level = end.level(0, &mut LevelBuf::default()).and_then(|level| level.value.first().copied());
                going.level = level.map(|level| u8::try_from(level).expect("a level of eight wires"));
            }
            News::Gap(gap) => {
                going.next += gap.items;
                going.in_gap = going.kind == Kind::Bank;
                going.level = None;
            }
            News::Mark(mark) => going.mark = Some(mark.until.0),
            News::Late(late) => going.late_items = late.items,
            News::End(_) => going.ended = true,
            News::Define(_) | News::Restart(_) => {}
        }
    }

    /// The map that `step` says, one tick nearer to 0 with each that came before.
    fn map(&mut self, (from, to): (u8, u8), ahead: TickAt, segments: Segments) -> Option<News> {
        if from == to || !self.clocks.contains_key(&from) || !self.clocks.contains_key(&to) {
            return None;
        }
        let ahead = ahead.tick();
        let ahead = if ahead > 0 { ahead - self.maps } else { ahead + self.maps };
        self.maps += 1;
        let count = match segments {
            Segments::One => 1,
            Segments::Many => SEGMENTS,
        };
        let mut all = Vec::new();
        for i in 0..count {
            let from = i * SEGMENT_TICKS;
            let until = (i + 1 < count).then_some(from + SEGMENT_TICKS);
            // past the last tick there is no more to say
            let Some(at) = ahead.checked_add(from) else { break };
            all.push(MapSegment::new(from, until, at, Ratio64::ONE, 0)?);
        }
        Some(define(DescribeOwned::Map(ClockMapOwned {
            from: ClockNum::new(u32::from(from)),
            to: ClockNum::new(u32::from(to)),
            segments: all,
        })))
    }

    fn def(&self, (number, clock): (u8, u8), kind: Kind, owner: Owner, project: &Project) -> TrackDefOwned {
        let made = format!("made {number}");
        let name = if number == 4 { RECORDED_NAME } else { &made };
        let owner = match owner {
            Owner::None => [0; 32],
            Owner::Own => self.run.to_tape().0,
            Owner::Input1 => project.run_of(Recording::One).to_tape().0,
            Owner::Input2 => project.run_of(Recording::Two).to_tape().0,
            Owner::Stranger => RunId { record: [7; 16], nonce: 7 }.to_tape().0,
        };
        TrackDefOwned { owner, ..track_def(number, name, clock, kind) }
    }

    /// Track `number`, which has not ended.
    fn any(&self, number: u8) -> Option<&Going> {
        self.tracks.get(&number).filter(|t| !t.ended)
    }
}

impl Going {
    fn new(def: TrackDefOwned, kind: Kind) -> Self {
        Self {
            def,
            kind,
            next: 0,
            last: None,
            mark: None,
            grid: None,
            level: None,
            in_gap: false,
            late_items: 0,
            ended: false,
        }
    }

    /// `at`, or the first tick after it that is not before the last item or the mark.
    fn first_tick(&self, at: TickAt) -> i64 {
        let least = self.last.max(self.mark).unwrap_or(i64::MIN);
        at.tick().max(least)
    }

    fn gap(&self, items: Many, cause: Cause) -> Option<News> {
        let is_bank = self.kind == Kind::Bank;
        if is_bank && self.in_gap {
            // a receiver says it once
            return None;
        }
        Some(News::Gap(Gap {
            track: self.def.number,
            first_item: ItemNum::new(self.next),
            items: if is_bank { 0 } else { many(items, self.next)? },
            cause: match cause {
                Cause::FellBehind => GapCause::FellBehind,
                Cause::Removed => GapCause::Removed,
                Cause::Damaged => GapCause::Damaged,
            },
        }))
    }

    /// A mark at `until`, where that is after the one before.
    fn marked(&self, until: TickAt) -> Option<News> {
        let until = until.tick();
        let on = self.mark.is_none_or(|mark| until > mark);
        on.then_some(News::Mark(Mark { track: self.def.number, until: Tick(until) }))
    }

    /// `items` more that came too late, said as the total.
    fn late(&self, items: Many) -> Option<News> {
        let items = self.late_items + many(items, self.late_items)?;
        Some(News::Late(Late { track: self.def.number, items }))
    }

    fn end(&self, how: End) -> News {
        News::End(EndOwned {
            track: self.def.number,
            items: ItemNum::new(self.next),
            how: match how {
                End::Finished => HowOwned::Finished,
                End::Cancelled => HowOwned::Cancelled,
                End::Failed => HowOwned::Failed("the module says so".into()),
            },
        })
    }

    fn events(&self, at: TickAt, count: u8, (ends, payload): (Ends, Payload)) -> Option<News> {
        self.next.checked_add(u64::from(count))?;
        let from = self.first_tick(at);
        let mut items = EventItems::default();
        for i in 0..count {
            let start = from.saturating_add(i64::from(i));
            let fill = small(self.next.wrapping_add(u64::from(i)));
            let length = match payload {
                Payload::Byte => 1,
                Payload::Large => LARGE,
            };
            items.starts.push(start);
            items.ends.push(match ends {
                Ends::AtStart => start,
                Ends::Soon => start.saturating_add(5),
                Ends::AtMax => i64::MAX,
            });
            items.flags.push(u32::from(fill % 3));
            items.payload.resize(items.payload.len() + length, fill);
            items.lengths.push(u32::try_from(length).expect("a small payload"));
        }
        Some(News::Events(EventBatch {
            track: self.def.number,
            first_item: ItemNum::new(self.next),
            items,
        }))
    }

    /// `count` changes of the first signal of a bank, the first at `at` or as early as it goes on. They start where the bank is
    /// known up to, or at the first change behind a gap.
    fn levels(&self, at: TickAt, count: u8, lose: Loses) -> Option<News> {
        self.next.checked_add(u64::from(count))?;
        let first = self.first_tick(at);
        // the last tick is none of a bank: nothing could say that it is known
        let last = first.saturating_add(i64::from(count) - 1).min(i64::MAX - 1);
        let from = self.mark.filter(|_| !self.in_gap).unwrap_or(first);
        if last < first || first == i64::MAX {
            return None;
        }
        let TrackShape::Levels(shape) = TrackForm::read(&record(&self.def)).expect("a definition of a bank").shape else {
            return None;
        };
        let mut start = BankLevels::unknown(shape);
        let level = self.level.map(|level| [u64::from(level)]);
        start.set(0, level.as_ref().map(|level| Levels::of_bits(level)));
        let mut run = LevelsRun::new(0, 1);
        let held = self.level;
        let mut is = held;
        for (i, tick) in (0..u64::from(count)).zip(first..=last) {
            // one that is no level before it
            let level = small(self.next.wrapping_add(i)) ^ u8::from(is == Some(small(self.next.wrapping_add(i))));
            run.changes.push(tick, Levels::of_bits(&[u64::from(level)]));
            is = Some(level);
        }
        if lose == Loses::Yes {
            run.gap = Some((Tick(last), BankGap::Lost));
        }
        Some(News::Levels(LevelsBatch {
            track: self.def.number,
            first_item: ItemNum::new(self.next),
            from: Tick(from),
            to: Tick(last + 1),
            start,
            runs: vec![run],
        }))
    }

    /// Samples on a grid that starts at `at` where that leaves a gap in time, else on the grid before. The grid may have no
    /// tick for the last of them: a sink is told so by no receiver, and must refuse them itself.
    fn samples(&self, at: TickAt, count: u8) -> Option<News> {
        self.next.checked_add(u64::from(count))?;
        let from = self.first_tick(at);
        let apart = self.last.is_none_or(|last| ww_tape::series::is_gap(Ratio64::ONE, last, from));
        let grid = match self.grid {
            Some(grid) if !apart => grid,
            _ => SeriesGrid::start(self.next, from, Magnitude::ONE),
        };
        let first_tick = grid.tick(Ratio64::ONE, ItemNum::new(self.next))?;
        if self.mark.is_some_and(|mark| first_tick < mark) {
            return None;
        }
        let values: Vec<i16> = (0..count).map(|i| i16::from(small(self.next.wrapping_add(u64::from(i))))).collect();
        Some(News::Samples(SampleBatch {
            track: self.def.number,
            first_item: ItemNum::new(self.next),
            first_tick,
            grid,
            shape: SampleShape::new(ElementDesc::of_scalar(Scalar::I16, 1), 1),
            values: SampleValues::from(values),
            flags: SampleFlags::default(),
        }))
    }
}

fn record(def: &TrackDefOwned) -> Vec<u8> {
    DescribeOwned::Track(def.clone()).to_ww_bytes_owned().expect("a definition has a wire form")
}

fn define(definition: DescribeOwned) -> News {
    News::Define(Box::new(definition))
}

fn said_clock(whose: Whose, said: Said) -> eventfull_time::Clock {
    let [one, two] = DEVICES;
    let key = match whose {
        Whose::Own => ClockKey(100),
        Whose::OtherOwn => ClockKey(101),
        Whose::Device1 => one,
        Whose::Device2 => two,
    };
    match said {
        Said::Same => device(key),
        Said::OtherLabel => clock(key, "another name", 9),
        Said::OtherRate => clock(key, &format!("device {}", key.0), 6),
    }
}

/// A number of a byte that says which item it is.
fn small(item: u64) -> u8 {
    u8::try_from(item % 251).expect("below 251")
}

fn length(items: usize) -> u64 {
    u64::try_from(items).expect("a few items")
}

/// How many items `many` is after `before` others; None where there are no more numbers.
fn many(many: Many, before: u64) -> Option<u64> {
    let left = u64::MAX - before;
    let items = match many {
        Many::One => 1,
        Many::Five => 5,
        Many::Half => u64::MAX / 2,
        Many::AllButFour => left.checked_sub(4)?,
        Many::All => left,
    };
    (items > 0 && items <= left).then_some(items)
}

/// Copies `tracks` of `from` into a run of `into` that is named `name`, as an app does.
///
/// The run, and what came of the source on the way.
pub(super) fn copy(from: &Arc<Store>, tracks: Vec<StoreTrack>, into: &Project, name: &str) -> (RunId, Took) {
    let mut reader = Reader::attach(from, tracks);
    let news = reader.read();
    assert!(reader.finished, "every track of a closed run ends");
    let writer = into.begin(name);
    let run = writer.id();
    let mut sink = StoreSink::for_app(writer, &reader.inputs).expect("a sink for a copy");
    give(&mut Pump::default(), &mut sink, news).expect("a copy takes what the first sink took");
    sink.close(FeedEnd::Finished).expect("a copy closes");
    into.check_definitions(name, run, &reader.inputs);
    (run, reader.took)
}
