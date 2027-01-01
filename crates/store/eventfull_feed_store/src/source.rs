//! Tracks of a store's runs as the source of a feed.

use std::collections::{BTreeMap, VecDeque};
use std::error::Error;
use std::fmt;
use std::ops::Range;
use std::sync::Arc;
use std::task::{Context, Poll, ready};
use std::time::Duration;

use eventfull_core::{RunId, TrackId};
use eventfull_feed::{Begin, Cut, CutError, CutLimits, CutPart, Cutter, FormError, Look, Source, Supply, TrackForm, WantedError};
use eventfull_feed_api::{Gap, GapCause, Input, Next};
use eventfull_store::{Pressure, Store, StoreError};
use eventfull_time::Tick;
use ww_tape::{DescribeError, ItemNum, TrackNum};

use crate::banks::{LevelsRefused, Wanted};
use crate::define::Definer;
use crate::notes::Notes;
use crate::numbering::CopiedRun;
use crate::sink::SinkError;
use crate::steps::{Step, Steps};

/// A track of a run to send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoreTrack {
    /// Its number in the feed.
    pub number: TrackNum,
    /// The run.
    pub run: RunId,
    /// The track of the run.
    pub id: TrackId,
    /// Its first item in the feed, by the numbers that [StoreSource::inputs] tells of.
    pub first_item: ItemNum,
    /// Where a bank of digital signals begins in the feed, which goes on by time: everything before it was worked off. None for
    /// its beginning and for any other track.
    pub known_to: Option<Tick>,
}

/// Sends tracks of a store's runs, written now or closed.
///
/// How far behind the other side may be is the [Pressure]'s to say. A [Gap] names each item that does not go: one the
/// policy left out, one the store no longer has, or one larger than a
/// block may be. A mark says up to when each track is complete, after each block and
/// whenever the store says that a run is written further, so a track without items holds nobody up.
///
/// A run that itself came through a feed holds other numbers where items were left out, and a list of them
/// ([FeedNumbers](crate::FeedNumbers)). Its tracks go under the numbers of the run they came from first, with a gap and its
/// cause for each item that was left out before: a copy of a copy is numbered as the first run.
/// [inputs](Self::inputs) says whose numbers each track has.
pub struct StoreSource {
    store: Arc<Store>,
    tracks: Vec<StoreTrack>,
    pressure: Pressure,
    /// While it has begun, the steps have it
    definer: Definer,
    /// None before it begins
    steps: Option<Steps>,
    /// Where the ticks of the items' numbers are noted
    notes: Option<Notes>,
    cutter: Cutter,
    /// Up to where the sealed chunks of each track have gone out, since the source was made
    sent: BTreeMap<TrackNum, ItemNum>,
    /// The same of the banks, by their time
    sent_to: BTreeMap<TrackNum, Tick>,
    /// The signals wanted since it began
    wanted: Wanted,
    ready: VecDeque<Supply>,
}

