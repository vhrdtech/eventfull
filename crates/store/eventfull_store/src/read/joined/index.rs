//! The late items of one events track in order of time: each one's times, flags, run and number, without its payload.
//!
//! Late items lie in a backfill run in the order they came, so its chunks overlap in time and no search over them finds a
//! tick. The index holds the times decoded and sorted once, with the summaries of aligned blocks beside them: a bound is
//! one binary search and a summary at most a few hundred steps, whatever number of chunks overlap.

use std::ops::Range;

use ww_tape_summary::EventNode;

use crate::timeline::NESTED_BACKFILL_DEPTH_MAX;

/// Bits of a name below its source: ordinals of a run's track stay under this many.
const ORDINAL_BITS: u32 = 61;
/// Most sources a name tells apart. The sources are the backfill runs of one run: one of a run written now, which a reopened
/// run takes again, and at most [NESTED_BACKFILL_DEPTH_MAX] of a run of an older build, as deep as any read follows them.
const SOURCES_MAX: usize = 1 << (u64::BITS - ORDINAL_BITS);
const _: () = assert!(NESTED_BACKFILL_DEPTH_MAX as usize <= SOURCES_MAX, "every backfill run read has a name");
/// Items in a block of the finer summaries.
const FINE: usize = 64;
/// Finer blocks in a coarse one.
const COARSE: usize = 64;

/// Bytes an item takes in a [LateIndex], its share of the summaries aside.
pub(crate) const LATE_ITEM_BYTES: usize = 28;

/// One late item: which source of the late items holds it, its number there, and its times.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LateItem {
    pub source: usize,
    pub ordinal: u64,
    pub start: i64,
    pub end: i64,
    pub flags: u32,
}

impl LateItem {
    fn name(&self) -> u64 {
        ((self.source as u64) << ORDINAL_BITS) | self.ordinal
    }
}

/// Whether item `ordinal` of source `source` has a name in an index: every source read has, so only an ordinal no track
/// reaches has none.
pub(crate) fn has_name(source: usize, ordinal: u64) -> bool {
    source < SOURCES_MAX && ordinal < 1 << ORDINAL_BITS
}

/// The latest end and the flags of the items of a block.
#[derive(Debug, Clone, Copy)]
struct Sum {
    latest_end: i64,
    flags: u32,
}

impl Sum {
    const NONE: Self = Self { latest_end: i64::MIN, flags: 0 };

    fn join(self, o: Self) -> Self {
        Self {
            latest_end: self.latest_end.max(o.latest_end),
            flags: self.flags | o.flags,
        }
    }
}

/// The late items of a track in order of start, then source, then ordinal, see the [module docs](self).
#[derive(Debug, Default)]
pub(crate) struct LateIndex {
    starts: Vec<i64>,
    ends: Vec<i64>,
    flags: Vec<u32>,
    names: Vec<u64>,
    fine: Vec<Sum>,
    coarse: Vec<Sum>,
}

impl LateIndex {
    /// The index of `items`, in any order, each with a name ([has_name]).
    pub(crate) fn new(mut items: Vec<LateItem>) -> Self {
        items.sort_unstable_by_key(|i| (i.start, i.name()));
        Self::sorted(items.len(), items.into_iter())
    }

    /// This index with the items of `more`.
    pub(crate) fn merge(&self, more: &Self) -> Self {
        let n = self.len() + more.len();
        let mut own = (0..self.len()).map_while(|i| self.get(i)).peekable();
        let mut more = (0..more.len()).map_while(|i| more.get(i)).peekable();
        let merged = std::iter::from_fn(move || match (own.peek(), more.peek()) {
            (Some(a), Some(b)) if (b.start, b.name()) < (a.start, a.name()) => more.next(),
            (Some(_), _) => own.next(),
            (None, _) => more.next(),
        });
        Self::sorted(n, merged)
    }

    /// The items `keep` holds for, in the same order.
    pub(crate) fn retain(&self, keep: impl Fn(&LateItem) -> bool) -> Self {
        Self::sorted(self.len(), (0..self.len()).filter_map(|i| self.get(i)).filter(keep))
    }

