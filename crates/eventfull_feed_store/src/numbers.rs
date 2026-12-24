//! Which stored item a feed's number is, where items were left out.
//!
//! A run numbers the items it holds from 0 without a hole, so after items left out its numbers are not those of the
//! feed. A stretch is a row of items that follow each other in both. Where one begins, [StoreSink](crate::StoreSink)
//! writes an item to a track beside the fed one, its list of numbers:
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
//! A track without such a list has the numbers of the feed. The store hides the list from lanes, and a source does not
//! send it on: a copy of the run makes one of its own.

use std::collections::VecDeque;

use eventfull_core::{FeedStretchOwned, LeftOut, LeftOutCause, RunId, TrackId, WireVersion};
use eventfull_feed_api::GapCause;
use eventfull_store::describe::track_def_id;
use eventfull_store::{HeldRelations, Placed, Refused, Store, StoreError};
use shrink_wrap::prelude::*;
use ww_tape::{
    Dimension, DimensionOwned, Ends, EventsDef, ItemNum, ItemsOwned, RelationDefOwned, RelationIndex, RelationTarget, RelationValues,
    TrackDefOwned, TrackKindOwned, TrackNum, TrackRepeat, TypeRefOwned,
};

use crate::sink::SinkError;

/// The dimension that sets a list of numbers apart from the track it is of. No feed carries a track that has it.
pub const FEED_DIMENSION: &str = "eventfull.feed";

/// Its value.
const LIST_VALUE: &str = "numbers";

/// Path of [FeedStretch](eventfull_core::FeedStretch) in the bundle of `eventfull_core`.
const ITEM_PATH: &str = "FeedStretch";

/// The oldest wire of `eventfull_core` that has it.
const ITEM_WIRE: WireVersion = WireVersion::new(4, 17);

/// The relation that holds the number in this run.
const ITEM_RELATION: &str = "item";

/// Most entries of what was left out in the list of one track, a stretch without one counted as one. Both the sink and a
/// reader of the run hold the whole list, a few MiB at this limit; a feed that goes past it is ended.
pub(crate) const SHIFTS_MAX: usize = 65_536;

/// Most entries of what was left out in one item of the list, so that it stays far below a block. More go to another.
pub(crate) const LEFT_OUT_MAX: usize = 256;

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
    /// Both numbers never decrease from one to the next. At most [SHIFTS_MAX] and one before them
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
        let equal = Stretch { feed: 0, stored: 0 };
        Self {
            held: (first == ItemNum::ZERO).then_some(equal).into_iter().collect(),
            whole: true,
            feed: first.get(),
            stored: 0,
        }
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

    /// Those of a track of `stored` items whose whole list was dropped: nothing says which items of the feed they are.
    fn forgotten(stored: u64) -> Self {
        Self { held: VecDeque::new(), whole: false, feed: u64::MAX, stored }
    }

    /// The next item begins a stretch.
    pub(crate) fn begin(&mut self) {
        self.held.push_back(Stretch { feed: self.feed, stored: self.stored });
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
    /// The run the feed numbered; None without a list
    source: Option<RunId>,
    stretches: Stretches,
    /// In the order of the items
    missing: Vec<Missing>,
}

impl FeedNumbers {
    /// Those of track `track` of run `run`, as the sink that wrote the run left them.
    ///
    /// Without a list of numbers, the numbers are those of the feed. Of a run still being written, it knows the sealed
    /// items.
    pub fn read(store: &Store, run: RunId, track: TrackId) -> Result<Self, SinkError> {
        let held = store.read_relations(run)?;
        let written = held.run().chain_of(track).described().track_by_id(track).is_some();
        if !written && store.described(run)?.track_by_id(track).is_some() {
            // defined a moment ago: no item of it is in the files
            return Ok(Self::equal(0));
        }
        Self::of_held(&held, track)
    }

