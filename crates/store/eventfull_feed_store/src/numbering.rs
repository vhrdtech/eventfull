//! The numbers under which a track of a run goes that itself came through a feed.
//!
//! Such a run numbers the items it holds without a hole, and its list says which numbers the first feed gave them
//! ([FeedNumbers]). A source sends them under those, and each hole as gaps with their causes, so a copy of a copy names
//! the items of the first run.
//!
//! A run has one numbering for life: its list is there from the definition of the track on, so a position means the same
//! item to every source of the run.
//!
//! A run may be written while it is sent. Its writer seals a shift in the list before it takes any item after it, so a
//! view of the run that has an item has every shift up to that item.

use std::collections::BTreeMap;
use std::ops::Range;

use eventfull_core::{LeftOutCause, RunId, StoreNote, TrackId};
use eventfull_feed_api::{Gap, GapCause};
use eventfull_store::describe::Described;
use eventfull_store::{HeldRelations, RunReader, Store, StoreError};
use ww_tape::{ItemNum, TrackNum};

use crate::numbers::{FeedNumbers, Missing, StoredItem};
use crate::sink::SinkError;
use crate::source::SourceError;

/// How often a view is read anew when the store drops from memory what is being read.
const LOOKS_MAX: u32 = 8;

/// Whose numbers a track has, decided once for all attaches of a source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Numbering {
    /// The run that numbered the items first
    pub(crate) source: RunId,
    /// The first item in its numbers that can go: those before were not in the feed, which began later. 0 while the run
    /// has no item, as nobody knows then where the feed begins.
    pub(crate) start: ItemNum,
}

/// The list of numbers of `track`; None for a track that did not come through a feed.
fn list_of(described: &Described, track: TrackId) -> Option<TrackId> {
    described.notes.iter().find_map(|note| match note {
        StoreNote::FeedNumbers { map, of } if *of == track => Some(*map),
        _ => None,
    })
}

/// The tracks of a run that came through a feed, all read from one view of the run, which is read on as the run grows.
pub(crate) struct CopiedRun {
    run: RunId,
    held: HeldRelations,
    tracks: BTreeMap<TrackId, CopiedTrack>,
    /// How often the run was read from its beginning
    #[cfg(test)]
    opened: u32,
}

impl CopiedRun {
    /// Those of `tracks` that have a list of numbers in `described`, the definitions of `run`; None when none has.
    pub(crate) fn read(
        store: &Store,
        run: RunId,
        tracks: impl IntoIterator<Item = TrackId>,
        described: &Described,
    ) -> Result<Option<Self>, SourceError> {
        let mut copied = BTreeMap::new();
        for track in tracks {
            let Some(list) = list_of(described, track) else {
                continue;
            };
            copied.insert(track, CopiedTrack { run, track, list, source: None, numbers: None, end: 0, next: 0 });
        }
        if copied.is_empty() {
            return Ok(None);
        }
        let mut copied = Self {
            run,
            held: store.read_relations(run).map_err(SourceError::Store)?,
            tracks: copied,
            #[cfg(test)]
            opened: 1,
        };
        let ids: Vec<TrackId> = copied.tracks.keys().copied().collect();
        for track in ids {
            copied.take(store, track)?;
            copied.learn_source(store, track)?;
        }
        Ok(Some(copied))
    }

    /// Finds which run numbered the items of `track` first. Refused where nothing says it: under another name its numbers
    /// would mean other items.
    fn learn_source(&mut self, store: &Store, track: TrackId) -> Result<(), SourceError> {
        let run = self.run;
        let of = self.tracks.get_mut(&track).ok_or_else(|| unknown(run, track))?;
        of.source = match &of.numbers {
            Some(numbers) => numbers.source(),
            // defined a moment ago, and the files do not have it: the store knows it from the writer
            None => FeedNumbers::read(store, run, track)
                .map_err(|why| SourceError::Numbers { run, track, why: Box::new(why) })?
                .source(),
        };
        of.source.map(|_| ()).ok_or_else(|| unknown(run, track))
    }