    fn sorted(n: usize, items: impl Iterator<Item = LateItem>) -> Self {
        let mut out = Self {
            starts: Vec::with_capacity(n),
            ends: Vec::with_capacity(n),
            flags: Vec::with_capacity(n),
            names: Vec::with_capacity(n),
            fine: Vec::with_capacity(n.div_ceil(FINE)),
            coarse: Vec::with_capacity(n.div_ceil(FINE * COARSE)),
        };
        for i in items {
            out.starts.push(i.start);
            out.ends.push(i.end.max(i.start));
            out.flags.push(i.flags);
            out.names.push(i.name());
        }
        for (ends, flags) in out.ends.chunks(FINE).zip(out.flags.chunks(FINE)) {
            let of = |(e, f): (&i64, &u32)| Sum { latest_end: *e, flags: *f };
            out.fine.push(ends.iter().zip(flags).map(of).fold(Sum::NONE, Sum::join));
        }
        out.coarse.extend(out.fine.chunks(COARSE).map(|c| c.iter().copied().fold(Sum::NONE, Sum::join)));
        out
    }

    pub(crate) fn len(&self) -> usize {
        self.starts.len()
    }

    pub(crate) fn bytes(&self) -> usize {
        self.len() * LATE_ITEM_BYTES + (self.fine.len() + self.coarse.len()) * size_of::<Sum>()
    }

    /// The items' starts, in order.
    pub(crate) fn starts(&self) -> &[i64] {
        &self.starts
    }

    /// Item `i` in order of time.
    pub(crate) fn get(&self, i: usize) -> Option<LateItem> {
        let name = *self.names.get(i)?;
        Some(LateItem {
            source: usize::try_from(name >> ORDINAL_BITS).ok()?,
            ordinal: name & ((1 << ORDINAL_BITS) - 1),
            start: *self.starts.get(i)?,
            end: *self.ends.get(i)?,
            flags: *self.flags.get(i)?,
        })
    }

    /// Items starting before `t`.
    pub(crate) fn below(&self, t: i64) -> usize {
        self.starts.partition_point(|s| *s < t)
    }

    /// Items starting at `t` or before.
    pub(crate) fn through(&self, t: i64) -> usize {
        self.starts.partition_point(|s| *s <= t)
    }

    /// The place of item `ordinal` of source `source` among those starting in `first..=last`; None when it is not there.
    pub(crate) fn find(&self, source: usize, ordinal: u64, (first, last): (i64, i64)) -> Option<usize> {
        if !has_name(source, ordinal) {
            return None;
        }
        let name = ((source as u64) << ORDINAL_BITS) | ordinal;
        let (a, b) = (self.below(first), self.through(last));
        self.names.get(a..b)?.iter().position(|n| *n == name).map(|i| a + i)
    }

    /// The summary of items `r` in order of time; None for none.
    pub(crate) fn node(&self, r: Range<usize>) -> Option<EventNode> {
        let end = r.end.min(self.len());
        if r.start >= end {
            return None;
        }
        let mut sum = Sum::NONE;
        let mut i = r.start;
        while i < end {
            if i.is_multiple_of(FINE * COARSE) && i + FINE * COARSE <= end {
                sum = sum.join(*self.coarse.get(i / (FINE * COARSE))?);
                i += FINE * COARSE;
            } else if i.is_multiple_of(FINE) && i + FINE <= end {
                sum = sum.join(*self.fine.get(i / FINE)?);
                i += FINE;
            } else {
                sum = sum.join(Sum { latest_end: *self.ends.get(i)?, flags: *self.flags.get(i)? });
                i += 1;
            }
        }
        Some(EventNode {
            first_tick: *self.starts.get(r.start)?,
            last_tick: *self.starts.get(end - 1)?,
            flags: sum.flags,
            latest_end: sum.latest_end,
        })
    }