    /// As [read](Self::read), of the run as `held` has it: for a reader that goes on with the same view.
    pub fn of_held(held: &HeldRelations, track: TrackId) -> Result<Self, SinkError> {
        let chain = held.run().chain_of(track);
        // One view says both how many items there are and whether there is a list. The list is in the files before any
        // item it is about, so a view without it has no item with another number.
        let described = chain.described();
        let list = list_id(described.track_by_id(track).ok_or(unknown(track))?);
        // the chunks held, or those dropped where none is
        let dropped = chain.dropped(track)?.map_or(0, |d| d.items.end);
        let end = chain.chunks(track)?.iter().map(|c| c.end_item()).max().unwrap_or(0).max(dropped);
        if described.track_by_id(list).is_none() {
            return Ok(Self::equal(end));
        }
        let chain = held.run().chain_of(list);
        match chain.chunks(list)?.iter().map(|c| c.end_item()).max() {
            // no sink writes a longer one, so it is not read into memory
            Some(listed) if usize::try_from(listed).map_or(true, |n| n > SHIFTS_MAX) => Err(SinkError::Shifts(track)),
            Some(_) => Self::of_list(held, (track, list), end),
            None if chain.dropped(list)?.is_some() => Ok(Self { stretches: Stretches::forgotten(end), ..Self::equal(end) }),
            // defined, and its first item is not written
            None => Ok(Self::equal(end)),
        }
    }

    /// Those of a track of `end` items without a shift.
    fn equal(end: u64) -> Self {
        let mut stretches = Stretches::starting(ItemNum::ZERO);
        stretches.add(end);
        Self { source: None, stretches, missing: Vec::new() }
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

    /// The run whose items the feed numbered; None when the numbers are the same and so nothing names it.
    pub fn source(&self) -> Option<RunId> {
        self.source
    }

    /// Reads list `list` of `track`, which has items up to `end`.
    fn of_list(held: &HeldRelations, (track, list): (TrackId, TrackId), end: u64) -> Result<Self, SinkError> {
        let broken = || SinkError::Shifts(track);
        let read = held.run().chain_of(list).items(list, None)?;
        if read.stopped.is_some() {
            return Err(broken());
        }
        let relations = held.relations(list)?;
        let relation = relations.relation(ITEM_RELATION).ok_or_else(broken)?;
        let mut source = None;
        let mut missing: Vec<Missing> = Vec::new();
        let mut stretches = VecDeque::with_capacity(read.items.len().saturating_add(1));
        // a memory bound drops the first items of a list
        let whole = read.items.first().is_none_or(|i| i.ordinal == 0);
        let mut ordinal = read.items.first().map_or(0, |i| i.ordinal);
        let mut told = 0usize;
        for item in &read.items {
            let FeedStretchOwned { item: of, left_out } =
                FeedStretchOwned::from_ww_bytes_owned(&item.payload).map_err(StoreError::Encode)?;
            let name = relations.name(Placed::Run(item.ordinal)).ok_or_else(broken)?;
            let stored = relations.value(&name, relation)?.ok_or_else(broken)?;
            if of.track != track || *source.get_or_insert(of.run) != of.run || item.ordinal != ordinal {
                return Err(broken());
            }
            told = told.saturating_add(left_out.len());
            if told > SHIFTS_MAX {
                return Err(broken());
            }
            ordinal = ordinal.saturating_add(1);
            let next = Stretch { feed: of.ordinal, stored };
            if stretches.is_empty() && whole && stored > 0 {
                // the numbers were equal up to there, and nothing says so
                stretches.push_back(Stretch { feed: 0, stored: 0 });
            }
            let from = match stretches.back() {
                Some(last) => Some(goes_on(last, &next).ok_or_else(broken)?),
                None => whole.then_some(0),
            };
            let hole = missing_items(from, &next, left_out).ok_or_else(broken)?;
            match missing.last_mut() {
                Some(last) if last.before == hole.before => {
                    last.items = last.items.saturating_add(hole.items);
                    hole.left_out.into_iter().for_each(|l| add_left_out(&mut last.left_out, l));
                }
                _ => missing.push(hole),
            }
            stretches.push_back(next);
        }
        let last = stretches.back().copied().ok_or_else(broken)?;
        let on = end.checked_sub(last.stored).ok_or_else(broken)?;
        let stretches = Stretches {
            held: stretches,
            whole,
            feed: last.feed.saturating_add(on),
            stored: end,
        };
        Ok(Self { source, stretches, missing })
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
    fn numbers_whose_stretch_was_dropped_are_forgotten_and_not_guessed() {
        let none = Stretches::forgotten(20);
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