    /// Whose numbers `track` has; None for those of the run.
    pub(crate) fn numbering(&self, track: TrackId) -> Option<Numbering> {
        let track = self.tracks.get(&track)?;
        Some(Numbering { source: track.source?, start: track.start() })
    }

    /// Whether `track` goes under the numbers of a feed.
    pub(crate) fn has(&self, track: TrackId) -> bool {
        self.tracks.contains_key(&track)
    }

    /// Goes on with `track` at the first feed's number `asked`: the run's item to read from. None where the run cannot
    /// say which.
    pub(crate) fn go_on(&mut self, track: TrackId, asked: ItemNum) -> Option<u64> {
        self.tracks.get_mut(&track)?.go_on(asked)
    }

    /// The first feed's number of item `stored` of `track`. For the one after the last, the number the feed goes on at.
    pub(crate) fn feed_item(&self, track: TrackId, stored: u64) -> Option<u64> {
        self.tracks.get(&track)?.feed_item(stored)
    }

    /// The first feed's number after the last item known of `track`.
    pub(crate) fn known_end(&self, track: TrackId) -> Option<ItemNum> {
        self.tracks.get(&track)?.known_end()
    }

    /// The items `items` of `track` go, or its end where they are none: the gaps before them, and the number of the
    /// first. `number` is that of the track in the feed.
    pub(crate) fn place(
        &mut self,
        store: &Store,
        (track, number): (TrackId, TrackNum),
        items: &Range<u64>,
    ) -> Result<(Vec<Gap>, ItemNum), SourceError> {
        self.follow(store, track, items)?.place(number, items)
    }

    /// The items `items` of `track` do not go, for `cause`: gaps of them and of what the run itself lacks between them.
    ///
    /// Where the list was dropped with the items, what the run lacked there counts as dropped too: the number of items is
    /// known, their cause is not kept.
    pub(crate) fn leave_out(
        &mut self,
        store: &Store,
        (track, number): (TrackId, TrackNum),
        items: &Range<u64>,
        cause: GapCause,
    ) -> Result<Vec<Gap>, SourceError> {
        self.follow(store, track, items)?.leave_out(number, items, cause)
    }

    /// Track `track` with its list read on where that may have grown: for items after those known, and for the end of the
    /// track.
    fn follow(&mut self, store: &Store, track: TrackId, items: &Range<u64>) -> Result<&mut CopiedTrack, SourceError> {
        let known = self.tracks.get(&track).ok_or_else(|| unknown(self.run, track))?.end;
        if items.is_empty() || items.end > known {
            // another track may have read the view on already
            let there = end_of(self.held.run(), track).map_err(SourceError::Store)?;
            if items.is_empty() || items.end > there {
                self.read_on(store)?;
            }
            self.take(store, track)?;
        }
        self.tracks.get_mut(&track).ok_or_else(|| unknown(self.run, track))
    }

    /// Reads on what the run got since.
    fn read_on(&mut self, store: &Store) -> Result<(), SourceError> {
        if store.refresh_relations(&mut self.held).is_err() {
            // a memory store dropped what was read, or the files fail, which the read from the beginning says again
            self.open(store)?;
        }
        Ok(())
    }

    fn open(&mut self, store: &Store) -> Result<(), SourceError> {
        self.held = store.read_relations(self.run).map_err(SourceError::Store)?;
        #[cfg(test)]
        {
            self.opened += 1;
        }
        Ok(())
    }

    /// Takes what the view has of `track` and its list.
    fn take(&mut self, store: &Store, track: TrackId) -> Result<(), SourceError> {
        let mut again = 0;
        loop {
            let of = self.tracks.get_mut(&track).ok_or_else(|| unknown(self.run, track))?;
            match of.take(&self.held) {
                Err(SinkError::Store(StoreError::NoLongerHeld { .. })) if again < LOOKS_MAX => again += 1,
                taken => return taken.map_err(|why| SourceError::Numbers { run: self.run, track, why: Box::new(why) }),
            }
            self.open(store)?;
        }
    }
}

