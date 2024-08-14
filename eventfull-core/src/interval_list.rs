use std::fmt::{Debug, Formatter};
use std::ops::{Range, RangeBounds, RangeInclusive};

use crate::time::{remap_clamp, Instant};
use crate::util::range_bounds_to_range;

/// List of half-open intervals each containing additional data `T`.
/// Intervals are kept in a sorted order, to guarantee `O(log(N))` access time. Append to the end
/// of the list is `O(1)`.
/// Range iterator is provided to iterate over a subset of intervals overlapping with a query.
pub struct IntervalList<T> {
    // intervals: VecDeque<Node<T>>,
    intervals: Vec<Node<T>>,
}

/// Iterator yielding each interval and associated data for queried subset of intervals.
pub struct IntervalListIter<'a, T> {
    intervals: &'a [Node<T>],
    next_idx: usize,
    len: usize,
}

/// Iterator yielding only associated data for queried subset of intervals.
pub struct IntervalListValueIter<'a, T> {
    intervals: &'a [Node<T>],
    next_idx: usize,
    len: usize,
}

struct Node<T> {
    /// [start, end)
    start: Instant,
    /// [start, end)
    end: Instant,
    value: T,
}

impl<T> IntervalList<T> {
    pub fn new() -> Self {
        IntervalList {
            intervals: Vec::new(),
        }
    }

    /// Insert the half-open interval. Optimized for append operations, which are O(1).
    ///
    /// If `end` <= `start`, end is ignored and zero length interval is inserted at `start`.
    ///
    /// If interval already exists - . Keep order or not?.
    /// If start is the same, but end is different - .
    pub fn insert(&mut self, interval: Range<Instant>, value: T) {
        let start = interval.start;
        let end = interval.end;
        let end = Instant(if end.0 <= start.0 { start.0 + 1 } else { end.0 });
        let node = Node { start, end, value };
        if self.intervals.len() >= 2 {
            let first = self.intervals.get(0).expect("");
            let last = self.intervals.get(self.intervals.len() - 1).expect("");
            if start >= last.end {
                self.intervals.push(node);
            } else if end < first.start {
                self.intervals.insert(0, node);
            } else {
                let idx_hint =
                    remap_clamp(start, first.start..=last.start, 0..=self.intervals.len());
                self.intervals.insert(idx_hint, node);
                self.intervals
                    // .make_contiguous()
                    .sort_unstable_by(|a, b| a.start.cmp(&b.start));
            }
        } else if let Some(first) = self.intervals.get(0) {
            if start >= first.start {
                self.intervals.push(node);
            } else {
                self.intervals.insert(0, node);
            }
        } else {
            self.intervals.push(node);
        }
    }

    /// Insert zero length interval at instant `t`. Shortcut for `insert(t..t+1, value)`.
    pub fn insert_delta(&mut self, t: Instant, value: T) {
        self.insert(Instant(t.0)..Instant(t.0 + 1), value)
    }

    // TODO: pub fn insert_many(&mut self, intervals: &[(Range<Instant>, T)]) {
    //
    // }

    /// Returns the time range span of the interval list.
    pub fn range(&self) -> Option<Range<Instant>> {
        if self.intervals.len() >= 2 {
            let first = self.intervals.get(0).expect("");
            let last = self.intervals.get(self.intervals.len() - 1).expect("");
            // TODO: This is incorrect if overlapping intervals are present, go back up to N and check
            Some(first.start..last.end)
        } else if let Some(first) = self.intervals.get(0) {
            Some(first.start..first.end)
        } else {
            None
        }
    }

    /// Returns the last interval of the interval list.
    /// TODO: If overlap_limit is > 1, and there are overlapping intervals at the end of the list, returns the biggest one?
    pub fn last(&self) -> Option<(Range<Instant>, &T)> {
        if let Some(last) = self.intervals.get(self.intervals.len() - 1) {
            Some((last.start..last.end, &last.value))
        } else {
            None
        }
    }

    /// Modify the end of the latest interval in this list in O(1) time. Can be used to efficiently
    /// grow the last interval without removing/adding or searching for it.
    /// Does nothing if this list is empty.
    pub fn modify_last_end(&mut self, new_end: Instant) {
        let len = self.intervals.len();
        if let Some(last) = self.intervals.get_mut(len - 1) {
            last.end = new_end;
        }
    }

