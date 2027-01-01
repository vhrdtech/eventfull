//! Joined items as segments for drawing: the run's own segments ([segments](crate::read::segments)) with the late items
//! put into them, or between.
//!
//! The run's own cuts stay where they are, as they hang on its ordinals and nothing else: a late item changes the segment it
//! falls into and no other. A late item joins the segment of the run that starts at or before it when both together
//! stay under a window, as every segment does; that needs no read. Those left are cut by time: on a grid of ticks of the
//! widest power of two in a window, halved where an item in it is too long, down to an item alone. The grid does not move
//! with the range and nests across windows, as the run's cuts do.
//!
//! A late item too long for the group it starts in is given alone after it. The group's places then span the item's,
//! and its count leaves it out. Its place takes one lookup in the chunk it falls into, the one read these segments make over
//! those of the run: at most one a group with such an item, so at most one a column.
//!
//! Over another PC a leaf block whose times are not here is given whole, however wide ([JoinedReads::segments_by_leaf]), and
//! takes in the late items that start and end in it. No chunk is read there for the place of a late item too long for it: it
//! is given as a group of one, whose places are all those it may have.
//!
//! As with the run's own, what starts before the range and reaches into it comes first, each late item of it alone.

use std::collections::VecDeque;
use std::ops::Range;

use eventfull_time::TickSpan;

use super::index::{LateItem, LateItems, joined};
use super::{JoinedReads, late_in};
use crate::error::StoreError;
use crate::read::{Segment, Segments};

/// The segments of a range of joined items, see [JoinedReads::segments].
pub struct JoinedSegments<'r, 'a> {
    own: Segments<'r, 'a>,
    late: Option<Late<'r, 'a>>,
}

struct Late<'r, 'a> {
    reads: &'r JoinedReads<'a>,
    items: &'r LateItems,
    window: u64,
    /// The run's next segment, looked at to know where the one before it ends
    next: Option<Segment>,
    started: bool,
    /// Late items reaching into the range that start before it, not given yet, in order
    reaching: VecDeque<usize>,
    /// Late items of the range not given yet
    range: Range<usize>,
    /// Late items to be cut: a stretch and the shift of the grid it is cut on
    cuts: Vec<(Range<usize>, u32)>,
    /// The run's first ordinal after every item given so far, and the last tick any of them starts at for certain
    past: (u64, i64),
    /// The run's last segment given starts in the range: from there on no item of it that starts in the range is left out
    is_in_range: bool,
    out: VecDeque<Segment>,
    /// The range's start
    from: i64,
    failed: bool,
}

impl<'a> JoinedReads<'a> {
    /// The segments of `range` for drawing at `window` ticks a pixel, in order, their ordinals places: as
    /// [EventReads::segments](crate::EventReads::segments) gives them, late items in place.
    ///
    /// # Errors
    ///
    /// As [EventReads::segments](crate::EventReads::segments).
    pub fn segments(&self, range: TickSpan, window: u64) -> Result<JoinedSegments<'_, 'a>, StoreError> {
        self.segments_by_leaf(range, window, window)
    }

    /// [Self::segments], leaf blocks spanning less than `leaf_window` ticks given whole while their times are on another PC and
    /// not here, as [EventReads::segments_by_leaf](crate::EventReads::segments_by_leaf) gives them. The late items in such a
    /// block are counted in it; one that reaches past it is a group of one item whose places are those it may have.
    ///
    /// # Errors
    ///
    /// As [EventReads::segments](crate::EventReads::segments).
    pub fn segments_by_leaf(&self, range: TickSpan, window: u64, leaf_window: u64) -> Result<JoinedSegments<'_, 'a>, StoreError> {
        let own = self.own.segments_by_leaf(range, window, leaf_window)?;
        let late = self.joins().map(|l| {
            let inside = late_in(l, range);
            let mut reaching = Vec::new();
            l.items.ending_after(0..inside.start, range.start().0, &mut reaching);
            Late {
                reads: self,
                items: &l.items,
                window,
                next: None,
                started: false,
                reaching: reaching.into(),
                range: inside,
                cuts: Vec::new(),
                past: (0, i64::MIN),
                is_in_range: false,
                out: VecDeque::new(),
                from: range.start().0,
                failed: false,
            }
        });
        Ok(JoinedSegments { own, late })
    }
}

impl JoinedSegments<'_, '_> {
    /// The run's own segments these are made of: what they took to find.
    pub fn own(&self) -> &Segments<'_, '_> {
        &self.own
    }
}

impl Iterator for JoinedSegments<'_, '_> {
    type Item = Result<Segment, StoreError>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let Self { own, late } = self;
        let Some(late) = late else { return own.next() };
        if late.failed {
            return None;
        }
        let out = late.advance(own);
        late.failed = out.as_ref().is_some_and(Result::is_err);
        out
    }
}

