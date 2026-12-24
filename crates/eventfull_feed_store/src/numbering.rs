//! The numbers under which a track of a run goes that itself came through a feed.
//!
//! Such a run numbers the items it holds without a hole, and its list says which numbers the first feed gave them
//! ([FeedNumbers]). A source sends them under those, and each hole as gaps with their causes, so a copy of a copy names
//! the items of the first run.
//!
//! A run may be written while it is sent. Its writer seals a shift in the list before it takes any item after it, so a
//! list read after an item was given has every shift up to that item.

use std::ops::Range;

use eventfull_core::{LeftOutCause, RunId, TrackId};
use eventfull_feed_api::{Gap, GapCause};
use eventfull_store::describe::{Described, track_def_id};
use eventfull_store::{HeldRelations, RunReader, Store, StoreError};
use ww_tape::{ItemNum, TrackNum};

use crate::numbers::{FeedNumbers, Missing, StoredItem, list_def};
use crate::sink::SinkError;
use crate::source::SourceError;

/// Whose numbers a track has, decided once for all attaches of a source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Numbering {
    /// The run that numbered the items first
    pub(crate) source: RunId,
    /// The first item in its numbers that can go: those before have no cause that a gap could name, or their numbers are
    /// no longer known
    pub(crate) start: ItemNum,
}

impl Numbering {
    /// That of track `track` of `run`; None when the run's own numbers go, under its own name.
    ///
    /// So go those of a track without a shift, also when one comes later: the numbers of the run are right then too, and
    /// nothing said whose they were first.
    pub(crate) fn of(store: &Store, (run, track): (RunId, TrackId), described: &Described) -> Result<Option<Self>, SourceError> {
        let Some(numbers) = CopiedTrack::read(store, (run, track), described)? else {
            return Ok(None);
        };
        let Some(source) = numbers.numbers.source() else {
            return Ok(None);
        };
        Ok(Some(Self { source, start: ItemNum::new(numbers.start()?) }))
    }
}

/// The two numberings of a track of a copy, and where the feed is in them.
#[derive(Debug)]
pub(crate) struct CopiedTrack {
    run: RunId,
    track: TrackId,
    list: TrackId,
    numbers: FeedNumbers,
    /// Up to which item of the run `numbers` was read
    end: u64,
    /// How many items the list had then
    listed: u64,
    /// The first feed's number after the last one that went
    next: u64,
}

impl CopiedTrack {
    /// Track `track` of `run`; None when it has no list of numbers.
    pub(crate) fn read(store: &Store, (run, track): (RunId, TrackId), described: &Described) -> Result<Option<Self>, SourceError> {
        let Some(def) = described.track_by_id(track) else {
            return Ok(None);
        };
        let list = track_def_id(&list_def(def, run, def.number));
        if described.track_by_id(list).is_none() {
            return Ok(None);
        }
        let held = store.read_relations(run).map_err(SourceError::Store)?;
        if held.run().chain_of(track).described().track_by_id(track).is_none() {
            // defined a moment ago: no item of it is in the files
            return Ok(None);
        }
        let (end, listed) = ends(&held, track, list).map_err(SourceError::Store)?;
        let numbers = FeedNumbers::of_held(&held, track).map_err(SourceError::Numbers)?;
        Ok(Some(Self { run, track, list, numbers, end, listed, next: 0 }))
    }

    /// The first number that can go.
    fn start(&self) -> Result<u64, SourceError> {
        let first = self.numbers.missing().first();
        if self.numbers.stored_item(ItemNum::ZERO) == StoredItem::Forgotten {
            return first.map(after).ok_or_else(|| self.unknown());
        }
        Ok(first.filter(|m| m.before == ItemNum::ZERO).map_or(0, named_from))
    }

    /// Goes on at the first feed's number `asked`: the run's item to read from. None where the run cannot say which.
    pub(crate) fn go_on(&mut self, asked: ItemNum) -> Option<u64> {
        let stored = match self.numbers.stored_item(asked) {
            StoredItem::Here(item) => item.get(),
            StoredItem::LeftOut => {
                let holds = |m: &&Missing| (m.first_item.get()..after(m)).contains(&asked.get());
                self.numbers.missing().iter().find(holds)?.before.get()
            }
            StoredItem::Ahead => {
                let known = self.known_end()?;
                self.end.checked_add(asked.get().checked_sub(known.get())?)?
            }
            StoredItem::Forgotten => return None,
        };
        self.next = asked.get();
        Some(stored)
    }

    /// The first feed's number of the run's item `stored`. For the one after the last, the number the feed goes on at.
    pub(crate) fn feed_item(&self, stored: u64) -> Option<u64> {
        let known = stored.min(self.end);
        self.numbers.feed_item(ItemNum::new(known))?.get().checked_add(stored - known)
    }

