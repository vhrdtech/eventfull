//! Which stored item a feed's number is, where items were left out.
//!
//! A run numbers the items it holds from 0 without a hole, so after items left out its numbers are not those of the
//! feed. A stretch is a row of items that follow each other in both. Every fed track has a track beside it, its list of
//! numbers, from its definition on. Where a stretch begins, [StoreSink](crate::StoreSink) writes an item to it, the first
//! one with the first item of the fed track:
//!
//! - its payload is a [FeedStretch](eventfull_core::FeedStretch): the item in the run the feed came from, and what was
//!   left out before it with the causes,
//! - its relation `item` is the number of that item in this run,
//! - its start is that of the item.
//!
//! Items left out at the end of a track stand before an item that never came. A row of very many causes takes several
//! stretches, all but the last without an item.
//!
//! A shift is written with the item after it. Items left out just before a crash, with none after them, stand nowhere:
//! their numbers read as [Ahead](StoredItem::Ahead), as those of items that never came.
//!
//! The origin of the list says which run the feed numbered, before the list is defined. So a track whose first item has
//! not come has a source already.
//!
//! A store in memory drops its oldest pieces, and with them the start of the list. There the sink says the stretch again
//! in each new piece, as an item that goes on where the numbers are.
//!
//! A track without a list never came through a sink: its numbers are its own. The store hides the list from lanes, and a
//! source does not send it on: a copy of the run makes one of its own.

use std::collections::VecDeque;
use std::ops::Range;

use eventfull_core::{FeedStretchOwned, LeftOut, LeftOutCause, RunId, TrackId, WireVersion};
use eventfull_feed_api::GapCause;
use eventfull_store::describe::track_def_id;
use eventfull_store::{Described, HeldRelations, Placed, Refused, Store, StoreError};
use shrink_wrap::prelude::*;
use ww_tape::{
    Dimension, DimensionOwned, Ends, EventsDef, ItemNum, ItemsOwned, RelationDefOwned, RelationIndex, RelationTarget, RelationValues,
    TrackDefOwned, TrackKindOwned, TrackNum, TrackRepeat, TypeRefOwned,
};

use crate::sink::{ListLimit, SinkError};

/// The dimension that sets a list of numbers apart from the track it is of. No feed carries a track that has it.
pub const FEED_DIMENSION: &str = "eventfull.feed";

/// Its value.
const LIST_VALUE: &str = "numbers";

/// Path of [FeedStretch](eventfull_core::FeedStretch) in the bundle of `eventfull_core`.
const ITEM_PATH: &str = "FeedStretch";

/// The oldest wire of `eventfull_core` that has it.
const ITEM_WIRE: WireVersion = WireVersion::new(4, 18);

/// The relation that holds the number in this run.
const ITEM_RELATION: &str = "item";

/// The row in the origin of a list that names the run whose items the feed numbered.
///
/// The definition of the list cannot name it: in a project file each definition names the run that it is of.
pub(crate) const SOURCE_ROW: &str = "source_run";

/// Most entries of what was left out in the list of one track. Both the sink and a reader of the run hold the whole list,
/// a few MiB at this limit; a feed that goes past it is ended.
pub(crate) const SHIFTS_MAX: usize = 65_536;

/// Most entries of what was left out in one item of the list, so that it stays far below a block. More go to another.
pub(crate) const LEFT_OUT_MAX: usize = 256;

/// Most bytes of one item of the list: the item it names takes 40, each of [LEFT_OUT_MAX] entries less than 16. A longer
/// one is not decoded.
const STRETCH_BYTES_MAX: usize = 64 + LEFT_OUT_MAX * 16;

/// Most items of the list that one view holds: a stretch for each entry of [SHIFTS_MAX], and as many said again, one in
/// each piece of a store in memory.
const LIST_ITEMS_MAX: u64 = 2 * SHIFTS_MAX as u64;