/// Why a store cannot supply a feed.
#[derive(Debug)]
pub enum SourceError {
    /// The store does not read.
    Store(StoreError),
    /// The run does not define the track, or the store made it for itself, as an origin map.
    NoTrack(StoreTrack),
    /// The track holds states, each in force until the next. A feed does not carry them yet.
    StateTrack(StoreTrack),
    /// The run holds late items of another, which come in no order. A run made by [Store::straighten] has them in order.
    Backfill(StoreTrack),
    /// The other side asks to go on at an item where the track cannot: one before those attached or past those there are.
    Position {
        /// The track.
        track: StoreTrack,
        /// The item it asked for.
        asked: ItemNum,
        /// From the first item that goes up to the one after the last there is: it can go on at either.
        there: Range<ItemNum>,
    },
    /// The bank of digital signals cannot be sent as it is asked for.
    Levels {
        /// The track.
        track: TrackNum,
        /// Why.
        why: LevelsRefused,
    },
    /// A feed does not carry the track.
    Form(FormError),
    /// A clock map of the run has no form in a feed.
    Map(RunId),
    /// A definition does not encode.
    Record(shrink_wrap::Error),
    /// The definitions do not go together.
    Definition(Box<DescribeError>),
    /// Items do not go into blocks.
    Cut(CutError),
    /// The numbers that a run keeps of the feed it came through do not say which item is which.
    Numbers {
        /// The run.
        run: RunId,
        /// Its track.
        track: TrackId,
        /// Why.
        why: Box<SinkError>,
    },
    /// The run says why items of the track were left out before, with a cause that this version does not know.
    UnknownCause(TrackId),
    /// An error came before, and what it was about is not given again. A new beginning goes on.
    Stopped,
}

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(_) => f.write_str("the store does not read"),
            Self::NoTrack(t) => write!(f, "track {}: its run has no such track to send", t.number.get()),
            Self::StateTrack(t) => write!(f, "track {}: a feed does not carry state tracks yet", t.number.get()),
            Self::Backfill(t) => {
                let number = t.number.get();
                write!(f, "track {number}: its run holds late items in no order; send the run that Store::straighten makes")
            }
            Self::Position { track, asked, there } => {
                let (number, asked) = (track.number.get(), asked.get());
                write!(
                    f,
                    "track {number}: it goes on between items {} and {}, not at {asked}",
                    there.start.get(),
                    there.end.get()
                )
            }
            Self::Levels { why: LevelsRefused::Wanted(why), .. } => why.fmt(f),
            Self::Levels { track, why } => write!(f, "track {}: {why}", track.get()),
            Self::Form(_) => f.write_str("a feed does not carry the track"),
            Self::Map(run) => write!(f, "run {run:?}: a clock map has no form in a feed"),
            Self::Record(_) => f.write_str("a definition does not encode"),
            Self::Definition(_) => f.write_str("the definitions do not go together"),
            Self::Cut(_) => f.write_str("items do not go into blocks"),
            Self::Numbers { run, track, .. } => {
                write!(
                    f,
                    "track {:016x} of run {run:?}: the numbers it had in the feed it came through do not read",
                    track.0
                )
            }
            Self::UnknownCause(track) => write!(f, "track {track:?}: items were left out for a cause that this version does not know"),
            Self::Stopped => f.write_str("an earlier error stopped the reading"),
        }
    }
}

impl Error for SourceError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Store(e) => Some(e),
            Self::Form(e) => Some(e),
            Self::Record(e) => Some(e),
            Self::Definition(e) => Some(e),
            Self::Cut(e) => Some(e),
            Self::Numbers { why, .. } => Some(why),
            Self::NoTrack(_)
            | Self::StateTrack(_)
            | Self::Backfill(_)
            | Self::Position { .. }
            | Self::Levels { .. }
            | Self::Map(_)
            | Self::UnknownCause(_)
            | Self::Stopped => None,
        }
    }
}

impl StoreSource {
    /// A source of `tracks` of `store`, each number once, that goes on under `pressure` when the other side is slow.
    pub fn new(store: Arc<Store>, tracks: Vec<StoreTrack>, pressure: Pressure) -> Self {
        Self {
            store,
            tracks,
            pressure,
            definer: Definer::default(),
            steps: None,
            notes: None,
            cutter: Cutter::new(CutLimits::of(&eventfull_feed_api::Limits::DEFAULT)),
            sent: BTreeMap::new(),
            sent_to: BTreeMap::new(),
            wanted: Wanted::new(),
            ready: VecDeque::new(),
        }
    }

    /// The same, with the ticks of the items' numbers noted in `notes`.
    pub(crate) fn noting(self, notes: Notes) -> Self {
        Self { notes: Some(notes), ..self }
    }

    /// What the other side attaches to get the tracks: whose numbers each has, and its first item in them.
    ///
    /// - A track that came through a feed goes under the numbers it had there, and names the run that gave them. Any other
    ///   goes under the numbers of its run. That holds from its definition on, for every source of the run.
    /// - Items that the first run had before the copy began are not in the feed: the first item is after them.
    /// - It is the same at every call and every attach of this source. For a copy that has no item yet the first item is 0:
    ///   where it turns out to begin later, a [Gap](eventfull_feed_api::Gap) names those before as removed.
    pub fn inputs(&mut self) -> Result<Vec<Input>, SourceError> {
        let definer = match &mut self.steps {
            Some(steps) => steps.definer(),
            None => &mut self.definer,
        };
        let mut inputs = Vec::new();
        for track in &self.tracks {
            let described = self.store.described(track.run).map_err(SourceError::Store)?;
            let whose = if let Some(told) = definer.told(track) {
                told
            } else {
                described.track_by_id(track.id).ok_or(SourceError::NoTrack(*track))?;
                let copied = CopiedRun::read(&self.store, track.run, [track.id], &described)?;
                let whose = copied.and_then(|c| c.numbering(track.id)).into();
                definer.tell(track, whose);
                whose
            };
            let (run, start) = whose.source().map_or((track.run, ItemNum::ZERO), |n| (n.source, n.start));
            inputs.push(Input {
                track: track.number,
                run: eventfull_feed_api::RunId { record: run.record, nonce: run.nonce },
                first_item: track.first_item.max(start),
                by_module: described.by_module(),
            });
        }
        Ok(inputs)
    }

