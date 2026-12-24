//! Which stored item a feed's number is, where items were left out.
//!
//! A run numbers the items it holds from 0 without a hole, so after items left out its numbers are not those of the
//! feed. A stretch is a row of items that follow each other in both. Where one begins, [StoreSink](crate::StoreSink)
//! writes an item to a track beside the fed one, its list of numbers:
//!
//! - its payload is an [ItemRef]: the item in the run the feed came from,
//! - its relation `item` is the number of that item in this run,
//! - its start is that of the item.
//!
//! A track without such a list has the numbers of the feed. The store hides the list from lanes, and a source does not
//! send it on: a copy of the run makes one of its own.

use std::collections::VecDeque;

use eventfull_core::{ItemRef, RunId, TrackId};
use eventfull_store::describe::track_def_id;
use eventfull_store::{HeldRelations, Placed, Refused, Store, StoreError};
use shrink_wrap::prelude::*;
use ww_tape::{
    DimensionOwned, Ends, EventsDef, ItemNum, ItemsOwned, RelationDefOwned, RelationIndex, RelationTarget, RelationValues, TrackDefOwned,
    TrackKindOwned, TrackNum, TrackRepeat,
};

use crate::sink::SinkError;

/// The dimension that sets a list of numbers apart from the track it is of. No feed carries a track that has it.
pub const FEED_DIMENSION: &str = "eventfull.feed";

/// Its value.
const LIST_VALUE: &str = "numbers";

/// Path of [ItemRef] in the bundle of `eventfull_core`.
const ITEM_PATH: &str = "ItemRef";

/// The relation that holds the number in this run.
const ITEM_RELATION: &str = "item";

/// Most stretches of a track that a sink keeps in memory, 1 MiB of them. The run keeps every one.
pub(crate) const STRETCHES_HELD_MAX: usize = 65_536;

/// What a run holds of an item that a feed numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StoredItem {
    /// It is this item of the run.
    Here(ItemNum),
    /// It was left out.
    LeftOut,
    /// It has not come.
    Ahead,
    /// It lies before the part of the list that is still held, so nobody can say here.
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
    /// Both numbers never decrease from one to the next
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

    /// The next item begins a stretch.
    pub(crate) fn begin(&mut self) {
        if self.held.len() >= STRETCHES_HELD_MAX {
            self.held.pop_front();
            self.whole = false;
        }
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
}

/// The definition of the list of numbers of track `of`, which run `by` writes.
pub(crate) fn list_def(of: &TrackDefOwned, by: RunId, number: TrackNum) -> TrackDefOwned {
    let mut dimensions = of.dimensions.clone();
    dimensions.push(DimensionOwned { name: FEED_DIMENSION.to_owned(), value: LIST_VALUE.to_owned() });
    dimensions.sort_by(|a, b| a.name.cmp(&b.name));
    TrackDefOwned {
        number,
        key: of.key,
        clock: of.clock,
        dimensions,
        items: ItemsOwned::ShrinkWrap(eventfull_core::type_ref_owned(ITEM_PATH)),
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
}

impl FeedNumbers {
    /// Those of track `track` of run `run`, as the sink that wrote the run left them.
    ///
    /// Without a list of numbers, the numbers are those of the feed. Of a run still being written, it knows the sealed
    /// items.
    pub fn read(store: &Store, run: RunId, track: TrackId) -> Result<Self, SinkError> {
        // what the definitions name, a reader taken after them has
        let described = store.described(run)?;
        let held = store.read_relations(run)?;
        let def = described.track_by_id(track).ok_or(unknown(track))?;
        let end = held.run().chain_of(track).chunks(track)?.iter().map(|c| c.end_item()).max().unwrap_or(0);
        let list = track_def_id(&list_def(def, run, def.number));
        if described.track_by_id(list).is_some() {
            return Self::of_list(&held, (track, list), end);
        }
        let mut stretches = Stretches::starting(ItemNum::ZERO);
        stretches.add(end);
        Ok(Self { source: None, stretches })
    }

    /// What the run holds of the feed's `item`.
    pub fn stored_item(&self, item: ItemNum) -> StoredItem {
        self.stretches.find(item)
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
        let mut stretches = VecDeque::with_capacity(read.items.len().saturating_add(1));
        // a memory bound drops the first items of a list
        let whole = read.items.first().is_none_or(|i| i.ordinal == 0);
        let mut ordinal = read.items.first().map_or(0, |i| i.ordinal);
        for item in &read.items {
            let of = ItemRef::from_ww_bytes(&item.payload).map_err(StoreError::Encode)?;
            let name = relations.name(Placed::Run(item.ordinal)).ok_or_else(broken)?;
            let stored = relations.value(&name, relation)?.ok_or_else(broken)?;
            if of.track != track || *source.get_or_insert(of.run) != of.run || item.ordinal != ordinal {
                return Err(broken());
            }
            ordinal = ordinal.saturating_add(1);
            let next = Stretch { feed: of.ordinal, stored };
            if stretches.is_empty() && whole && stored > 0 {
                // the numbers were equal up to there, and nothing says so
                stretches.push_back(Stretch { feed: 0, stored: 0 });
            }
            if stretches.back().is_some_and(|last| !follows(last, &next)) {
                return Err(broken());
            }
            stretches.push_back(next);
        }
        if stretches.is_empty() {
            // defined, and its first item is not written
            stretches.push_back(Stretch { feed: 0, stored: 0 });
        }
        let last = stretches.back().copied().ok_or_else(broken)?;
        let on = end.checked_sub(last.stored).ok_or_else(broken)?;
        let stretches = Stretches {
            held: stretches,
            whole,
            feed: last.feed.saturating_add(on),
            stored: end,
        };
        Ok(Self { source, stretches })
    }
}

/// Whether `next` can come after `last`: the feed had at least the items that the run holds.
fn follows(last: &Stretch, next: &Stretch) -> bool {
    match (next.feed.checked_sub(last.feed), next.stored.checked_sub(last.stored)) {
        (Some(feed), Some(stored)) => feed >= stored,
        _ => false,
    }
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
    fn stretches_past_the_bound_are_forgotten_and_not_guessed() {
        let mut s = Stretches::starting(ItemNum::ZERO);
        s.add(1);
        for _ in 0..STRETCHES_HELD_MAX {
            s.skip(1);
            s.begin();
            s.add(1);
        }
        assert_eq!(s.held.len(), STRETCHES_HELD_MAX, "no more are held");
        assert_eq!(find(&s, 0), StoredItem::Forgotten, "the first stretch was let go");
        assert_eq!(find(&s, 2), here(1), "the second is held");
        assert_eq!(find(&s, 3), StoredItem::LeftOut, "and the gap after it");
    }
}