/// Most bytes of the list that one read takes: 64 for each of [LIST_ITEMS_MAX]. A list of a sink that is full of
/// stretches of one entry takes less.
const LIST_BYTES_MAX: u64 = 64 * LIST_ITEMS_MAX;

/// Items of the feed that a run lacks at one place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Missing {
    /// The run's number of the item after them. At the end of a track no item has it.
    pub before: ItemNum,
    /// The feed's number of the first of them.
    pub first_item: ItemNum,
    /// How many.
    pub items: u64,
    /// Why, a cause after the other in the order of the items.
    ///
    /// Before the first item of the run they can be fewer than [items](Self::items): a feed that began at a later item
    /// has no cause for those before.
    pub left_out: Vec<LeftOut>,
}

/// The cause as a run keeps it.
pub(crate) fn kept_cause(cause: GapCause) -> LeftOutCause {
    match cause {
        GapCause::FellBehind => LeftOutCause::FellBehind,
        GapCause::MemoryLimit => LeftOutCause::MemoryLimit,
        GapCause::Removed => LeftOutCause::Removed,
        GapCause::Damaged => LeftOutCause::Damaged,
        GapCause::TooLarge => LeftOutCause::TooLarge,
        // of banks only, which have no list
        GapCause::NotRecorded | GapCause::SourceLost => LeftOutCause::SourceLost,
        GapCause::SourceLostUncounted => LeftOutCause::SourceLostUncounted,
        GapCause::Unknown(cause) => LeftOutCause::Unknown(cause),
    }
}

/// Adds `more` to `left_out`, to its last entry when the cause is the same.
pub(crate) fn add_left_out(left_out: &mut Vec<LeftOut>, more: LeftOut) {
    match left_out.last_mut() {
        Some(last) if last.cause == more.cause => last.items = last.items.saturating_add(more.items),
        _ => left_out.push(more),
    }
}

/// What a run holds of an item that a feed numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StoredItem {
    /// It is this item of the run.
    Here(ItemNum),
    /// It was left out.
    LeftOut,
    /// It has not come.
    Ahead,
    /// The part of the list that says it was dropped at the memory limit of the store, so nobody can say.
    Forgotten,
}

impl StoredItem {
    /// Its number in the run; None when the run is not known to hold it.
    pub fn item(self) -> Option<ItemNum> {
        match self {
            Self::Here(item) => Some(item),
            Self::LeftOut | Self::Ahead | Self::Forgotten => None,
        }
    }
}

/// Items that follow each other in the feed and in the run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stretch {
    /// The feed's number of the first
    feed: u64,
    /// Its number in the run
    stored: u64,
}

/// The stretches of a track, and where both numberings go on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stretches {
    /// Both numbers never decrease from one to the next. At most [SHIFTS_MAX] and one before them; empty before the first
    /// item
    held: VecDeque<Stretch>,
    /// Whether the first stretches are among them
    whole: bool,
    /// The feed's number of the next item
    feed: u64,
    /// The run's number of the next item
    stored: u64,
}

impl Stretches {
    /// Those of a track whose first item in the feed is `first`.
    pub(crate) fn starting(first: ItemNum) -> Self {
        Self { held: VecDeque::new(), whole: true, feed: first.get(), stored: 0 }
    }

    /// The feed's number of the next item.
    pub(crate) fn feed(&self) -> ItemNum {
        ItemNum::new(self.feed)
    }

    /// The run's number of the next item.
    pub(crate) fn stored(&self) -> ItemNum {
        ItemNum::new(self.stored)
    }

    /// Whether the feed can have `count` items more.
    pub(crate) fn has_room(&self, count: u64) -> bool {
        // the run never holds more items than the feed had
        self.feed.checked_add(count).is_some()
    }

    /// `count` items came and are stored, no more than there is [room](Self::has_room) for.
    pub(crate) fn add(&mut self, count: u64) {
        self.feed = self.feed.saturating_add(count);
        self.stored = self.stored.saturating_add(count);
    }