    /// Gives nothing more until it begins again.
    fn stop(&mut self) {
        self.ready.clear();
        if let Some(steps) = &mut self.steps {
            steps.stop();
        }
    }

    /// Makes `step` ready to send.
    fn supply(&mut self, step: Step) -> Result<(), SourceError> {
        let one = match step {
            Step::Chunk { form, from, next_item, bytes } => return self.chunk(&form, from..next_item, &bytes),
            Step::Events { form, first_item, items } => {
                let cut = self.cutter.events(&form, first_item, &items).map_err(SourceError::Cut)?;
                self.ready.extend(cut.into_iter().map(supply_of));
                return Ok(());
            }
            Step::Samples { form, first_item, grid, values, flags } => {
                let cut = self.cutter.values(&form, (first_item, grid), (&values, &flags), 0).map_err(SourceError::Cut)?;
                self.ready.extend(cut.into_iter().map(supply_of));
                return Ok(());
            }
            Step::LevelsChunk { form, first_item, from, to, bytes } => {
                let sent = self.sent_to.entry(form.number).or_insert(from);
                let look = if from < *sent { Look::Items } else { Look::Head };
                *sent = to.max(*sent);
                let wanted = self.wanted.get(&form.number).map(Vec::as_slice);
                let cut = self.cutter.levels_chunk(&form, (first_item, from), &bytes, wanted, look);
                return self.levels(form.number, first_item, cut);
            }
            Step::Levels { form, batch } => {
                let first_item = batch.first_item;
                let wanted = self.wanted.get(&form.number).map(Vec::as_slice);
                let cut = self.cutter.levels(&form, batch, wanted);
                return self.levels(form.number, first_item, cut);
            }
            Step::Define(record) => Supply::Define(record),
            Step::Gap(gap) => Supply::Gap(gap),
            Step::Mark(mark) => Supply::Mark(mark),
            Step::Late(late) => Supply::Late(late),
            Step::End(end) => Supply::End(end),
        };
        self.ready.push_back(one);
        Ok(())
    }

    /// Makes what was `cut` of bank `track` ready to send, its first change `first_item`; a gap in place of what does not read
    /// or nobody could take.
    fn levels(&mut self, track: TrackNum, first_item: ItemNum, cut: Result<Cut, CutError>) -> Result<(), SourceError> {
        let (mut next, mut is_whole) = (first_item, true);
        let cause = match cut {
            Ok(cut) => {
                for part in cut {
                    match &part {
                        CutPart::Block(block) => next = block.next_item,
                        CutPart::TooLarge { .. } => is_whole = false,
                    }
                    self.ready.push_back(supply_of(part));
                }
                None
            }
            Err(CutError::Chunk(_)) => Some(GapCause::Damaged),
            Err(CutError::ChunkTooLarge { .. }) => Some(GapCause::TooLarge),
            Err(e) => return Err(SourceError::Cut(e)),
        };
        if let Some(cause) = cause {
            is_whole = false;
            self.ready.push_back(Supply::Gap(gap_of(track, &(next..next), cause)));
        }
        if let Some(steps) = &mut self.steps {
            steps.levels_went(track, next, is_whole);
        }
        Ok(())
    }

    /// Makes `items` of a sealed chunk ready to send, or a gap in their place where it does not read or nobody could
    /// take it.
    ///
    /// A chunk goes out without a look at its items, which costs the most. One that a faulty writer sealed is refused by
    /// the other side, which then asks for it again: a chunk that goes a second time is looked at.
    fn chunk(&mut self, form: &TrackForm, items: Range<ItemNum>, bytes: &[u8]) -> Result<(), SourceError> {
        let sent = self.sent.entry(form.number).or_insert(ItemNum::ZERO);
        let look = if items.start < *sent { Look::Items } else { Look::Head };
        *sent = items.end.max(*sent);
        let cause = match self.cutter.chunk(form, items.clone(), bytes, look) {
            Ok(cut) => {
                self.ready.extend(cut.into_iter().map(supply_of));
                return Ok(());
            }
            Err(CutError::Chunk(_)) => GapCause::Damaged,
            Err(CutError::ChunkTooLarge { .. }) => GapCause::TooLarge,
            Err(e) => return Err(SourceError::Cut(e)),
        };
        self.ready.push_back(Supply::Gap(gap_of(form.number, &items, cause)));
        Ok(())
    }
}

