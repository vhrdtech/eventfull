//! A track's items read by a range of another clock, through a map from the track's clock (CORE-28).
//!
//! The map is a route of the [ClockGraph](crate::ClockGraph): a host clock's map to UTC, or one between two hosts'
//! clocks. The read takes the source ticks of each piece of the map over the range ([ClockMap::pieces]), floor and ceil
//! so it misses no item, and reads them in one cursor each. Each item's start and end map by the segment holding them;
//! its error bound is the larger of theirs. An item counts once however many pieces reach it, and shows when its
//! mapped times meet the range. An item whose start no segment holds is counted, not guessed.

use std::collections::BTreeSet;
use std::sync::Arc;

use eventfull_time::{ClockMap, Rounding, Tick, TickSpan};

use crate::error::{Refused, StoreError};
use crate::item_name::ItemName;
use crate::timeline::{Hole, TimelineItem, TimelineTrack};

/// An item read through a map: the item, its times on the map's target clock and their error bound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MappedItem {
    /// The item, its times on the track's clock.
    pub item: TimelineItem,
    /// Its start on the target clock, rounded down.
    pub start: Tick,
    /// Its end on the target clock, rounded up; its start for an instant.
    pub end: Tick,
    /// The bound of the error of `start` and `end`, in ticks of the target clock.
    pub error: u64,
}

/// A hole of a read through a map: the hole on the track's clock, and where it lands on the target clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MappedHole {
    /// The hole, its span on the track's clock.
    pub hole: Hole,
    /// The hull of its image on the target clock; None where no segment holds it.
    pub on: Option<TickSpan>,
}

/// Every item and hole of a read through a map, collected.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MappedItems {
    /// In order of mapped start, then of the read.
    pub items: Vec<MappedItem>,
    /// Each once, in order of start on the track's clock.
    pub holes: Vec<MappedHole>,
    /// Items read whose start the map leaves unmapped: in a gap between its segments.
    pub unmapped: u64,
}

impl TimelineTrack {
    /// The items whose times through `map` meet `range`, a span of the map's target clock, and the holes there.
    ///
    /// # Errors
    ///
    /// [Refused::MapFrom] for a map from another clock than the track's; what [Self::cursor] refuses. A track that
    /// gives no items reads none.
    pub fn items_through(self: &Arc<Self>, map: &ClockMap, range: TickSpan) -> Result<MappedItems, StoreError> {
        let mut out = MappedItems::default();
        let Some(clock) = self.clock else { return Ok(out) };
        if map.from() != clock {
            return Err(StoreError::Refused(Refused::MapFrom { track: clock, map: map.from() }));
        }
        let mut seen: BTreeSet<ItemName> = BTreeSet::new();
        for piece in map.pieces(range) {
            let read = self.items(Some(piece.source))?;
            for item in read.items {
                if !seen.insert(item.name) {
                    continue;
                }
                let Some(mapped) = through(map, item) else {
                    out.unmapped += 1;
                    continue;
                };
                if meets(mapped.start, mapped.end, range) {
                    out.items.push(mapped);
                }
            }
            for hole in read.holes {
                if !out.holes.iter().any(|h| h.hole == hole) {
                    out.holes.push(MappedHole { hole, on: map.image(hole.span).hull });
                }
            }
        }
        out.items.sort_by_key(|m| m.start);
        out.holes.sort_by_key(|h| h.hole.span.start());
        Ok(out)
    }
}

/// `item` through `map`: its start by the segment holding it, its end by its own segment, else by the start's line.
/// None where no segment holds the start or a time leaves `i64`.
fn through(map: &ClockMap, item: TimelineItem) -> Option<MappedItem> {
    let s = map.segment_at(Tick(item.start))?;
    let start = s.map(Tick(item.start), Rounding::Floor)?;
    let (end, error) = match map.segment_at(Tick(item.end)) {
        Some(e) => (e.map(Tick(item.end), Rounding::Ceil)?, s.error().max(e.error())),
        None => (s.map_line(Tick(item.end), Rounding::Ceil)?, s.error()),
    };
    Some(MappedItem { item, start, end: end.max(start), error })
}

/// Whether `[start, end]` meets `range`: an instant `range` at `t` is met by what contains `t`, else by what starts
/// before its end and ends at or after its start.
fn meets(start: Tick, end: Tick, range: TickSpan) -> bool {
    if range.is_instant() {
        start <= range.start() && range.start() <= end
    } else {
        start < range.end() && end >= range.start()
    }
}