/// The two numberings of a track of a copy, and where the feed is in them.
#[derive(Debug)]
struct CopiedTrack {
    run: RunId,
    track: TrackId,
    list: TrackId,
    /// The run that numbered the items first; None only until the first view was read
    source: Option<RunId>,
    /// None while the files know nothing of the track or its list, and so hold no item of it
    numbers: Option<FeedNumbers>,
    /// Up to which item of the run `numbers` was read
    end: u64,
    /// The first feed's number after the last one that went
    next: u64,
}

impl CopiedTrack {
    /// Takes what `held` has more than the view before.
    fn take(&mut self, held: &HeldRelations) -> Result<(), SinkError> {
        // the numbers and their end are of one view: see the module
        let end = end_of(held.run(), self.track)?;
        if let Some(numbers) = &mut self.numbers {
            if let Err(e) = numbers.follow(held) {
                // read from the beginning next time
                self.numbers = None;
                return Err(e);
            }
        } else {
            let has = |track| held.run().chain_of(track).described().track_by_id(track).is_some();
            if has(self.track) && has(self.list) {
                self.numbers = Some(FeedNumbers::of_held(held, self.track)?);
            }
        }
        self.end = end;
        Ok(())
    }

    fn missing(&self) -> &[Missing] {
        self.numbers.as_ref().map(FeedNumbers::missing).unwrap_or_default()
    }

    fn stored_item(&self, item: ItemNum) -> StoredItem {
        self.numbers.as_ref().map_or(StoredItem::Ahead, |n| n.stored_item(item))
    }

    /// The first number that can go.
    ///
    /// Where a memory limit dropped the beginning of the list, it is 0 as in any run of such a store: the items before
    /// those still known go as a gap.
    fn start(&self) -> ItemNum {
        let first = self.missing().first().filter(|m| m.before == ItemNum::ZERO);
        let known = self.stored_item(ItemNum::ZERO) != StoredItem::Forgotten;
        ItemNum::new(first.filter(|_| known).map_or(0, named_from))
    }

    /// The first item of the run whose number is still known, and the first number that is; None where none is.
    fn first_known(&self) -> Option<(u64, u64)> {
        // the numbers are known from one item on
        let (mut from, mut to) = (0, self.end);
        while from < to {
            let middle = from + (to - from) / 2;
            if self.feed_item(middle).is_some() {
                to = middle;
            } else {
                from = middle + 1;
            }
        }
        let number = self.feed_item(from)?;
        let hole = self.numbers.as_ref().and_then(|n| n.missing_before(ItemNum::new(from)));
        Some((from, hole.map_or(number, named_from)))
    }

    fn go_on(&mut self, asked: ItemNum) -> Option<u64> {
        let stored = match self.stored_item(asked) {
            StoredItem::Here(item) => item.get(),
            StoredItem::LeftOut => {
                let missing = self.missing();
                let at = missing.partition_point(|m| after(m) <= asked.get());
                missing.get(at).filter(|m| m.first_item <= asked)?.before.get()
            }
            StoredItem::Ahead => {
                let known = self.known_end()?;
                self.end.checked_add(asked.get().checked_sub(known.get())?)?
            }
            StoredItem::Forgotten => self.first_known()?.0,
        };
        self.next = asked.get();
        Some(stored)
    }

    fn feed_item(&self, stored: u64) -> Option<u64> {
        let Some(numbers) = &self.numbers else {
            return (stored == 0).then_some(0);
        };
        let known = stored.min(self.end);
        numbers.feed_item(ItemNum::new(known))?.get().checked_add(stored - known)
    }

    fn known_end(&self) -> Option<ItemNum> {
        self.feed_item(self.end).map(ItemNum::new)
    }