    /// The first of items `r` that ends after `t`; blocks that end by then are passed over whole.
    pub(crate) fn ending_after(&self, r: Range<usize>, t: i64) -> Option<usize> {
        let end = r.end.min(self.len());
        let mut i = r.start;
        while i < end {
            let over = |sums: &[Sum], at: usize| sums.get(at).is_some_and(|s| s.latest_end <= t);
            if i.is_multiple_of(FINE * COARSE) && over(&self.coarse, i / (FINE * COARSE)) {
                i += FINE * COARSE;
            } else if i.is_multiple_of(FINE) && over(&self.fine, i / FINE) {
                i += FINE;
            } else if self.ends.get(i).is_some_and(|e| *e > t) {
                return Some(i);
            } else {
                i += 1;
            }
        }
        None
    }

    /// The first start from which on the items of `self` and `other` are not the same, their numbers aside; None when all
    /// are.
    pub(crate) fn differs_from(&self, other: &Self) -> Option<i64> {
        let items = |x: &Self, i: usize| Some((*x.starts.get(i)?, *x.ends.get(i)?, *x.flags.get(i)?));
        let n = self.len().max(other.len());
        let at = (0..n).find(|i| items(self, *i) != items(other, *i))?;
        self.starts.get(at).into_iter().chain(other.starts.get(at)).min().copied()
    }
}

/// The late items of a track as a reader joins them: those of sealed chunks, and those still open, whose numbers may
/// change. One order over both: by start, then sealed before open, as their ordinals go.
#[derive(Debug, Clone, Default)]
pub struct LateItems {
    pub sealed: std::sync::Arc<LateIndex>,
    pub open: std::sync::Arc<LateIndex>,
}

/// So many of the first sealed items and of the first open ones: a cut through the late items' one order.
type Cut = (usize, usize);