    /// The first feed's number after the last item known.
    pub(crate) fn known_end(&self) -> Option<ItemNum> {
        self.numbers.feed_item(ItemNum::new(self.end))
    }

    /// The items `items` of the run go, or its end where they are none: the gaps before them, and the number of the
    /// first.
    pub(crate) fn place(&mut self, store: &Store, number: TrackNum, items: &Range<u64>) -> Result<(Vec<Gap>, ItemNum), SourceError> {
        self.follow(store, items)?;
        let mut gaps = Gaps { number, gaps: Vec::new(), next: self.next };
        for missing in self.missing(items) {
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

    /// The items `items` of the run do not go, for `cause`: gaps of them and of what the run itself lacks between them.
    ///
    /// Where the list was dropped with the items, what the run lacked there counts as dropped too: the number of items is
    /// known, their cause is not kept.
    pub(crate) fn leave_out(
        &mut self,
        store: &Store,
        number: TrackNum,
        items: &Range<u64>,
        cause: GapCause,
    ) -> Result<Vec<Gap>, SourceError> {
        self.follow(store, items)?;
        let mut gaps = Gaps { number, gaps: Vec::new(), next: self.next };
        for missing in self.missing(items) {
            gaps.up_to(named_from(missing), cause);
            gaps.hole(missing).ok_or(SourceError::UnknownCause(self.track))?;
        }
        let last = items.end.checked_sub(1).and_then(|last| self.feed_item(last)?.checked_add(1));
        // the last one is before what is held of the list, the next one after it
        let hole = || self.numbers.missing_before(ItemNum::new(items.end)).map(named_from);
        let end = last.or_else(hole).filter(|end| *end >= gaps.next).ok_or_else(|| self.unknown())?;
        gaps.up_to(end, cause);
        self.next = end;
        Ok(gaps.gaps)
    }

    /// Where the run lacks items just before one of `items`; before its end where they are none.
    fn missing(&self, items: &Range<u64>) -> &[Missing] {
        let missing = self.numbers.missing();
        let from = missing.partition_point(|m| m.before.get() < items.start);
        let to = missing.partition_point(|m| m.before.get() < items.end.max(items.start.saturating_add(1)));
        missing.get(from..to).unwrap_or_default()
    }

    /// Reads the list again where it may have grown: for items after those known, and for the end of the track.
    fn follow(&mut self, store: &Store, items: &Range<u64>) -> Result<(), SourceError> {
        if items.end <= self.end && !items.is_empty() {
            return Ok(());
        }
        let held = store.read_relations(self.run).map_err(SourceError::Store)?;
        let (end, listed) = ends(&held, self.track, self.list).map_err(SourceError::Store)?;
        // without a shift more, the numbers go on as they did
        if listed != self.listed {
            self.numbers = FeedNumbers::of_held(&held, self.track).map_err(SourceError::Numbers)?;
            (self.end, self.listed) = (end, listed);
        }
        Ok(())
    }

    /// The list does not say what number an item has.
    fn unknown(&self) -> SourceError {
        SourceError::Numbers(SinkError::Shifts(self.track))
    }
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
    fn hole(&mut self, missing: &Missing) -> Option<()> {
        let mut end = named_from(missing);
        if end > self.next {
            // items before it are not accounted for, which the caller sees by `next`
            return Some(());
        }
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
        LeftOutCause::Unknown(_) => return None,
    })
}

/// Up to which item the files have track `track` and its list `list`.
fn ends(held: &HeldRelations, track: TrackId, list: TrackId) -> Result<(u64, u64), StoreError> {
    Ok((end_of(held.run(), track)?, end_of(held.run(), list)?))
}

fn end_of(run: &RunReader, track: TrackId) -> Result<u64, StoreError> {
    let chain = run.chain_of(track);
    match chain.last_chunk(track)? {
        Some(chunk) => Ok(chunk.end_item()),
        None => Ok(chain.dropped(track)?.map_or(0, |d| d.items.end)),
    }
}

#[cfg(test)]
mod tests {
    use eventfull_core::LeftOut;

    use super::*;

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
    fn items_without_a_cause_get_none_made_up() {
        let hole = missing(0, 30, &[(LeftOutCause::Removed, 4)]);
        assert_eq!(gaps(26, &hole), vec![(26, 4, GapCause::Removed)], "the feed before began at item 26");
        assert_eq!(gaps(0, &hole), vec![], "nothing says why the first 26 lack");
    }

    #[test]
    fn a_cause_of_a_later_version_is_not_replaced() {
        let hole = missing(10, 7, &[(LeftOutCause::Unknown(77), 4), (LeftOutCause::Removed, 3)]);
        let mut early = Gaps { number: TrackNum::new(1), gaps: vec![], next: 10 };
        assert_eq!(early.hole(&hole), None, "no receiver takes it");
        assert_eq!(gaps(14, &hole), vec![(14, 3, GapCause::Removed)], "a feed past it does not name it");
    }
}
