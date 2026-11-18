//! Segments of an events track for drawing at a zoom level: an item alone, or a run of items too close together to
//! tell apart, with its count and flags. The port of `eventfull_legacy`'s segmentation (P2555#17nov-2314b) onto
//! [EventReads]: no levels kept beside the track, any window, the same answer for a live snapshot and a finished
//! run however the items are split into chunks.
//!
//! From an item on, the items that start less than `window` ticks after it and all end less than `window` after
//! it make one group; an item that spans `window` or more stands alone. The next segment starts at the first item
//! left out. Each segment costs a few lower bounds and [EventReads::node] calls (a binary search where a long item
//! cuts a group short), never a walk over the items of a group: the work follows the segments given, not the items.
//!
//! Drawing a window: [EventReads::segments] over the visible range, with `window` the ticks of about one pixel. It
//! gives first the items that start before the range and reach into it (a span that began left of the view), each
//! alone, then the segments of the items starting in the range.
//!
//! What the store guarantees, and what the view does: a group is at most one window wide and starts at its first
//! item, so a busy stretch comes out as adjacent groups, in effect bins of about a pixel, each with its count and
//! flags, every item in exactly one segment. The view merges adjacent segments whose gap is under its threshold
//! (the prototype's 3 px) into one drawn group, and draws their counts as the group's density histogram; the
//! store doesn't merge by gaps, so the histogram keeps its bins.
//!
//! Cost zoomed out: [EventReads::node] takes the stretches of a group that the directory's leaf nodes cover whole
//! from them, so a group reads only the chunks at its edges ([ChunkChecks](super::ChunkChecks) says what is checked first).

use std::ops::Range;

use eventfull_time::TickSpan;

use super::{EventReads, EventSummary, ItemTimes};
use crate::error::StoreError;

/// One piece of an events track to draw, see the [module docs](self).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Segment {
    /// An item alone.
    Single { ordinal: u64, start: i64, end: i64, flags: u32 },
    /// Items with ordinals in `first..past`, `count` of them held (a chunk lost leaves ordinals out), from the first
    /// item's start to the latest end, their flags ORed; `unread` as in [EventSummary::unread].
    Group {
        first: u64,
        past: u64,
        count: u64,
        start: i64,
        end: i64,
        flags: u32,
        unread: u32,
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

/// The segments of [EventReads::segments], in order; after an error, none.
pub struct Segments<'r, 'a> {
    reads: &'r EventReads<'a>,
    window: u64,
    /// Items starting before the range that reach into it, not given yet, the last first
    reaching: Vec<ItemTimes>,
    at: u64,
    /// Past the last item starting in the range
    past: u64,
    failed: bool,
}

impl<'a> EventReads<'a> {
    /// The segments to draw `range` with, where items closer than `window` ticks can't be told apart: the items
    /// starting before `range` that end after its start, each alone, then the segments of the items starting in
    /// `range` (an instant range: those starting at its tick). See the [module docs](self) for the rule and how a
    /// view draws a window. Window 0 gives every item alone: take what fits from the iterator.
    pub fn segments(&self, range: TickSpan, window: u64) -> Result<Segments<'_, 'a>, StoreError> {
        let ordinals = self.span_ordinals(range)?;
        let mut reaching = self.reaching(range.start().0, ordinals.start)?;
        reaching.reverse();
        Ok(Segments {
            reads: self,
            window,
            reaching,
            at: ordinals.start,
            past: ordinals.end,
            failed: false,
        })
    }
}

impl Segments<'_, '_> {
    /// The segment of the items from `self.at` on; None past the range.
    fn next_in_range(&mut self) -> Result<Option<Segment>, StoreError> {
        let reads = self.reads;
        let Some(i) = reads.next_held(self.at).filter(|o| *o < self.past) else {
            return Ok(None);
        };
        let Some(t) = reads.times(i)? else { return Ok(None) };
        let window = self.window;
        // whether a run from item `i` ending at `end` is narrower than the window
        let narrow = |end: i64| i128::from(end) - i128::from(t.start) < i128::from(window);
        let single = Segment::Single { ordinal: i, start: t.start, end: t.end, flags: t.flags };
        if !narrow(t.end) {
            self.at = i + 1;
            return Ok(Some(single));
        }
        // the items starting less than a window after it; at least item `i`, as the window is wider than 0
        let past = match t.start.checked_add_unsigned(window) {
            // a chunk past the range is not read: its damage is not this range's
            Some(limit) => reads.lower_bound_below(limit, self.past)?,
            None => self.past,
        };
        let fits = |node: Option<EventSummary>| node.filter(|n| narrow(n.latest_end));
        // the longest run from `i` that fits: latest ends only grow as a run does
        let (k, node) = match fits(reads.node(i..past)?) {
            Some(n) => (past, Some(n)),
            None => {
                let (mut good, mut bad) = ((i + 1, None), past);
                while bad - good.0 > 1 {
                    let mid = good.0 + (bad - good.0) / 2;
                    match fits(reads.node(i..mid)?) {
                        Some(n) => good = (mid, Some(n)),
                        None => bad = mid,
                    }
                }
                match good {
                    (k, None) => (k, reads.node(i..k)?),
                    found => found,
                }
            }
        };
        self.at = k;
        let count = reads.held_between(i, k);
        Ok(Some(match (count, node) {
            (2.., Some(n)) => Segment::Group {
                first: i,
                past: k,
                count,
                start: t.start,
                end: n.latest_end,
                flags: n.flags,
                unread: n.unread,
            },
            _ => single,
        }))
    }
}

impl Iterator for Segments<'_, '_> {
    type Item = Result<Segment, StoreError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.failed {
            return None;
        }
        if let Some(t) = self.reaching.pop() {
            return Some(Ok(Segment::Single { ordinal: t.ordinal, start: t.start, end: t.end, flags: t.flags }));
        }
        match self.next_in_range() {
            Ok(s) => s.map(Ok),
            Err(e) => {
                self.failed = true;
                Some(Err(e))
            }
        }
    }
}