/// What was cut, as it goes: a block, or a gap where an item alone is larger than a block may be.
fn supply_of(part: CutPart) -> Supply {
    match part {
        CutPart::Block(block) => Supply::Block(block),
        CutPart::TooLarge { track, items } => Supply::Gap(gap_of(track, &items, GapCause::TooLarge)),
    }
}

fn gap_of(track: TrackNum, items: &Range<ItemNum>, cause: GapCause) -> Gap {
    Gap {
        track,
        first_item: items.start,
        items: items.end.get().saturating_sub(items.start.get()),
        cause,
    }
}

impl Source for StoreSource {
    type Error = SourceError;

    fn begin(&mut self, begin: &Begin) -> Result<(), SourceError> {
        self.ready.clear();
        // the cursors before go first, so the store lists each reader once
        if let Some(steps) = self.steps.take() {
            self.definer = steps.into_definer();
        }
        self.cutter = Cutter::new(CutLimits::of(&begin.limits));
        let steps = Steps::begin(
            &mut self.definer,
            &self.store,
            &self.tracks,
            self.pressure,
            &begin.go_on,
            (begin.delay_max, self.notes.clone()),
        )?;
        for wanted in &begin.wanted {
            let track = wanted.track;
            let picked = steps
                .bank_form(track)
                .map_or(Err(WantedError::NoBank(track)), |form| form.check_wanted(&wanted.signals));
            picked.map_err(|why| SourceError::Levels { track, why: LevelsRefused::Wanted(why) })?;
        }
        self.wanted = begin.wanted.iter().map(|w| (w.track, w.signals.clone())).collect();
        self.steps = Some(steps);
        Ok(())
    }

    /// Nothing before it begins: pending, and no task is woken.
    fn poll_next(&mut self, cx: &mut Context<'_>, now: Duration) -> Poll<Result<Option<Supply>, SourceError>> {
        loop {
            if let Some(supply) = self.ready.pop_front() {
                return Poll::Ready(Ok(Some(supply)));
            }
            let Some(steps) = &mut self.steps else {
                return Poll::Pending;
            };
            let Some(step) = ready!(steps.poll_next(cx, now))? else {
                return Poll::Ready(Ok(None));
            };
            if let Err(e) = self.supply(step) {
                self.stop();
                return Poll::Ready(Err(e));
            }
        }
    }

    fn wake_at(&self) -> Option<Duration> {
        self.steps.as_ref().and_then(Steps::wake_at)
    }

    /// Nothing: the store keeps no item for a feed.
    fn taken(&mut self, _: Next) {}
}

#[cfg(test)]
mod tests {
    use eventfull_feed_api::Limits;
    use eventfull_store::{MemoryBound, StoreOptions};
    use shrink_wrap::prelude::*;
    use ww_tape::chunk::{chunk_len, write_chunk};
    use ww_tape::samples::Scalar;
    use ww_tape::{
        BlockId, BlockKind, ChunkHead, ClockNum, Codec, ColumnKind, ColumnSpec, DescribeOwned, ElementDesc, EndMode, EventsDef, ItemsOwned,
        Segment, SessionTag, TileCoords, TrackDefOwned, TrackKindOwned, TrackRepeat,
    };

    use super::*;

    /// Track 4 of instants.
    fn form() -> Arc<TrackForm> {
        let def = TrackDefOwned {
            number: TrackNum::new(4),
            key: ww_tape::track_key(0xfeed, &[Segment::Name("events")]),
            clock: ClockNum::new(1),
            dimensions: vec![],
            items: ItemsOwned::Numbers { element: ElementDesc::of_scalar(Scalar::U8, 1), unit: None },
            label: "events".into(),
            repeat: TrackRepeat::Stream,
            kind: TrackKindOwned::Events(EventsDef::INSTANTS),
            owner: [0; 32],
            relations: vec![],
            defined_twice: false,
        };
        let record = DescribeOwned::Track(def).to_ww_bytes_owned().expect("a record");
        Arc::new(TrackForm::read(&record).expect("a track of events"))
    }

    /// A source without tracks that has begun.
    fn source() -> StoreSource {
        let store = Store::memory(StoreOptions::deterministic(), MemoryBound::default()).expect("a store");
        let mut source = StoreSource::new(Arc::new(store), vec![], Pressure::Everything);
        source.begin(&begin()).expect("nothing to begin");
        source
    }