/// Segment `s` of the run at the places `by` further, its first and last.
fn moved(s: Segment, (first_by, past_by): (u64, u64)) -> Segment {
    match s {
        Segment::Single { ordinal, start, end, flags } => Segment::Single { ordinal: ordinal + first_by, start, end, flags },
        Segment::Group { first, past, count, start, end, flags, unread } => Segment::Group {
            first: first + first_by,
            past: past + past_by,
            count,
            start,
            end,
            flags,
            unread,
        },
        Segment::Entries { first, past, count, start, end, flags, unread } => Segment::Entries {
            first: first + first_by,
            past: past + past_by,
            count,
            start,
            end,
            flags,
            unread,
        },
    }
}

impl Late<'_, '_> {
    fn advance(&mut self, own: &mut Segments<'_, '_>) -> Option<Result<Segment, StoreError>> {
        if !self.started {
            self.started = true;
            self.next = match own.next() {
                Some(Err(e)) => return Some(Err(e)),
                s => s.and_then(Result::ok),
            };
        }
        loop {
            if let Some(s) = self.out.pop_front() {
                return Some(Ok(s));
            }
            if let Some((r, shift)) = self.cuts.pop() {
                if let Some(s) = self.cut(r, shift).transpose() {
                    return Some(s);
                }
                continue;
            }
            // the late items before the run's next segment, then that segment with those in it
            let until = self.next.map_or(self.items.len(), |s| self.items.below(s.start()));
            if let Some(r) = self.reaching.pop_front_if(|r| *r < until) {
                return Some(self.alone(r));
            }
            let before = self.range.start..self.range.end.min(until);
            if !before.is_empty() {
                self.range.start = before.end;
                self.cuts.push((before, self.window.max(1).ilog2().min(62)));
                continue;
            }
            let s = self.next.take()?;
            self.next = match own.next() {
                Some(Err(e)) => return Some(Err(e)),
                n => n.and_then(Result::ok),
            };
            if let Err(e) = self.join(s) {
                return Some(Err(e));
            }
        }
    }

    /// Give the run's segment `s` with the late items that go into it, then those too long for it.
    fn join(&mut self, s: Segment) -> Result<(), StoreError> {
        let ordinals = s.ordinals();
        let before = self.items.below(s.start());
        let starts_after = if ordinals.end - ordinals.start == 1 { s.start() } else { s.end() };
        self.past = (ordinals.end, starts_after);
        self.is_in_range = s.start() >= self.from;
        // the last tick an item of a segment with `s` may end at
        let last = i128::from(s.start()) + i128::from(self.window.max(1)) - 1;
        let is_narrow = i128::from(s.end()) <= last;
        // a chunk or a leaf block given whole however wide takes in what starts and ends in it
        let is_whole = !is_narrow && !matches!(s, Segment::Single { .. });
        let last = if is_whole {
            s.end()
        } else {
            i64::try_from(last).unwrap_or(i64::MAX)
        };
        // an item reaching in from before the range is given alone
        let is_alone = s.start() < self.from && matches!(s, Segment::Single { .. });
        let next = self.next.map_or(usize::MAX, |n| self.items.below(n.start()));
        // a segment that starts before the range is whole there: so are the late items in it
        let from = if before < self.range.start { before } else { self.range.start };
        let to = if (is_narrow || is_whole) && !is_alone {
            self.items.through(last).min(next).min(self.end_in(&s, last)?)
        } else {
            from
        };
        if to <= from {
            self.out.push_back(moved(s, (before as u64, before as u64)));
            return Ok(());
        }
        let mut long = Vec::new();
        self.items.ending_after(from..to, last, &mut long);
        let (mut node, mut at, mut count) = (None, from, 0u64);
        for r in long.iter().copied().chain([to]) {
            node = joined(node, self.items.node(at..r));
            count += (r - at) as u64;
            at = r + 1;
        }
        let first_reach = self.range.start;
        self.reaching.retain(|r| !(from..to).contains(r));
        self.range.start = self.range.start.max(to);
        let mut by = (before as u64, to as u64);
        if !self.follows(ordinals.end)?
            && let Some(i) = self.items.get(to - 1)
        {
            // after lost items: the last late one lies past them where no item of the run follows it here
            by.1 = by.1.max(self.reads.late_places(i.start, to - 1)?.end - ordinals.end);
        }
        self.out.push_back(match node {
            // only items too long for it start in it
            None => moved(s, by),
            Some(n) => {
                let (first, past) = (ordinals.start + by.0, ordinals.end + by.1);
                let (count, start, end) = (s.count() + count, s.start(), s.end().max(n.latest_end));
                match s {
                    Segment::Entries { flags, unread, .. } => {
                        let flags = flags.map(|f| f | n.flags);
                        Segment::Entries { first, past, count, start, end, flags, unread }
                    }
                    Segment::Group { flags, unread, .. } => {
                        Segment::Group { first, past, count, start, end, flags: flags | n.flags, unread }
                    }
                    Segment::Single { flags, .. } => Segment::Group {
                        first,
                        past,
                        count,
                        start,
                        end,
                        flags: flags | n.flags,
                        unread: 0,
                    },
                }
            }
        });
        for r in long {
            // one before the range that does not reach into it shows nowhere
            if r >= first_reach || self.items.get(r).is_some_and(|i| self.reaches(&i)) {
                let one = self.alone(r)?;
                self.out.push_back(one);
            }
        }
        Ok(())
    }

