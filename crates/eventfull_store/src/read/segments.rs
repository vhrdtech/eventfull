//! Segments of an events track for drawing at a zoom level: an item alone, or a run of items too close together to
//! tell apart, with its count and flags. The port of `eventfull_legacy`'s segmentation (P2555#17nov-2314b) onto
//! [EventReads]: no levels kept beside the track, any window, the same answer for a live snapshot and a finished
//! run however the items are split into chunks.
//!
//! From an item on, the items that start less than `window` ticks after it and all end less than `window` after
//! it make one group; an item that spans `window` or more stands alone. The next segment starts at the first item
//! left out. Each segment costs a few lower bounds and [EventReads::node] calls (a binary search where a long item
//! cuts a group short), never a walk over the items of a group: the work follows the segments given, not the items.

use std::ops::Range;

use eventfull_time::TickSpan;

use super::EventReads;
use crate::error::StoreError;

/// One piece of an events track to draw, see the [module docs](self).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Segment {
    /// An item alone.
    Single { ordinal: u64, start: i64, end: i64, flags: u32 },
    /// Items with ordinals in `first..past`, `count` of them held (a chunk lost leaves ordinals out), from the first
    /// item's start to the latest end, their flags ORed.
    Group {
        first: u64,
        past: u64,
        count: u64,
        start: i64,
        end: i64,
        flags: u32,
    },
}

impl Segment {
    /// The start of its first item.
    pub fn start(&self) -> i64 {
        match *self {
            Segment::Single { start, .. } | Segment::Group { start, .. } => start,
        }
    }

    /// The latest end of its items.
    pub fn end(&self) -> i64 {
        match *self {
            Segment::Single { end, .. } | Segment::Group { end, .. } => end,
        }
    }

    /// The OR of its items' flags.
    pub fn flags(&self) -> u32 {
        match *self {
            Segment::Single { flags, .. } | Segment::Group { flags, .. } => flags,
        }
    }

    /// Items in it.
    pub fn count(&self) -> u64 {
        match *self {
            Segment::Single { .. } => 1,
            Segment::Group { count, .. } => count,
        }
    }

    /// The ordinals it spans.
    pub fn ordinals(&self) -> Range<u64> {
        match *self {
            Segment::Single { ordinal, .. } => ordinal..ordinal + 1,
            Segment::Group { first, past, .. } => first..past,
        }
    }
}

impl EventReads<'_> {
    /// The segments of the items starting in `range` (an instant range: those starting at its tick), in order, for
    /// a view where items closer than `window` ticks can't be told apart; see the [module docs](self). Window 0
    /// gives every item alone. An item starting before `range` is not in it, however long.
    pub fn segments(&self, range: TickSpan, window: u64) -> Result<Vec<Segment>, StoreError> {
        let ordinals = self.span_ordinals(range)?;
        let mut out = Vec::new();
        let mut at = ordinals.start;
        while let Some(i) = self.next_held(at).filter(|o| *o < ordinals.end) {
            let Some(t) = self.times(i)? else { break };
            // whether a run from item `i` ending at `end` is narrower than the window
            let narrow = |end: i64| i128::from(end) - i128::from(t.start) < i128::from(window);
            let single = Segment::Single { ordinal: i, start: t.start, end: t.end, flags: t.flags };
            if !narrow(t.end) {
                out.push(single);
                at = i + 1;
                continue;
            }
            // the items starting less than a window after it; at least item `i`, as the window is wider than 0
            let past = match t.start.checked_add_unsigned(window) {
                Some(limit) => self.lower_bound(limit)?.min(ordinals.end),
                None => ordinals.end,
            };
            let fits = |k: u64| -> Result<bool, StoreError> { Ok(self.node(i..k)?.is_some_and(|n| narrow(n.latest_end))) };
            // the longest run from `i` that fits: latest ends only grow as a run does
            let k = match fits(past)? {
                true => past,
                false => {
                    let (mut good, mut bad) = (i + 1, past);
                    while bad - good > 1 {
                        let mid = good + (bad - good) / 2;
                        match fits(mid)? {
                            true => good = mid,
                            false => bad = mid,
                        }
                    }
                    good
                }
            };
            let count = self.held_between(i, k);
            match (count, self.node(i..k)?) {
                (2.., Some(n)) => out.push(Segment::Group {
                    first: i,
                    past: k,
                    count,
                    start: t.start,
                    end: n.latest_end,
                    flags: n.flags,
                }),
                _ => out.push(single),
            }
            at = k;
        }
        Ok(out)
    }
}