    fn begin() -> Begin {
        Begin {
            go_on: vec![],
            limits: Limits::DEFAULT,
            delay_max: Duration::ZERO,
            wanted: vec![],
        }
    }

    /// `count` items from item 30 on, in a chunk whose head and checksums are good and that holds no times.
    fn faulty(form: &TrackForm, count: u32) -> Arc<[u8]> {
        let head = ChunkHead {
            kind: BlockKind::Events,
            track_id: form.id,
            track_number: form.number,
            first_item: ItemNum::new(30),
            count,
            first_tick: 0,
            last_tick: 10,
            latest_end: 10,
            time_mode: 0,
            end_mode: EndMode::Absent,
            grid: None,
            tile: TileCoords::NONE,
            level: 0,
        };
        let payloads = ColumnSpec { kind: ColumnKind::Payloads, codec: Codec::RAW, param: 0, len: 4 };
        let mut bytes = vec![0; chunk_len(&head, &[payloads], 0)];
        let id = BlockId::new(SessionTag::writable(1), 0);
        let len = write_chunk(&mut bytes, id, &head, &[(payloads, &[1, 2, 3, 4])], 0).expect("a head that a writer takes");
        bytes.truncate(len);
        Arc::from(bytes)
    }

    /// What goes for the `count` items of chunk `bytes`.
    fn sent(source: &mut StoreSource, count: u64, bytes: &Arc<[u8]>) -> Vec<Supply> {
        let chunk = Step::Chunk {
            form: form(),
            from: ItemNum::new(30),
            next_item: ItemNum::new(30 + count),
            bytes: Arc::clone(bytes),
        };
        source.supply(chunk).expect("the feed goes on");
        source.ready.drain(..).collect()
    }

    /// The gap of `items` items from item 30 on.
    fn gap(items: u64, cause: GapCause) -> Gap {
        Gap {
            track: TrackNum::new(4),
            first_item: ItemNum::new(30),
            items,
            cause,
        }
    }

    #[test]
    fn a_chunk_that_does_not_read_is_a_gap_of_its_items() {
        let given = sent(&mut source(), 20, &Arc::from([0xff; 40]));
        assert!(
            matches!(given.as_slice(), [Supply::Gap(g)] if *g == gap(20, GapCause::Damaged)),
            "one gap: {given:?}"
        );
    }

    #[test]
    fn a_chunk_that_the_other_side_refused_is_looked_at_and_becomes_a_gap() {
        let (mut source, chunk) = (source(), faulty(&form(), 20));
        let first = sent(&mut source, 20, &chunk);
        assert!(matches!(first.as_slice(), [Supply::Block(_)]), "its checksums are good: {first:?}");
        source.begin(&begin()).expect("begins again");
        let again = sent(&mut source, 20, &chunk);
        assert!(
            matches!(again.as_slice(), [Supply::Gap(g)] if *g == gap(20, GapCause::Damaged)),
            "the feed gets past it: {again:?}"
        );
    }

    #[test]
    fn a_chunk_with_other_items_than_its_directory_says_is_a_gap() {
        let given = sent(&mut source(), 25, &faulty(&form(), 20));
        assert!(
            matches!(given.as_slice(), [Supply::Gap(g)] if *g == gap(25, GapCause::Damaged)),
            "one gap: {given:?}"
        );
    }

    #[test]
    fn a_chunk_too_large_to_cut_is_a_gap() {
        // 24 bytes for each item: 96 MB, more than any side takes
        let given = sent(&mut source(), 4_000_000, &faulty(&form(), 4_000_000));
        assert!(
            matches!(given.as_slice(), [Supply::Gap(g)] if *g == gap(4_000_000, GapCause::TooLarge)),
            "one gap: {given:?}"
        );
    }

    #[test]
    fn after_an_error_nothing_comes_until_it_begins_again() {
        let mut source = source();
        source.stop();
        let mut cx = Context::from_waker(std::task::Waker::noop());
        for _ in 0..2 {
            let polled = source.poll_next(&mut cx, Duration::ZERO);
            assert!(matches!(polled, Poll::Ready(Err(SourceError::Stopped))), "it says so each time: {polled:?}");
        }
        source.begin(&begin()).expect("begins again");
        let polled = source.poll_next(&mut cx, Duration::ZERO);
        assert!(matches!(polled, Poll::Ready(Ok(None))), "it has no tracks: {polled:?}");
    }
}