    /// Returns the number of intervals in this interval list.
    pub fn len(&self) -> usize {
        self.intervals.len()
    }

    /// Returns `true` if this list is empty.
    pub fn is_empty(&self) -> bool {
        self.intervals.is_empty()
    }

    /// Reserve capacity for at least `additional` more intervals to be inserted in the given
    /// interval list.
    /// The collection may reserve more space to speculatively avoid frequent reallocations.
    pub fn reserve(&mut self, additional: usize) {
        self.intervals.reserve(additional)
    }

    fn iter_idx_range(&self, range: impl RangeBounds<Instant>) -> RangeInclusive<usize> {
        let full_range = self.range().unwrap_or(Instant(0)..Instant(0));
        let range = range_bounds_to_range(range, full_range);
        // println!("{range:?}");
        let start_idx = self
            .intervals
            .binary_search_by(|node| node.start.cmp(&range.start));
        // println!("start: {start_idx:?}");
        let start_idx = match start_idx {
            Ok(i) => {
                // range.start landed exactly at the start point of the interval at index i
                i /* - overlap_limit */
            }
            Err(i) => {
                // range.start is larger than the start point of the interval at index i - 1
                let i = i.saturating_sub(1 /* + overlap_limit */);
                let node = &self.intervals[i];
                if node.end > range.start {
                    i
                } else {
                    i + 1
                }
            }
        };
        let end_idx = self
            .intervals
            .binary_search_by(|node| node.start.cmp(&range.end));
        // println!("end: {end_idx:?}");
        let end_idx = match end_idx {
            Ok(i) => {
                i /* - overlap_limit */
            }
            Err(i) => {
                let i = i.saturating_sub(1 /* - overlap_limit */);
                i
            }
        };
        start_idx..=end_idx
    }

    /// Get a (range, value) iterator over a subset of intervals that intersects with `range`.
    pub fn iter(&self, range: impl RangeBounds<Instant>) -> IntervalListIter<'_, T> {
        if self.is_empty() {
            return IntervalListIter {
                intervals: &[],
                next_idx: 0,
                len: 0,
            };
        }
        let idx_range = self.iter_idx_range(range);
        let intervals = &self.intervals[idx_range];
        IntervalListIter {
            intervals,
            next_idx: 0,
            len: intervals.len(),
        }
    }

    /// Get a value iterator over a subset of intervals that intersects with `range`.
    pub fn values(&self, range: impl RangeBounds<Instant>) -> IntervalListValueIter<'_, T> {
        if self.is_empty() {
            return IntervalListValueIter {
                intervals: &[],
                next_idx: 0,
                len: 0,
            };
        }
        let idx_range = self.iter_idx_range(range);
        let intervals = &self.intervals[idx_range];
        IntervalListValueIter {
            intervals,
            next_idx: 0,
            len: intervals.len(),
        }
    }
}

impl<'a, T> Iterator for IntervalListIter<'a, T> {
    type Item = (Range<Instant>, &'a T);

    fn next(&mut self) -> Option<Self::Item> {
        if self.next_idx < self.len {
            let node = self.intervals.get(self.next_idx).expect("");
            self.next_idx += 1;
            Some((node.start..node.end, &node.value))
        } else {
            None
        }
    }
}

impl<'a, T> Iterator for IntervalListValueIter<'a, T> {
    type Item = &'a T;

    fn next(&mut self) -> Option<Self::Item> {
        if self.next_idx < self.len {
            let node = self.intervals.get(self.next_idx).expect("");
            self.next_idx += 1;
            Some(&node.value)
        } else {
            None
        }
    }
}

impl<T: Debug> Debug for IntervalList<T> {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "[")?;
        let len = self.intervals.len();
        for (idx, node) in self.intervals.iter().enumerate() {
            if node.start.0 + 1 == node.end.0 {
                write!(f, "{:?} => {:?}", node.start, node.value)?;
            } else {
                write!(f, "{:?}..{:?} => {:?}", node.start, node.end, node.value)?;
            }
            if idx < len - 1 {
                write!(f, ", ")?;
            }
        }
        write!(f, "]")
    }
}