    /// `count` items were left out, no more than there is [room](Self::has_room) for.
    pub(crate) fn skip(&mut self, count: u64) {
        self.feed = self.feed.saturating_add(count);
    }

    /// The next item begins a stretch, unless it goes on where the last one is.
    pub(crate) fn begin(&mut self) {
        self.join(Stretch { feed: self.feed, stored: self.stored });
    }

    /// Adds stretch `next`, unless it says only that the last one goes on.
    fn join(&mut self, next: Stretch) {
        if self.held.back().is_none_or(|last| goes_on(last, &next) != Some(next.feed)) {
            self.held.push_back(next);
        }
    }

    /// The run holds the items before `end`; false, changing nothing, where its last stretch begins after that.
    fn reach(&mut self, end: u64) -> bool {
        let feed = match self.held.back() {
            Some(last) => end.checked_sub(last.stored).and_then(|on| last.feed.checked_add(on)),
            // nothing says what number an item has
            None if !self.whole => Some(u64::MAX),
            None => (end == 0).then_some(self.feed),
        };
        let Some(feed) = feed else { return false };
        (self.feed, self.stored) = (feed, end);
        true
    }

    /// What the run holds of the feed's `item`.
    pub(crate) fn find(&self, item: ItemNum) -> StoredItem {
        let item = item.get();
        if item >= self.feed {
            return StoredItem::Ahead;
        }
        let after = self.held.partition_point(|s| s.feed <= item);
        let Some(stretch) = after.checked_sub(1).and_then(|i| self.held.get(i)) else {
            return if self.whole { StoredItem::LeftOut } else { StoredItem::Forgotten };
        };
        let end = self.held.get(after).map_or(self.stored, |s| s.stored);
        let stored = item.checked_sub(stretch.feed).and_then(|on| stretch.stored.checked_add(on));
        match stored.filter(|n| *n < end) {
            Some(n) => StoredItem::Here(ItemNum::new(n)),
            None => StoredItem::LeftOut,
        }
    }

    /// The feed's number of the run's item `stored`, or of the next item of the feed for the number after the last.
    fn feed_item(&self, stored: ItemNum) -> Option<ItemNum> {
        let stored = stored.get();
        if stored > self.stored || (self.held.is_empty() && !self.whole) {
            return None;
        }
        if stored == self.stored {
            return Some(self.feed());
        }
        let after = self.held.partition_point(|s| s.stored <= stored);
        let stretch = after.checked_sub(1).and_then(|i| self.held.get(i))?;
        stretch.feed.checked_add(stored.checked_sub(stretch.stored)?).map(ItemNum::new)
    }
}

/// The id of the list of numbers of track `of`: that of its key with one dimension more.
fn list_id(of: &TrackDefOwned) -> TrackId {
    let dimensions = list_dimensions(of);
    let dimensions = dimensions.iter().map(|d| Dimension { name: &d.name, value: &d.value });
    TrackId(ww_tape::track_id(of.key, dimensions).get())
}

fn list_dimensions(of: &TrackDefOwned) -> Vec<DimensionOwned> {
    let mut dimensions = of.dimensions.clone();
    dimensions.push(DimensionOwned { name: FEED_DIMENSION.to_owned(), value: LIST_VALUE.to_owned() });
    dimensions.sort_by(|a, b| a.name.cmp(&b.name));
    dimensions
}

/// The row of the list's origin that names `run` as the source.
pub(crate) fn source_row(run: RunId) -> (String, String) {
    // read as one number, most significant byte first, the record prints as its bytes do
    let record = u128::from_be_bytes(run.record);
    (SOURCE_ROW.to_owned(), format!("{record:032x}{:016x}", run.nonce))
}