    /// The gaps from where the feed is, with one of the items whose numbers the store dropped, where the feed is there.
    fn gaps(&self, number: TrackNum) -> Gaps {
        let mut gaps = Gaps { number, gaps: Vec::new(), next: self.next };
        if self.stored_item(ItemNum::new(self.next)) == StoredItem::Forgotten
            && let Some((_, first)) = self.first_known()
        {
            gaps.up_to(first, GapCause::MemoryLimit);
        }
        gaps
    }

    fn place(&mut self, number: TrackNum, items: &Range<u64>) -> Result<(Vec<Gap>, ItemNum), SourceError> {
        let mut gaps = self.gaps(number);
        for missing in self.missing_in(items) {
            // one without items only says a number again
            if missing.items == 0 {
                continue;
            }
            if missing.before.get() != items.start {
                // a writer seals its chunk at each shift
                return Err(self.unknown());
            }
            gaps.hole(missing).ok_or(SourceError::UnknownCause(self.track))?;
        }
        let first = self.feed_item(items.start).filter(|first| *first == gaps.next);
        let first = first.ok_or_else(|| self.unknown())?;
        self.next = first.checked_add(items.end - items.start).ok_or_else(|| self.unknown())?;
        Ok((gaps.gaps, ItemNum::new(first)))
    }

    fn leave_out(&mut self, number: TrackNum, items: &Range<u64>, cause: GapCause) -> Result<Vec<Gap>, SourceError> {
        let mut gaps = self.gaps(number);
        for missing in self.missing_in(items) {
            gaps.up_to(missing.first_item.get(), cause);
            gaps.hole(missing).ok_or(SourceError::UnknownCause(self.track))?;
        }
        let last = items.end.checked_sub(1).and_then(|last| self.feed_item(last)?.checked_add(1));
        // the last one is before what is held of the list, the next one after it
        let hole = || Some(named_from(self.numbers.as_ref()?.missing_before(ItemNum::new(items.end))?));
        let end = last.or_else(hole).filter(|end| *end >= gaps.next).ok_or_else(|| self.unknown())?;
        gaps.up_to(end, cause);
        self.next = end;
        Ok(gaps.gaps)
    }

    /// Where the run lacks items just before one of `items`; before its end where they are none.
    fn missing_in(&self, items: &Range<u64>) -> &[Missing] {
        let missing = self.missing();
        let from = missing.partition_point(|m| m.before.get() < items.start);
        let to = missing.partition_point(|m| m.before.get() < items.end.max(items.start.saturating_add(1)));
        missing.get(from..to).unwrap_or_default()
    }

    fn unknown(&self) -> SourceError {
        unknown(self.run, self.track)
    }
}

/// The list of `track` does not say what number an item has.
fn unknown(run: RunId, track: TrackId) -> SourceError {
    SourceError::Numbers { run, track, why: Box::new(SinkError::Shifts(track)) }
}

/// Gaps of a track in the order of its items.
struct Gaps {
    number: TrackNum,
    gaps: Vec<Gap>,
    /// The first item that no gap names yet
    next: u64,
}

impl Gaps {
    /// Leaves out everything up to item `end`, nothing when that is said already.
    fn up_to(&mut self, end: u64, cause: GapCause) {
        let Some(items) = end.checked_sub(self.next).filter(|items| *items > 0) else {
            return;
        };
        let first_item = ItemNum::new(self.next);
        self.gaps.push(Gap { track: self.number, first_item, items, cause });
        self.next = end;
    }

    /// Leaves out what `missing` names, with its causes. None at a cause that a feed cannot name.
    ///
    /// Those without a cause were not in the first feed, which began later. A feed that began before anybody knew that
    /// names them as removed: no cause fits better, and it has to go on after them.
    fn hole(&mut self, missing: &Missing) -> Option<()> {
        if missing.first_item.get() > self.next {
            // items before it are not accounted for, which the caller sees by `next`
            return Some(());
        }
        let mut end = named_from(missing);
        self.up_to(end, GapCause::Removed);
        for left_out in &missing.left_out {
            end = end.saturating_add(left_out.items);
            if end > self.next {
                self.up_to(end, cause_of(left_out.cause)?);
            }
        }
        Some(())
    }
}

