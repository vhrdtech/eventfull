//! Joined reads of a run whose chunks may be on another PC (CORE-247): what the item tree and the index of late items tell
//! of places without a chunk of the run.
//!
//! The run's chunks and leaf blocks each start at a tick the index knows, so the place of such an edge is known: the
//! late items before that tick lie before it. Only where a place lies between two edges takes the chunk there.

use std::any::Any;
use std::ops::Range;

use eventfull_core::RunId;

use super::{JoinedReads, Late};
use crate::error::StoreError;
use crate::read::{LEAF_ITEMS, LackingTimes};

/// An ordinal of the run whose place is known without a chunk, and the late items before it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Edge {
    pub own: u64,
    pub late: usize,
}

impl Edge {
    pub(super) fn place(self) -> u64 {
        self.own + self.late as u64
    }
}

/// The edges around a place: the last at it or before, the first at it or after.
#[derive(Debug, Clone, Copy)]
pub(super) struct Near {
    pub before: Edge,
    pub after: Edge,
}

impl JoinedReads<'_> {
    /// Whether the run's chunks may be on another PC: [EventReads::may_be_away](crate::EventReads::may_be_away).
    pub fn may_be_away(&self) -> bool {
        self.own.may_be_away()
    }

    /// Whether the run's track was pruned: [EventReads::is_pruned](crate::EventReads::is_pruned).
    pub fn is_pruned(&self) -> bool {
        self.own.is_pruned()
    }

    /// The edges around place `p`, no chunk read.
    pub(super) fn near(&self, p: u64) -> Result<Near, StoreError> {
        let all = self.joins().map_or(0, Late::len) as usize;
        let below = |t: Option<i64>| t.map_or(all, |t| self.joins().map_or(0, |l| l.items.below(t)));
        // the parts of the run, chunks and the open items
        let (chunks, open) = self.own.open_part();
        let parts = chunks + usize::from(!open.is_empty());
        let end = Edge { own: self.own.end_ordinal(), late: all };
        let part = |i: usize| -> Result<Edge, StoreError> {
            if i >= parts {
                return Ok(end);
            }
            let (own, start) = match self.own.chunk_entry(i)? {
                Some(e) => (e.first_item, Some(e.first_tick)),
                None => (open.start, self.own.first_start_from(open.start)?),
            };
            Ok(Edge { own, late: below(start) })
        };
        let (mut lo, mut hi) = (0, parts);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if part(mid)?.place() <= p {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let mut near = Near { before: Edge { own: 0, late: 0 }, after: part(lo)? };
        let Some(held) = lo.checked_sub(1) else { return Ok(near) };
        near.before = part(held)?;
        if near.before.place() == p {
            near.after = near.before;
            return Ok(near);
        }
        let Some(e) = self.own.chunk_entry(held)? else { return Ok(near) };
        // the leaf blocks that start in the chunk, as far as the item tree has them
        let (mut lo, mut hi) = (e.first_item / LEAF_ITEMS + 1, (e.end_item() - 1) / LEAF_ITEMS + 1);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let own = mid * LEAF_ITEMS;
            let Some(start) = self.own.leaf_start(own) else { break };
            let edge = Edge { own, late: below(Some(start)) };
            if edge.place() <= p {
                (near.before, lo) = (edge, mid + 1);
            } else {
                (near.after, hi) = (edge, mid);
            }
        }
        if near.before.place() == p {
            near.after = near.before;
        }
        Ok(near)
    }

    /// The places of the leaf block that starts at place `p`, up to the next place known without a chunk; None where
    /// the item at `p` is not the first of one.
    ///
    /// # Errors
    ///
    /// The run's index does not read.
    pub fn leaf_at(&self, p: u64) -> Result<Option<Range<u64>>, StoreError> {
        if self.joins().is_none() {
            return Ok(p.is_multiple_of(LEAF_ITEMS).then(|| p..p.saturating_add(LEAF_ITEMS).min(self.end())));
        }
        if p >= self.end() || self.near(p)?.before.place() != p {
            return Ok(None);
        }
        Ok(Some(p..self.near(p + 1)?.after.place()))
    }

    /// The place of the first item starting at or after `t` as near as the item tree tells it
    /// ([EventReads::bounds](crate::EventReads::bounds)): every item before the range starts before `t`, every one from its
    /// end on at or after it.
    ///
    /// # Errors
    ///
    /// As [Self::lower_bound].
    pub fn bounds(&self, t: i64, leaf_window: u64) -> Result<Range<u64>, StoreError> {
        let own = self.own.bounds(t, leaf_window)?;
        let late = self.joins().map_or(0, |l| l.items.below(t)) as u64;
        Ok(own.start + late..own.end + late)
    }

    /// The run's chunks with items at places `r` whose times are on another PC and not here
    /// ([EventReads::lacking_times](crate::EventReads::lacking_times)), their items by place. The times of the late items are
    /// in the index: what it lacks still, [Late::unread] says.
    ///
    /// # Errors
    ///
    /// The run's index does not read.
    pub fn lacking_times(&self, r: Range<u64>) -> Result<Vec<LackingTimes>, StoreError> {
        if self.joins().is_none() || r.is_empty() || !self.may_be_away() {
            return self.own.lacking_times(r);
        }
        let own = self.near(r.start)?.before.own..self.near(r.end)?.after.own;
        let mut lacking = self.own.lacking_times(own)?;
        for c in &mut lacking {
            c.items = self.own_places(c.items.clone())?;
        }
        Ok(lacking)
    }

    /// Bring the times of `chunks`, which [Self::lacking_times] gave, as
    /// [EventReads::bring_times](crate::EventReads::bring_times) does.
    ///
    /// # Errors
    ///
    /// The run's index does not read.
    pub fn bring_times(&self, chunks: &[LackingTimes]) -> Result<Box<dyn Any + Send + Sync>, StoreError> {
        if self.joins().is_none() {
            return self.own.bring_times(chunks);
        }
        let own = chunks.iter().map(|c| {
            // the edge at or before a place in a chunk lies in that chunk
            let at = self.near(c.items.start)?.before.own;
            Ok(LackingTimes { items: at..at + 1, bytes: c.bytes })
        });
        self.own.bring_times(&own.collect::<Result<Vec<_>, StoreError>>()?)
    }

    /// The run and the ordinal there of the late item given as a group of one whose places are `r`
    /// ([Self::segments_by_leaf]): what names it before its place is known. None where `r` is no such group.
    ///
    /// # Errors
    ///
    /// The run's index does not read.
    pub fn unplaced(&self, r: &Range<u64>) -> Result<Option<(RunId, u64)>, StoreError> {
        let Some(late) = self.joins() else { return Ok(None) };
        // its first place is its rank past the first item of the block it may lie in
        let rank = r.start - self.near(r.start)?.before.own;
        Ok(late.named(rank))
    }

    /// The places the late item of rank `r`, which starts at `start`, may lie at: one alone, unless the times of the run's
    /// chunk around it are on another PC and not here.
    pub(super) fn late_places(&self, start: i64, r: usize) -> Result<Range<u64>, StoreError> {
        if self.may_be_away()
            && let Some(after) = start.checked_add(1)
        {
            let own = self.own.leaf_from(after)?;
            let is_first = self.own.first_start_from(own.start)?.is_none_or(|s| s >= after);
            let own = if is_first { own.start..own.start } else { own };
            if is_first || self.own.lacks_times(&own)? {
                return Ok(own.start + r as u64..own.end + r as u64 + 1);
            }
        }
        let at = self.late_place(start, r)?;
        Ok(at..at + 1)
    }
}