/// The run that the origin `rows` of a list names; None when they name none.
fn source_of(rows: &[(String, String)]) -> Option<RunId> {
    let (_, text) = rows.iter().find(|(name, _)| name == SOURCE_ROW)?;
    if text.len() != 48 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let (record, nonce) = text.split_at_checked(32)?;
    Some(RunId {
        record: u128::from_str_radix(record, 16).ok()?.to_be_bytes(),
        nonce: u64::from_str_radix(nonce, 16).ok()?,
    })
}

/// The definition of the list of numbers of track `of`, which run `by` writes.
pub(crate) fn list_def(of: &TrackDefOwned, by: RunId, number: TrackNum) -> TrackDefOwned {
    TrackDefOwned {
        number,
        key: of.key,
        clock: of.clock,
        dimensions: list_dimensions(of),
        items: ItemsOwned::ShrinkWrap(TypeRefOwned {
            wire: Some(ITEM_WIRE),
            ..eventfull_core::type_ref_owned(ITEM_PATH)
        }),
        label: format!("{}.numbers", of.label),
        repeat: TrackRepeat::Stream,
        kind: TrackKindOwned::Events(EventsDef { ends: Ends::Instants, flags: false }),
        owner: [0; 32],
        relations: vec![RelationDefOwned {
            name: ITEM_RELATION.to_owned(),
            target: Some(RelationTarget { run: by.record, track: ww_tape::TrackId::new(track_def_id(of).0) }),
            values: RelationValues::Stored,
            monotone: true,
            index: RelationIndex::None,
        }],
        defined_twice: false,
    }
}

/// Which items of a run the numbers of its feed are, read back from the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedNumbers {
    track: TrackId,
    /// The run the feed numbered; None without a list
    source: Option<RunId>,
    stretches: Stretches,
    /// In the order of the items
    missing: Vec<Missing>,
    /// The items of the list before this one are read, or were dropped
    listed: u64,
    /// The entries of what was left out in those read, at most [SHIFTS_MAX]
    told: usize,
    /// How many items of the list were decoded
    #[cfg(test)]
    decoded: Decoded,
}

/// A count that is no part of what the numbers say: any two are equal.
#[cfg(test)]
#[derive(Debug, Clone, Copy, Default)]
struct Decoded(u64);

#[cfg(test)]
impl PartialEq for Decoded {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

#[cfg(test)]
impl Eq for Decoded {}

/// What the new items of a list say.
struct Read {
    stretches: Vec<Stretch>,
    holes: Vec<Missing>,
    told: usize,
}

impl FeedNumbers {
    /// Those of track `track` of run `run`, as the sink that wrote the run left them.
    ///
    /// Without a list of numbers, they are the numbers of the run. Of a run still being written, it knows the sealed
    /// items.
    pub fn read(store: &Store, run: RunId, track: TrackId) -> Result<Self, SinkError> {
        let held = store.read_relations(run)?;
        if held.run().chain_of(track).described().track_by_id(track).is_none() {
            let described = store.described(run)?;
            if let Some(list) = described.track_by_id(track).map(list_id) {
                // defined a moment ago: no item of it is in the files
                let source = Self::source_in(&described, (track, list))?;
                return Ok(Self { source, ..Self::empty(track) });
            }
        }
        Self::of_held(&held, track)
    }

    /// As [read](Self::read), of the run as `held` has it: for a reader that goes on with the same view.
    pub fn of_held(held: &HeldRelations, track: TrackId) -> Result<Self, SinkError> {
        let mut numbers = Self::empty(track);
        numbers.follow(held)?;
        Ok(numbers)
    }