    /// The rank past the late items that may go into segment `s`: those of the range, and where `s` is a block that runs on
    /// past it, those before the block's last item, so that its places follow each other.
    fn end_in(&self, s: &Segment, last: i64) -> Result<usize, StoreError> {
        let end = self.range.end;
        let runs_on = self.items.get(end).is_some_and(|i| i.start <= s.end().min(last)) && !matches!(s, Segment::Single { .. });
        if !runs_on {
            return Ok(end);
        }
        let extent = self.reads.own.node_extent(s.ordinals())?;
        Ok(extent.map_or(end, |e| end.max(self.items.below(e.last_start))))
    }

    /// Whether `i`, which starts before the range, reaches into it.
    fn reaches(&self, i: &LateItem) -> bool {
        i.end > self.from
    }

    /// Late item `r` alone.
    fn alone(&self, r: usize) -> Result<Segment, StoreError> {
        let i = self.items.get(r).expect("a late item of the range");
        let places = self.places(r, i.start)?;
        let (start, end, flags) = (i.start, i.end, i.flags);
        if places.end - places.start == 1 {
            return Ok(Segment::Single { ordinal: places.start, start, end, flags });
        }
        Ok(Segment::Group {
            first: places.start,
            past: places.end,
            count: 1,
            start,
            end,
            flags,
            unread: 0,
        })
    }

    /// The place of late item `r` starting at `start`, or those it may have ([JoinedReads::late_places]): known without a read
    /// past the last item given of the run.
    fn places(&self, r: usize, start: i64) -> Result<Range<u64>, StoreError> {
        let (past, last) = self.past;
        // the items of the run given so far start by `last`, the next one given after `start`; before the range, items of it that
        // do not reach in are given by none
        let all_given =
            || self.is_in_range || self.next.is_some_and(|n| n.ordinals().start == past) || past == self.reads.own.end_ordinal();
        if last != i64::MIN && start >= last && self.next.is_none_or(|n| n.start() > start) && all_given() && self.follows(past)? {
            let at = past + r as u64;
            return Ok(at..at + 1);
        }
        self.reads.late_places(start, r)
    }

    /// Whether an item of the run has ordinal `past`, or the run ends there: none was lost from there on.
    fn follows(&self, past: u64) -> Result<bool, StoreError> {
        let own = &self.reads.own;
        Ok(past == own.end_ordinal() || own.next_held(past)? == Some(past))
    }

    /// The first segment of late items `r`, cut on the grid of `1 << shift` ticks; the rest is left to be cut.
    fn cut(&mut self, r: Range<usize>, shift: u32) -> Result<Option<Segment>, StoreError> {
        let Some(first) = self.items.get(r.start).filter(|_| !r.is_empty()) else {
            return Ok(None);
        };
        if r.len() == 1 {
            return self.alone(r.start).map(Some);
        }
        let past = ((i128::from(first.start) >> shift) + 1) << shift;
        let end = i64::try_from(past).map_or(r.end, |p| self.items.below(p)).min(r.end);
        if end < r.end {
            self.cuts.push((end..r.end, shift));
        }
        let r = r.start..end;
        if r.len() == 1 {
            return self.alone(r.start).map(Some);
        }
        let Some(n) = self.items.node(r.clone()) else { return Ok(None) };
        if i128::from(n.latest_end) - i128::from(n.first_tick) < i128::from(self.window.max(1)) {
            let first = self.places(r.start, n.first_tick)?.start;
            let past = self.places(r.end - 1, n.last_tick)?.end;
            let count = r.len() as u64;
            return Ok(Some(Segment::Group {
                first,
                past,
                count,
                start: n.first_tick,
                end: n.latest_end,
                flags: n.flags,
                unread: 0,
            }));
        }
        if let Some(finer) = shift.checked_sub(1) {
            self.cuts.push((r, finer));
            return Ok(None);
        }
        // items of one tick, one of them too long: the first alone, then the others
        self.cuts.push((r.start + 1..r.end, 0));
        self.alone(r.start).map(Some)
    }
}