/// The first of the items of `missing` that has a cause. Those before are of a feed that began at a later item.
fn named_from(missing: &Missing) -> u64 {
    let named = missing.left_out.iter().fold(0u64, |sum, l| sum.saturating_add(l.items));
    after(missing).saturating_sub(named)
}

/// The number after the items of `missing`.
fn after(missing: &Missing) -> u64 {
    missing.first_item.get().saturating_add(missing.items)
}

/// The cause as a feed names it. None for one that a later version kept: a receiver refuses it, and any other would be made
/// up.
fn cause_of(kept: LeftOutCause) -> Option<GapCause> {
    Some(match kept {
        LeftOutCause::FellBehind => GapCause::FellBehind,
        LeftOutCause::MemoryLimit => GapCause::MemoryLimit,
        LeftOutCause::Removed => GapCause::Removed,
        LeftOutCause::Damaged => GapCause::Damaged,
        LeftOutCause::TooLarge => GapCause::TooLarge,
        LeftOutCause::SourceLost => GapCause::SourceLost,
        LeftOutCause::SourceLostUncounted => GapCause::SourceLostUncounted,
        LeftOutCause::Unknown(_) => return None,
    })
}

/// Up to which item the files have `track`.
fn end_of(run: &RunReader, track: TrackId) -> Result<u64, StoreError> {
    let chain = run.chain_of(track);
    match chain.last_chunk(track)? {
        Some(chunk) => Ok(chunk.end_item()),
        None => Ok(chain.dropped(track)?.map_or(0, |d| d.items.end)),
    }
}

#[cfg(test)]
mod tests {
    use eventfull_core::{LeftOut, ProducerOwned, RunRecordOwned};
    use eventfull_feed::{EventRef, WriteItems as _};
    use eventfull_store::describe::{clock_to_tape, track_def_id};
    use eventfull_store::{MemoryBound, RunOptions, StoreOptions};
    use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
    use ww_tape::samples::Scalar;
    use ww_tape::{
        ClockNum, DescribeOwned, ElementDesc, EventsDef, ItemsOwned, Magnitude, Segment, TrackDefOwned, TrackKindOwned, TrackRepeat,
    };
    use ww_version::{FullVersionOwned, VersionOwned};

    use super::*;
    use crate::StoreSink;

    const TRACK: TrackNum = TrackNum::new(1);

    /// A module's output into `store` with one track.
    fn output(store: &Store) -> (StoreSink, TrackId) {
        let record = RunRecordOwned {
            producer: ProducerOwned {
                id: "module".into(),
                version: FullVersionOwned::new("eventfull_feed_store".into(), VersionOwned::new(0, 1, 0)),
                git_sha: String::new(),
            },
            settings: None,
            inputs: vec![],
            covers: None,
            application: None,
            aliases: vec![],
            covers_parts: vec![],
        };
        let writer = store.begin_run(&record, RunOptions::deterministic()).expect("a run begins");
        let mut sink = StoreSink::for_module(writer, &[]).expect("a sink");
        let clock = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "host".into());
        sink.define(&DescribeOwned::Clock(clock_to_tape(1, &clock.expect("a clock")))).expect("the clock");
        let def = TrackDefOwned {
            number: TRACK,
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
        let id = track_def_id(&def);
        sink.define(&DescribeOwned::Track(def)).expect("the track");
        (sink, id)
    }