    /// Takes what the run got since the last read, as a newer view `held` of the same run has it: the end of the track,
    /// and the new items of the list. No other item of the list is read.
    ///
    /// What was known stays known where the store dropped it since. Where it dropped items of the list that were not read,
    /// only what is said after them is known, as for a new reader. An older view changes nothing. After an error the
    /// numbers are as they were.
    pub fn follow(&mut self, held: &HeldRelations) -> Result<(), SinkError> {
        let track = self.track;
        let broken = || SinkError::Shifts(track);
        let chain = held.run().chain_of(track);
        let list = list_id(chain.described().track_by_id(track).ok_or(unknown(track))?);
        // the chunks held, or those dropped where none is
        let dropped = chain.dropped(track)?.map_or(0, |d| d.items.end);
        let end = chain.last_chunk(track)?.map_or(0, |c| c.end_item()).max(dropped);
        let end = end.max(self.stretches.stored);
        // One view says both how many items there are and what the list says. The list is in the files before any item it
        // is about.
        let chain = held.run().chain_of(list);
        let Some(source) = Self::source_in(chain.described(), (track, list))? else {
            if self.source.is_none() {
                // the numbers are the run's own
                if self.stretches.held.is_empty() {
                    self.stretches.begin();
                }
                self.stretches.reach(end);
            }
            return Ok(());
        };
        if self.source.is_some_and(|known| known != source) {
            return Err(broken());
        }
        let last = chain.last_chunk(list)?.map(|c| c.end_item());
        let gone = chain.dropped(list)?.map_or(0, |d| d.items.end);
        let first = chain.first_chunk(list)?.map_or(gone, |c| c.first_item);
        let anew = self.source.is_none() || first > self.listed;
        // only the end of what is known can change
        let mut stretches = Stretches {
            held: self.stretches.held.back().filter(|_| !anew).copied().into_iter().collect(),
            whole: if anew { first == 0 } else { self.stretches.whole },
            feed: 0,
            stored: 0,
        };
        let from = first.max(self.listed);
        let read = match last.filter(|last| *last > from) {
            Some(last) => {
                let told = if anew { 0 } else { self.told };
                Self::read_list(held, (track, list), from..last, (&stretches, source, told))?
            }
            None => Read { stretches: vec![], holes: vec![], told: 0 },
        };
        read.stretches.iter().for_each(|s| stretches.join(*s));
        if !stretches.reach(end) {
            return Err(broken());
        }
        #[cfg(test)]
        {
            self.decoded.0 += read.stretches.len() as u64;
        }
        // it all holds: nothing before this changed what was known
        if anew {
            self.missing.clear();
            self.told = 0;
            self.stretches = stretches;
        } else {
            read.stretches.iter().for_each(|s| self.stretches.join(*s));
            (self.stretches.feed, self.stretches.stored) = (stretches.feed, stretches.stored);
        }
        read.holes.into_iter().for_each(|hole| self.add_missing(hole));
        self.told = self.told.saturating_add(read.told);
        self.listed = last.unwrap_or(from).max(from);
        self.source = Some(source);
        Ok(())
    }

    /// Those of a track without an item.
    fn empty(track: TrackId) -> Self {
        Self {
            track,
            source: None,
            stretches: Stretches::starting(ItemNum::ZERO),
            missing: Vec::new(),
            listed: 0,
            told: 0,
            #[cfg(test)]
            decoded: Decoded::default(),
        }
    }

    /// How many items of the list it has decoded, those of the first read included.
    #[cfg(test)]
    pub(crate) fn items_read(&self) -> u64 {
        self.decoded.0
    }

    /// The run that the feed of `track` numbered, as the origin of its `list` says; None when `described` has no list.
    fn source_in(described: &Described, (track, list): (TrackId, TrackId)) -> Result<Option<RunId>, SinkError> {
        if described.track_by_id(list).is_none() {
            return Ok(None);
        }
        let source = described.track_origins.get(&list).and_then(|rows| source_of(rows));
        source.map(Some).ok_or(SinkError::Shifts(track))
    }

