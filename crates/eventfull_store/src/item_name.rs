//! What a read names an item by: an [ItemRef] once its chunk is sealed, a [ProvisionalItem] while it is open.
//!
//! An open item's ordinal may still move: an item that comes later with an earlier start goes before it, until the
//! item is final ([TrackSnapshot::stable_items](crate::TrackSnapshot::stable_items)), and always in a backfill run's
//! open chunk. A final open item keeps its ordinal in the writer's process, but a crash of the writer may still
//! shift it, and a follower knows no window. So a read hands out an [ItemRef], which outlives every process, only
//! for an item of a sealed chunk ([ItemName::Sealed]): it stays valid while its run exists, and may
//! be kept as an anchor's item, a `based_on` reference or a deep link. An open item is an [ItemName::Provisional]:
//! it names the item for the read that gave it, compares equal only to the same item of the same moment, and has no
//! conversion into an [ItemRef], so no place that keeps a reference takes it. [Store::resolve] asks the store again:
//! the [ItemRef] once the item's chunk is sealed, a fresh provisional while it is still open, or that it is gone.
//!
//! A late item is named by the same test. One in a sealed chunk of a backfill run has an [ItemRef] naming the backfill
//! run; after a [straighten](Store::straighten) [Store::item_straightened] turns it into the straightened run's item.
//! It is not provisional for being late, nor for its chunk overlapping others in time.

use std::hash::{DefaultHasher, Hash, Hasher};

use eventfull_core::{ItemRef, RunId, TrackId};
use eventfull_time::{Tick, TickSpan};

use crate::error::StoreError;
use crate::live::{OpenPart, OpenStarts};
use crate::read::EventItem;
use crate::store::Store;
use crate::timeline::{Missing, TrackState};

/// What a read names an item by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ItemName {
    /// In a sealed chunk: a stable reference.
    Sealed(ItemRef),
    /// In an open chunk: its ordinal may still move, or is final only within the writer's process.
    Provisional(ProvisionalItem),
}

impl ItemName {
    /// The run holding the item: a layer's run or one of its backfill runs.
    pub fn run(&self) -> RunId {
        match self {
            Self::Sealed(r) => r.run,
            Self::Provisional(p) => p.run,
        }
    }

    /// The track the item is of.
    pub fn track(&self) -> TrackId {
        match self {
            Self::Sealed(r) => r.track,
            Self::Provisional(p) => p.track,
        }
    }

    /// The stable reference; None for an item still open.
    pub fn sealed(&self) -> Option<ItemRef> {
        match self {
            Self::Sealed(r) => Some(*r),
            Self::Provisional(_) => None,
        }
    }

    /// Whether the item is still open.
    pub fn is_provisional(&self) -> bool {
        matches!(self, Self::Provisional(_))
    }

    /// Its ordinal as the read that gave it saw it: final for a sealed item.
    pub(crate) fn ordinal(&self) -> u64 {
        match self {
            Self::Sealed(r) => r.ordinal,
            Self::Provisional(p) => p.ordinal,
        }
    }
}

/// An item of an open chunk, as one read saw it: valid with that read only, never an [ItemRef].
///
/// It keeps the item's start, its place among the open items with that start, which stays while the item is in its
/// run, and a check of its end, flags and payload; [Store::resolve] finds the item again by them. It is not a wire
/// type and is not kept: a reference that is kept is an [ItemRef].
///
/// Where a reference is kept, a provisional item does not compile:
///
/// ```compile_fail
/// fn kept(p: eventfull_store::ProvisionalItem) -> eventfull_core::ItemRef {
///     p.into()
/// }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProvisionalItem {
    run: RunId,
    track: TrackId,
    start: i64,
    /// The ordinal of the first open item of the read
    first_open: u64,
    /// Its place among the open items starting at `start`
    rank: u64,
    /// Its ordinal in the read that gave it
    ordinal: u64,
    check: u64,
}