    #[test]
    fn two_thousand_live_gaps_cost_what_each_adds() {
        const GAPS: u64 = 2000;
        /// The definitions, and a few index entries for the chunk of each item and of its stretch
        const INDEXED_MAX: u64 = 100 + 20 * GAPS;
        let store = Store::memory(StoreOptions::deterministic(), MemoryBound::default()).expect("a memory store");
        let (mut sink, id) = output(&store);
        let run = sink.writer().id();
        let described = store.described(run).expect("the definitions");
        let copied = CopiedRun::read(&store, run, [id], &described).expect("reads");
        let mut copied = copied.expect("a fed track has its list from its definition on");
        for i in 0..GAPS {
            // item 2 i + 1 comes, the one before it does not
            let lost = Gap {
                track: TRACK,
                first_item: ItemNum::new(2 * i),
                items: 1,
                cause: GapCause::Damaged,
            };
            sink.gap(lost).expect("a gap");
            let at = Tick(i.cast_signed());
            let item = EventRef { start: at, end: at, flags: 0, payload: &[1], relations: &[] };
            sink.push(TRACK, item).expect("an item");
            let placed = copied.place(&store, (id, TRACK), &(i..i + 1)).expect("its number is known");
            assert_eq!(placed, (vec![lost], ItemNum::new(2 * i + 1)), "item {i} of the run");
        }
        let of = copied.tracks.get(&id).expect("the track");
        let read = of.numbers.as_ref().expect("the files have the list").items_read();
        assert_eq!(read, GAPS, "each item of the list once");
        assert_eq!(copied.opened, 1, "the run is read on, not read again");
        let indexed = copied.held.run().chain_of(of.list).work().indexed;
        assert!(indexed <= INDEXED_MAX, "{indexed} entries for {GAPS} gaps");
    }

    fn missing(first: u64, items: u64, left_out: &[(LeftOutCause, u64)]) -> Missing {
        Missing {
            before: ItemNum::new(5),
            first_item: ItemNum::new(first),
            items,
            left_out: left_out.iter().map(|(cause, items)| LeftOut { cause: *cause, items: *items }).collect(),
        }
    }

    /// The gaps of `hole` for a feed that is at item `next`: first item, how many, why.
    fn gaps(next: u64, hole: &Missing) -> Vec<(u64, u64, GapCause)> {
        let mut gaps = Gaps { number: TrackNum::new(1), gaps: vec![], next };
        gaps.hole(hole).expect("causes that a feed names");
        gaps.gaps.iter().map(|g| (g.first_item.get(), g.items, g.cause)).collect()
    }

    #[test]
    fn a_feed_that_goes_on_inside_a_hole_gets_the_rest_of_it() {
        let hole = missing(10, 7, &[(LeftOutCause::Removed, 4), (LeftOutCause::Damaged, 3)]);
        let whole = vec![(10, 4, GapCause::Removed), (14, 3, GapCause::Damaged)];
        assert_eq!(gaps(10, &hole), whole, "each cause as it was kept");
        assert_eq!(gaps(12, &hole), vec![(12, 2, GapCause::Removed), (14, 3, GapCause::Damaged)], "from item 12");
        assert_eq!(gaps(15, &hole), vec![(15, 2, GapCause::Damaged)], "from item 15");
        assert_eq!(gaps(17, &hole), vec![], "after it");
    }

    #[test]
    fn items_from_before_the_feed_go_as_removed_to_one_that_waits_for_them() {
        let hole = missing(0, 30, &[(LeftOutCause::Removed, 4)]);
        assert_eq!(gaps(26, &hole), vec![(26, 4, GapCause::Removed)], "the feed before began at item 26");
        assert_eq!(gaps(0, &hole), vec![(0, 26, GapCause::Removed), (26, 4, GapCause::Removed)], "each once");
        let later = missing(10, 4, &[(LeftOutCause::Damaged, 4)]);
        assert_eq!(gaps(3, &later), vec![], "items 3 to 9 are not of this hole");
    }

    #[test]
    fn a_cause_of_a_later_version_is_not_replaced() {
        let hole = missing(10, 7, &[(LeftOutCause::Unknown(77), 4), (LeftOutCause::Removed, 3)]);
        let mut early = Gaps { number: TrackNum::new(1), gaps: vec![], next: 10 };
        assert_eq!(early.hole(&hole), None, "no receiver takes it");
        assert_eq!(gaps(14, &hole), vec![(14, 3, GapCause::Removed)], "a feed past it does not name it");
    }
}