    /// Adds `hole`, to the last one when both lie before the same item.
    fn add_missing(&mut self, hole: Missing) {
        match self.missing.last_mut() {
            Some(last) if last.before == hole.before => {
                last.items = last.items.saturating_add(hole.items);
                hole.left_out.into_iter().for_each(|l| add_left_out(&mut last.left_out, l));
            }
            _ => self.missing.push(hole),
        }
    }

    /// What the run holds of the feed's `item`.
    pub fn stored_item(&self, item: ItemNum) -> StoredItem {
        self.stretches.find(item)
    }

    /// The feed's number of the run's item `stored`, the reverse of [stored_item](Self::stored_item); None past the end of
    /// the run, and where the list that said it was dropped.
    ///
    /// The number after the last item is answered with the number that the feed goes on at.
    pub fn feed_item(&self, stored: ItemNum) -> Option<ItemNum> {
        self.stretches.feed_item(stored)
    }

    /// Every place where the run lacks items of the feed, in order, those at the end of the track included.
    ///
    /// Items before the part of the list that is still held are not among them.
    pub fn missing(&self) -> &[Missing] {
        &self.missing
    }

    /// What is missing just before the run's `item`, so between it and the one before; None when nothing is.
    ///
    /// The number after the last item asks for what was left out at the end.
    pub fn missing_before(&self, item: ItemNum) -> Option<&Missing> {
        let at = self.missing.binary_search_by_key(&item, |m| m.before).ok()?;
        self.missing.get(at)
    }

    /// The run whose items the feed numbered; None for a track that came through no feed.
    ///
    /// It is known from the definition of the track on, before its first item too.
    pub fn source(&self) -> Option<RunId> {
        self.source
    }