impl ProvisionalItem {
    /// The item `item` of the open part `open` of `track` in run `run`, whose start and end on the run's own clock
    /// are `own`.
    pub(crate) fn new(run: RunId, track: TrackId, own: (i64, i64), item: &EventItem, open: &OpenPart) -> Self {
        let (start, end) = own;
        Self {
            run,
            track,
            start,
            first_open: open.first_ordinal,
            rank: open.rank(start, item.ordinal),
            ordinal: item.ordinal,
            check: check(end, item.flags, &item.payload),
        }
    }

    /// The run holding the item.
    pub fn run(&self) -> RunId {
        self.run
    }

    /// Its ordinal among the open items `open`, when they begin where those of the read that named it began: by its
    /// start, its place among the open items with that start, and its check. None when they begin elsewhere (an item
    /// was sealed since: [Store::resolve] names it again) or it is not there.
    pub(crate) fn ordinal_in(&self, open: &OpenPart) -> Option<u64> {
        if open.first_ordinal != self.first_open {
            return None;
        }
        // a state track's items are not open items a snapshot names
        let OpenStarts::Chunk(c) = &open.starts else { return None };
        let from = c.starts.partition_point(|s| *s < self.start);
        let at = from.checked_add(usize::try_from(self.rank).ok()?)?;
        let item = c.item(open.first_ordinal, at).filter(|i| i.start == self.start)?;
        (check(item.end, item.flags, &item.payload) == self.check).then_some(item.ordinal)
    }

    /// The track the item is of.
    pub fn track(&self) -> TrackId {
        self.track
    }

    /// The item's start, ticks of the track's clock.
    pub fn start(&self) -> i64 {
        self.start
    }

    /// Its ordinal in the read that named it: another read may number it otherwise, or give another item this one.
    pub fn seen_ordinal(&self) -> u64 {
        self.ordinal
    }
}

/// A check of what an item holds besides its start.
fn check(end: i64, flags: u32, payload: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    (end, flags, payload).hash(&mut h);
    h.finish()
}

/// What [Store::resolve] found of a provisional item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolved {
    /// Its chunk is sealed: the stable reference.
    Sealed(ItemRef),
    /// Its chunk is still open: the item as the store holds it now.
    Open(ProvisionalItem),
    /// Its run holds no such item any more: a writer stopped before sealing it and the run was recovered without it,
    /// or the run was straightened before its chunk was sealed.
    Gone,
}

impl Store {
    /// The item a read named provisionally, as the store holds it now: its [ItemRef] once its chunk is sealed.
    ///
    /// # Errors
    ///
    /// When the item's run gives nothing of its track (deleted, unreadable, on another clock), as a
    /// [join](crate::Timeline::join) of that run is refused, and when a chunk reaching its start doesn't read.
    pub fn resolve(&self, item: &ProvisionalItem) -> Result<Resolved, StoreError> {
        let timeline = self.timeline()?;
        let track = timeline.run_track(item.run, item.track)?;
        let state = track.layers.first().map_or(TrackState::Missing(Missing::Gone), |l| l.state);
        crate::lineage::gives_items(item.run, item.track, state).map_err(StoreError::Runs)?;
        let found = track.items(Some(TickSpan::instant(Tick(item.start))))?;
        // an item sealed or still open keeps its order among those of its run with its start
        let mut same = found
            .items
            .into_iter()
            .filter(|i| i.run() == item.run && i.start == item.start && i.name.ordinal() >= item.first_open);
        let Some(found) = usize::try_from(item.rank).ok().and_then(|k| same.nth(k)) else {
            return Ok(Resolved::Gone);
        };
        if check(found.end, found.flags, &found.payload) != item.check {
            return Ok(Resolved::Gone);
        }
        Ok(match found.name {
            ItemName::Sealed(r) => Resolved::Sealed(r),
            ItemName::Provisional(p) => Resolved::Open(p),
        })
    }
}