impl LateItems {
    /// The first tick from which on these items are not those of `before`; None when they are the same. Items merged from
    /// one index into the other change nothing.
    pub(crate) fn differs_from(&self, before: &Self) -> Option<i64> {
        if std::sync::Arc::ptr_eq(&self.sealed, &before.sealed) {
            return self.open.differs_from(&before.open);
        }
        let times = |i: LateItem| (i.start, i.end, i.flags);
        let (mut a, mut b) = (self.iter(0..self.len()).map(times), before.iter(0..before.len()).map(times));
        loop {
            match (a.next(), b.next()) {
                (None, None) => return None,
                (x, y) if x == y => {}
                (x, y) => return x.into_iter().chain(y).map(|t| t.0).min(),
            }
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.sealed.len() + self.open.len()
    }

    pub(crate) fn below(&self, t: i64) -> usize {
        self.sealed.below(t) + self.open.below(t)
    }

    pub(crate) fn through(&self, t: i64) -> usize {
        self.sealed.through(t) + self.open.through(t)
    }

    /// The cut with `r` items before it.
    fn cut(&self, r: usize) -> Cut {
        if self.open.len() == 0 {
            return (r.min(self.sealed.len()), 0);
        }
        // the sealed items with fewer than `r` items before them: each is before the cut
        let (mut lo, mut hi) = (0, self.sealed.len().min(r));
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let before = self.sealed.starts().get(mid).map_or(0, |s| self.open.below(*s));
            if mid + before < r {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        (lo, (r - lo).min(self.open.len()))
    }

    /// Late item `r` in order.
    pub(crate) fn get(&self, r: usize) -> Option<LateItem> {
        let (a, b) = self.cut(r);
        match (self.sealed.get(a), self.open.get(b)) {
            (Some(s), Some(o)) if o.start < s.start => Some(o),
            (Some(s), _) => Some(s),
            (None, o) => o,
        }
    }

    /// The summary of late items `r`; None for none.
    pub(crate) fn node(&self, r: Range<usize>) -> Option<EventNode> {
        if r.is_empty() {
            return None;
        }
        let (a, b) = (self.cut(r.start), self.cut(r.end));
        joined(self.sealed.node(a.0..b.0), self.open.node(a.1..b.1))
    }

    /// The place of item `ordinal` of source `source`, which starts in `first..=last`.
    pub(crate) fn find(&self, source: usize, ordinal: u64, ticks: (i64, i64)) -> Option<usize> {
        if let Some(i) = self.sealed.find(source, ordinal, ticks) {
            return Some(i + self.open.below(*self.sealed.starts().get(i)?));
        }
        let i = self.open.find(source, ordinal, ticks)?;
        Some(i + self.sealed.through(*self.open.starts().get(i)?))
    }

    /// The places, in order, of the items of `r` that end after `t`, onto `out`.
    pub(crate) fn ending_after(&self, r: Range<usize>, t: i64, out: &mut Vec<usize>) {
        let (a, b) = (self.cut(r.start), self.cut(r.end));
        let mut at = a.0;
        while let Some(i) = self.sealed.ending_after(at..b.0, t) {
            out.extend(self.sealed.starts().get(i).map(|s| i + self.open.below(*s)));
            at = i + 1;
        }
        at = a.1;
        while let Some(i) = self.open.ending_after(at..b.1, t) {
            out.extend(self.open.starts().get(i).map(|s| i + self.sealed.through(*s)));
            at = i + 1;
        }
        out.sort_unstable();
    }

    pub(crate) fn iter(&self, r: Range<usize>) -> LateIter {
        LateIter {
            items: self.clone(),
            front: self.cut(r.start),
            back: self.cut(r.end.max(r.start)),
        }
    }
}

/// `a` and `b` as one summary, whichever items come first.
pub(super) fn joined(a: Option<EventNode>, b: Option<EventNode>) -> Option<EventNode> {
    match (a, b) {
        (Some(a), Some(b)) => Some(EventNode {
            first_tick: a.first_tick.min(b.first_tick),
            last_tick: a.last_tick.max(b.last_tick),
            flags: a.flags | b.flags,
            latest_end: a.latest_end.max(b.latest_end),
        }),
        (a, b) => a.or(b),
    }
}

/// Late items in order, either way.
#[derive(Debug)]
pub(crate) struct LateIter {
    items: LateItems,
    front: Cut,
    back: Cut,
}

impl LateIter {
    /// The next item from the front, left where it is.
    pub(crate) fn peek_front(&self) -> Option<LateItem> {
        self.at_front().map(|(i, _)| i)
    }

    /// The next item from the back, left where it is.
    pub(crate) fn peek_back(&self) -> Option<LateItem> {
        self.at_back().map(|(i, _)| i)
    }

    fn at_front(&self) -> Option<(LateItem, bool)> {
        let s = (self.front.0 < self.back.0).then(|| self.items.sealed.get(self.front.0)).flatten();
        let o = (self.front.1 < self.back.1).then(|| self.items.open.get(self.front.1)).flatten();
        match (s, o) {
            (Some(s), Some(o)) if o.start < s.start => Some((o, true)),
            (Some(s), _) => Some((s, false)),
            (None, o) => o.map(|o| (o, true)),
        }
    }

    fn at_back(&self) -> Option<(LateItem, bool)> {
        let s = (self.front.0 < self.back.0).then(|| self.items.sealed.get(self.back.0 - 1)).flatten();
        let o = (self.front.1 < self.back.1).then(|| self.items.open.get(self.back.1 - 1)).flatten();
        match (s, o) {
            (Some(s), Some(o)) if o.start < s.start => Some((s, false)),
            (_, Some(o)) => Some((o, true)),
            (s, None) => s.map(|s| (s, false)),
        }
    }
}

impl Iterator for LateIter {
    type Item = LateItem;

    fn next(&mut self) -> Option<LateItem> {
        let (item, is_open) = self.at_front()?;
        if is_open {
            self.front.1 += 1;
        } else {
            self.front.0 += 1;
        }
        Some(item)
    }
}

impl DoubleEndedIterator for LateIter {
    fn next_back(&mut self) -> Option<LateItem> {
        let (item, is_open) = self.at_back()?;
        if is_open {
            self.back.1 -= 1;
        } else {
            self.back.0 -= 1;
        }
        Some(item)
    }
}