#[cfg(test)]
mod tests {
    use crate::interval_list::IntervalList;
    use crate::time::Instant;

    #[test]
    fn sanity_check() {
        let mut list = IntervalList::new();
        list.insert(Instant(0)..Instant(10), 'a');
        list.insert(Instant(10)..Instant(20), 'b');

        println!("{list:?}");
        assert_eq!(list.range(), Some(Instant(0)..Instant(20)));
        assert_eq!(list.last(), Some((Instant(10)..Instant(20), &'b')));
    }

    #[test]
    fn iterator_open_range() {
        let list: IntervalList<char> = IntervalList::new();
        let mut iter = list.iter(..);
        assert!(iter.next().is_none());

        let mut list = IntervalList::new();
        list.insert(Instant(0)..Instant(10), 'a');
        let mut iter = list.iter(..);
        assert_eq!(iter.next(), Some((Instant(0)..Instant(10), &'a')));
        assert!(iter.next().is_none());

        let mut list = IntervalList::new();
        list.insert(Instant(0)..Instant(10), 'a');
        list.insert(Instant(10)..Instant(20), 'b');
        let mut iter = list.iter(..);
        assert_eq!(iter.next(), Some((Instant(0)..Instant(10), &'a')));
        assert_eq!(iter.next(), Some((Instant(10)..Instant(20), &'b')));
        assert!(iter.next().is_none());

        let mut list = IntervalList::new();
        list.insert(Instant(0)..Instant(10), 'a');
        list.insert(Instant(10)..Instant(20), 'b');
        list.insert(Instant(20)..Instant(30), 'c');
        let mut iter = list.iter(..);
        assert_eq!(iter.next(), Some((Instant(0)..Instant(10), &'a')));
        assert_eq!(iter.next(), Some((Instant(10)..Instant(20), &'b')));
        assert_eq!(iter.next(), Some((Instant(20)..Instant(30), &'c')));
        assert!(iter.next().is_none());
    }

    #[test]
    fn iterator_bigger_range() {
        let mut list = IntervalList::new();
        list.insert(Instant(0)..Instant(10), 'a');
        list.insert(Instant(10)..Instant(20), 'b');
        list.insert(Instant(30)..Instant(40), 'c');
        let mut iter = list.iter(Instant(-10)..Instant(50));
        assert_eq!(iter.next(), Some((Instant(0)..Instant(10), &'a')));
        assert_eq!(iter.next(), Some((Instant(10)..Instant(20), &'b')));
        assert_eq!(iter.next(), Some((Instant(30)..Instant(40), &'c')));
        assert!(iter.next().is_none());
    }

    #[test]
    fn iterator_mixed() {
        let mut list = IntervalList::new();
        list.insert(Instant(0)..Instant(10), 'a');
        list.insert(Instant(10)..Instant(20), 'b');
        list.insert(Instant(30)..Instant(40), 'c');
        let mut iter = list.values(Instant(0)..Instant(5));
        assert_eq!(iter.next(), Some(&'a'));
        assert!(iter.next().is_none());

        let mut iter = list.values(Instant(0)..Instant(10));
        assert_eq!(iter.next(), Some(&'a'));
        assert_eq!(iter.next(), Some(&'b'));
        assert!(iter.next().is_none());

        let mut iter = list.values(Instant(5)..Instant(15));
        assert_eq!(iter.next(), Some(&'a'));
        assert_eq!(iter.next(), Some(&'b'));
        assert!(iter.next().is_none());

        let mut iter = list.values(Instant(25)..Instant(50));
        assert_eq!(iter.next(), Some(&'c'));
        assert!(iter.next().is_none());

        let mut iter = list.values(Instant(25)..Instant(30));
        assert_eq!(iter.next(), Some(&'c'));
        assert!(iter.next().is_none());

        let mut iter = list.values(Instant(31)..Instant(39));
        assert_eq!(iter.next(), Some(&'c'));
        assert!(iter.next().is_none());

        let mut iter = list.values(Instant(20)..Instant(30));
        assert_eq!(iter.next(), Some(&'c'));
        assert!(iter.next().is_none());
    }
}