    /// Reads items `new` of list `list` of `track`, which follow what `known` holds; `told` entries were read before.
    ///
    /// Every limit is checked before what it bounds is decoded or kept.
    fn read_list(
        held: &HeldRelations,
        (track, list): (TrackId, TrackId),
        new: Range<u64>,
        (known, source, told): (&Stretches, RunId, usize),
    ) -> Result<Read, SinkError> {
        let broken = || SinkError::Shifts(track);
        let past = |limit| SinkError::ListTooLarge { track, limit };
        if new.end.saturating_sub(new.start) > LIST_ITEMS_MAX {
            return Err(past(ListLimit::Items));
        }
        let relations = held.relations(list)?;
        let relation = relations.relation(ITEM_RELATION).ok_or_else(broken)?;
        // a batch at a time, so no more than one is in memory as bytes
        let reads = held.run().chain_of(list).event_reads(list)?;
        let mut read = Read { stretches: vec![], holes: vec![], told: 0 };
        let (mut ordinal, mut bytes) = (new.start, 0u64);
        for item in reads.iter_items(new.clone()) {
            let item = item?;
            if item.payload.len() > STRETCH_BYTES_MAX {
                return Err(past(ListLimit::StretchBytes));
            }
            bytes = bytes.saturating_add(u64::try_from(item.payload.len()).unwrap_or(u64::MAX));
            if bytes > LIST_BYTES_MAX {
                return Err(past(ListLimit::Bytes));
            }
            let FeedStretchOwned { item: of, left_out } =
                FeedStretchOwned::from_ww_bytes_owned(&item.payload).map_err(StoreError::Encode)?;
            if left_out.len() > LEFT_OUT_MAX {
                return Err(past(ListLimit::Causes));
            }
            read.told = read.told.saturating_add(left_out.len());
            if told.saturating_add(read.told) > SHIFTS_MAX {
                return Err(past(ListLimit::Shifts));
            }
            let name = relations.name(Placed::Run(item.ordinal)).ok_or_else(broken)?;
            let stored = relations.value(&name, relation)?.ok_or_else(broken)?;
            if of.track != track || of.run != source || item.ordinal != ordinal {
                return Err(broken());
            }
            ordinal = ordinal.saturating_add(1);
            let next = Stretch { feed: of.ordinal, stored };
            let from = match read.stretches.last().or(known.held.back()) {
                Some(last) => Some(goes_on(last, &next).ok_or_else(broken)?),
                // the first is written with the first item
                None if known.whole && stored > 0 => return Err(broken()),
                None => known.whole.then_some(0),
            };
            let hole = missing_items(from, &next, left_out).ok_or_else(broken)?;
            if hole.items > 0 {
                read.holes.push(hole);
            }
            read.stretches.push(next);
        }
        // one that is lost leaves a hole in the list
        if ordinal == new.end { Ok(read) } else { Err(broken()) }
    }
}

/// The feed's number after the last item of stretch `last`, where `next` begins after it; None when it cannot: the feed
/// had at least the items that the run holds.
fn goes_on(last: &Stretch, next: &Stretch) -> Option<u64> {
    let held = next.stored.checked_sub(last.stored)?;
    last.feed.checked_add(held).filter(|after| *after <= next.feed)
}

/// What is missing before stretch `next`; None when `left_out` does not add up to it.
///
/// `from` is the feed's number after the item before, None where the stretch before is no longer held.
fn missing_items(from: Option<u64>, next: &Stretch, left_out: Vec<LeftOut>) -> Option<Missing> {
    if left_out.iter().any(|l| l.items == 0) {
        return None;
    }
    let named = left_out.iter().try_fold(0u64, |sum, l| sum.checked_add(l.items))?;
    let first_item = match from {
        Some(from) => from,
        None => next.feed.checked_sub(named)?,
    };
    let items = next.feed.checked_sub(first_item)?;
    // only a feed that began at a later item has no cause for those before
    let told = if next.stored == 0 { named <= items } else { named == items };
    told.then_some(Missing {
        before: ItemNum::new(next.stored),
        first_item: ItemNum::new(first_item),
        items,
        left_out,
    })
}

fn unknown(id: TrackId) -> SinkError {
    SinkError::Store(StoreError::Refused(Refused::UnknownTrackId { id }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn here(n: u64) -> StoredItem {
        StoredItem::Here(ItemNum::new(n))
    }

    fn find(s: &Stretches, item: u64) -> StoredItem {
        s.find(ItemNum::new(item))
    }

    #[test]
    fn a_hole_whose_causes_do_not_add_up_is_refused() {
        let next = Stretch { feed: 30, stored: 20 };
        let of = |items| vec![LeftOut { cause: LeftOutCause::Removed, items }];
        let first = |m: Option<Missing>| m.map(|m| (m.first_item.get(), m.items));
        assert_eq!(first(missing_items(Some(20), &next, of(10))), Some((20, 10)), "10 lack and 10 are told");
        assert_eq!(missing_items(Some(20), &next, of(9)), None, "one is not told");
        assert_eq!(missing_items(Some(20), &next, of(11)), None, "one too many");
        assert_eq!(missing_items(Some(30), &next, of(0)), None, "an entry of nothing");
        let twice = [of(u64::MAX), of(11)].concat();
        assert_eq!(missing_items(Some(20), &next, twice), None, "a sum past the last number");
        assert_eq!(first(missing_items(None, &next, of(4))), Some((26, 4)), "the stretch before is let go");
        let start = Stretch { feed: 30, stored: 0 };
        assert_eq!(first(missing_items(Some(0), &start, of(4))), Some((0, 30)), "it began at item 26");
    }

    #[test]
    fn a_number_in_a_gap_is_no_item() {
        let mut s = Stretches::starting(ItemNum::ZERO);
        s.begin();
        s.add(10);
        s.skip(5);
        assert_eq!(find(&s, 12), StoredItem::LeftOut, "the gap is still open");
        assert_eq!(find(&s, 15), StoredItem::Ahead, "the item after the gap has not come");
        s.begin();
        s.add(3);
        let found: Vec<_> = [9, 10, 14, 15, 17, 18].into_iter().map(|n| find(&s, n)).collect();
        let expected = [
            here(9),
            StoredItem::LeftOut,
            StoredItem::LeftOut,
            here(10),
            here(12),
            StoredItem::Ahead,
        ];
        assert_eq!(found, expected, "items 10 to 14 were left out");
    }

    #[test]
    fn a_number_before_the_first_item_is_no_item() {
        let mut s = Stretches::starting(ItemNum::new(100));
        s.begin();
        s.add(2);
        let found: Vec<_> = [0, 99, 100, 101, 102].into_iter().map(|n| find(&s, n)).collect();
        assert_eq!(
            found,
            [StoredItem::LeftOut, StoredItem::LeftOut, here(0), here(1), StoredItem::Ahead],
            "the feed starts at 100"
        );
    }

    #[test]
    fn each_stored_item_leads_back_to_its_number_in_the_feed() {
        let mut s = Stretches::starting(ItemNum::new(100));
        let back = |s: &Stretches, n| s.feed_item(ItemNum::new(n)).map(ItemNum::get);
        assert_eq!(back(&s, 0), Some(100), "the first to come");
        s.begin();
        s.add(3);
        s.skip(5);
        assert_eq!((back(&s, 2), back(&s, 3)), (Some(102), Some(108)), "the next one comes after the gap");
        s.begin();
        s.add(2);
        for stored in 0..5 {
            let feed = s.feed_item(ItemNum::new(stored)).expect("an item of the run");
            assert_eq!(s.find(feed), here(stored), "there and back, item {stored}");
        }
        assert_eq!((back(&s, 5), back(&s, 6)), (Some(110), None), "the next one, and nothing past it");
    }

    #[test]
    fn a_stretch_said_again_changes_nothing() {
        let mut s = Stretches::starting(ItemNum::new(7));
        s.begin();
        s.add(5);
        let before = s.clone();
        s.begin();
        assert_eq!(s, before, "it goes on where it was");
        s.skip(1);
        s.begin();
        assert_eq!(s.held.len(), 2, "one that shifts is kept");
    }

    #[test]
    fn the_source_of_a_list_reads_back_and_nothing_else_does() {
        let run = RunId { record: *b"0123456789abcdef", nonce: 0xfe00_0000_0000_0001 };
        let (name, value) = source_row(run);
        let read = |value: &str| source_of(&[("module".to_owned(), "x".to_owned()), (name.clone(), value.to_owned())]);
        assert_eq!(read(&value), Some(run), "the row {value}");
        let multi_byte = "\u{e9}".repeat(24);
        for wrong in ["", &value[1..], &format!("{value}0"), &value.replace('0', "+"), &multi_byte] {
            assert_eq!(read(wrong), None, "not a run: {wrong}");
        }
        assert_eq!(source_of(&[]), None, "no row");
    }

    #[test]
    fn numbers_whose_stretch_was_dropped_are_forgotten_and_not_guessed() {
        let mut none = Stretches { whole: false, ..Stretches::starting(ItemNum::ZERO) };
        assert!(none.reach(20), "20 items, and no list");
        assert_eq!([0, 19, 20, 500].map(|n| find(&none, n)), [StoredItem::Forgotten; 4], "nothing says where they are");
        assert_eq!([0, 19, 20].map(|n| none.feed_item(ItemNum::new(n))), [None; 3], "nor what they were");
        let last = Stretches {
            held: VecDeque::from([Stretch { feed: 30, stored: 12 }]),
            whole: false,
            feed: 38,
            stored: 20,
        };
        assert_eq!(
            [29, 30, 38].map(|n| find(&last, n)),
            [StoredItem::Forgotten, here(12), StoredItem::Ahead],
            "the last is held"
        );
        let back = [11, 12, 20].map(|n| last.feed_item(ItemNum::new(n)));
        assert_eq!(back, [None, Some(ItemNum::new(30)), Some(ItemNum::new(38))], "from the first held on");
    }
}
