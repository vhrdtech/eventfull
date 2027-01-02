//! [Held]: a reader's list of a track's chunks (or summary blocks), whose first ones are dropped as cheaply as the
//! last ones are added: what a reader of a chain whose oldest pieces go needs.
//!
//! The list is kept in segments of `SEGMENT` items. Appending fills the last segment, which grows as a list does, so
//! a list of a few items holds a few; dropping the first `n` lets go of the segments they fill whole and reads the
//! first one from an offset. So a drop costs the segments dropped,
//! never the items held, and an item keeps its place among those after it.
//!
//! A list's stamp ([Held::stamp]) stays while items are only added at the end or dropped at the start, and changes with
//! any other change; with [Held::dropped], what holds a place of a list's items can tell they are the same.

use std::ops::Index;
use std::sync::atomic::{AtomicU64, Ordering};

/// The last stamp given to a list ([Held::stamp]).
static STAMPS: AtomicU64 = AtomicU64::new(0);

/// A stamp no list had.
fn fresh_stamp() -> u64 {
    STAMPS.fetch_add(1, Ordering::Relaxed) + 1
}

/// Items a segment holds.
const SEGMENT: usize = 1024;

/// A list in order whose first items can be dropped, see the [module docs](self).
#[derive(Clone)]
pub struct Held<T> {
    segments: Vec<Vec<T>>,
    /// Items dropped at the start of the first segment
    skip: usize,
    len: usize,
    /// Items dropped at the start since the list got its stamp
    dropped: u64,
    /// Changes when the list changes but by an item added at the end or items dropped at the start
    stamp: u64,
}

impl<T> Held<T> {
    /// About how many bytes its items take.
    pub(crate) fn held_bytes(&self) -> usize {
        crate::held_bytes::of_list(&self.segments) + self.segments.iter().map(crate::held_bytes::of_list).sum::<usize>()
    }
}

impl<T> Default for Held<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: core::fmt::Debug> core::fmt::Debug for Held<T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl<T: PartialEq> PartialEq for Held<T> {
    fn eq(&self, other: &Self) -> bool {
        self.len == other.len && self.iter().eq(other.iter())
    }
}

impl<T: Eq> Eq for Held<T> {}

impl<T: PartialEq> PartialEq<[T]> for Held<T> {
    fn eq(&self, other: &[T]) -> bool {
        self.len == other.len() && self.iter().eq(other.iter())
    }
}

impl<T> From<Vec<T>> for Held<T> {
    fn from(mut items: Vec<T>) -> Self {
        if items.is_empty() {
            return Self::default();
        }
        let len = items.len();
        if len <= SEGMENT {
            // the list is the one segment, its spare room let go
            items.shrink_to_fit();
            return Self {
                segments: vec![items],
                skip: 0,
                len,
                dropped: 0,
                stamp: fresh_stamp(),
            };
        }
        let mut h = Self::default();
        h.extend(items);
        h
    }
}

impl<T> Extend<T> for Held<T> {
    fn extend<I: IntoIterator<Item = T>>(&mut self, items: I) {
        for t in items {
            self.push(t);
        }
    }
}

impl<T> Index<usize> for Held<T> {
    type Output = T;

    fn index(&self, i: usize) -> &T {
        self.get(i).expect("an index below the length")
    }
}

impl<'a, T> IntoIterator for &'a Held<T> {
    type Item = &'a T;
    type IntoIter = Iter<'a, T>;

    fn into_iter(self) -> Iter<'a, T> {
        self.iter()
    }
}

/// The items of a [Held] in order, from a place on.
#[derive(Debug, Clone)]
pub struct Iter<'a, T> {
    held: &'a Held<T>,
    at: usize,
    end: usize,
}

impl<'a, T> Iterator for Iter<'a, T> {
    type Item = &'a T;

    fn next(&mut self) -> Option<&'a T> {
        let t = (self.at < self.end).then(|| self.held.get(self.at)).flatten()?;
        self.at += 1;
        Some(t)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let n = self.end - self.at;
        (n, Some(n))
    }
}

impl<T> DoubleEndedIterator for Iter<'_, T> {
    fn next_back(&mut self) -> Option<Self::Item> {
        (self.at < self.end).then_some(())?;
        self.end -= 1;
        self.held.get(self.end)
    }
}

impl<T> ExactSizeIterator for Iter<'_, T> {}

impl<T> Held<T> {
    /// An empty list.
    pub const fn new() -> Self {
        Self { segments: Vec::new(), skip: 0, len: 0, dropped: 0, stamp: 0 }
    }

    /// The list's stamp: the same while its items were only added at the end or dropped at the start, the item at
    /// place `i` then the one that was at `i + dropped` before, counting [Self::dropped] then and now.
    pub fn stamp(&self) -> u64 {
        self.stamp
    }

    /// The items dropped at the start since the list got its [stamp](Self::stamp).
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// How many items are held.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether no item is held.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Item `i`, counted from the first held; None past the last.
    pub fn get(&self, i: usize) -> Option<&T> {
        let i = i.checked_add(self.skip).filter(|_| i < self.len)?;
        self.segments.get(i / SEGMENT)?.get(i % SEGMENT)
    }

    /// The first item held.
    pub fn first(&self) -> Option<&T> {
        self.get(0)
    }

    /// The last item held.
    pub fn last(&self) -> Option<&T> {
        self.len.checked_sub(1).and_then(|i| self.get(i))
    }

    /// The items held, in order.
    pub fn iter(&self) -> Iter<'_, T> {
        self.iter_in(0..self.len)
    }

    /// The items of places `range`, in order.
    pub fn iter_in(&self, range: core::ops::Range<usize>) -> Iter<'_, T> {
        let end = range.end.min(self.len);
        Iter { held: self, at: range.start.min(end), end }
    }

    /// The index of the first item for which `pred` is false, `pred` true for a prefix of the items.
    pub fn partition_point(&self, pred: impl Fn(&T) -> bool) -> usize {
        let s = self.segments.partition_point(|seg| seg.last().is_some_and(&pred));
        let Some(seg) = self.segments.get(s) else { return self.len };
        let (live, before) = match s {
            0 => (seg.get(self.skip..).unwrap_or_default(), 0),
            _ => (seg.as_slice(), s * SEGMENT - self.skip),
        };
        before + live.partition_point(&pred)
    }

    pub(crate) fn push(&mut self, t: T) {
        if self.len == 0 {
            // a list started again is another list
            self.stamp = fresh_stamp();
            self.dropped = 0;
        }
        match self.segments.last_mut() {
            // a segment grows as a list does, to SEGMENT at most: a track of a few chunks holds a few
            Some(last) if last.len() < SEGMENT => last.push(t),
            _ => self.segments.push(vec![t]),
        }
        self.len += 1;
    }

    pub(crate) fn get_mut(&mut self, i: usize) -> Option<&mut T> {
        let i = i.checked_add(self.skip).filter(|_| i < self.len)?;
        self.stamp = fresh_stamp();
        self.segments.get_mut(i / SEGMENT)?.get_mut(i % SEGMENT)
    }

    /// Where an item of key `key` is, or would go to keep the order, as [slice::binary_search_by_key].
    pub fn binary_search_by_key<K: Ord>(&self, key: &K, f: impl Fn(&T) -> K) -> Result<usize, usize> {
        let p = self.partition_point(|t| f(t) < *key);
        match self.get(p) {
            Some(t) if f(t) == *key => Ok(p),
            _ => Err(p),
        }
    }

    /// Put `t` at place `p`: a push at the end, else O(items), for what comes out of order.
    pub(crate) fn insert(&mut self, p: usize, t: T) {
        if p >= self.len {
            self.push(t);
            return;
        }
        let mut v = std::mem::take(self).into_vec();
        v.insert(p, t);
        *self = Self::from(v);
    }

    /// Keep only the items `keep` is true of, in order: O(items), in place, allocating nothing. A list that lost none
    /// keeps its stamp.
    pub(crate) fn retain(&mut self, mut keep: impl FnMut(&T) -> bool) {
        let mut kept = 0;
        for i in 0..self.len {
            if !keep(self.get(i).expect("a place below the length")) {
                continue;
            }
            if kept != i {
                self.swap(kept, i);
            }
            kept += 1;
        }
        if kept == self.len {
            return;
        }
        if kept == 0 {
            *self = Self::default();
            return;
        }
        let end = kept + self.skip;
        let segments = end.div_ceil(SEGMENT);
        self.segments.truncate(segments);
        if let Some(last) = self.segments.last_mut() {
            last.truncate(end - (segments - 1) * SEGMENT);
        }
        self.len = kept;
        self.stamp = fresh_stamp();
        self.dropped = 0;
    }

    /// Swap the items at places `a` and `b`, `a` before `b`.
    fn swap(&mut self, a: usize, b: usize) {
        let (a, b) = (a + self.skip, b + self.skip);
        let (sa, sb) = (a / SEGMENT, b / SEGMENT);
        if sa == sb {
            self.segments.get_mut(sa).expect("a segment of a place held").swap(a % SEGMENT, b % SEGMENT);
            return;
        }
        let (front, back) = self.segments.split_at_mut(sb);
        let x = front.get_mut(sa).and_then(|s| s.get_mut(a % SEGMENT)).expect("a place held");
        let y = back.first_mut().and_then(|s| s.get_mut(b % SEGMENT)).expect("a place held");
        core::mem::swap(x, y);
    }

    /// Take the last item off.
    pub(crate) fn pop(&mut self) -> Option<T> {
        let t = self.segments.last_mut()?.pop()?;
        if self.segments.last().is_some_and(Vec::is_empty) {
            self.segments.pop();
        }
        self.len -= 1;
        self.stamp = fresh_stamp();
        if self.len == 0 {
            *self = Self::default();
        }
        Some(t)
    }

    /// Drop the first `n` items: the segments they fill whole go.
    pub(crate) fn drop_front(&mut self, n: usize) {
        if n >= self.len {
            *self = Self::default();
            return;
        }
        let skip = self.skip + n;
        self.segments.drain(..skip / SEGMENT);
        self.skip = skip % SEGMENT;
        self.len -= n;
        self.dropped += n as u64;
    }

    /// The items as one list, for what changes them in the middle: O(items).
    pub fn into_vec(self) -> Vec<T> {
        let skip = self.skip;
        self.segments.into_iter().flatten().skip(skip).collect()
    }
}

impl<T: Clone> Held<T> {
    /// A copy of the items held, in order.
    pub fn to_vec(&self) -> Vec<T> {
        self.iter().cloned().collect()
    }
}

/// A list of numbered items, whose first items can be dropped, and any in between.
///
/// Each item keeps its number, so what names an item by number never changes when others go. For a chain's sources and
/// pieces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Numbered<T> {
    /// The number of each item, in order
    numbers: Vec<usize>,
    items: Vec<T>,
    /// The number the next item pushed gets
    end: usize,
}

impl<T> Default for Numbered<T> {
    fn default() -> Self {
        Self::starting_at(0)
    }
}

impl<T> Index<usize> for Numbered<T> {
    type Output = T;

    fn index(&self, i: usize) -> &T {
        self.get(i).expect("a number of an item held")
    }
}

impl<'a, T> IntoIterator for &'a Numbered<T> {
    type Item = &'a T;
    type IntoIter = core::slice::Iter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<T> Numbered<T> {
    /// About how many bytes the list takes, without what its items hold.
    pub(crate) fn held_bytes(&self) -> usize {
        crate::held_bytes::of_list(&self.numbers) + crate::held_bytes::of_list(&self.items)
    }

    /// An empty list whose first item will be number `first`.
    pub(crate) const fn starting_at(first: usize) -> Self {
        Self { numbers: Vec::new(), items: Vec::new(), end: first }
    }

    /// The number of the first item held: those before it were dropped.
    pub fn first(&self) -> usize {
        self.numbers.first().copied().unwrap_or(self.end)
    }

    /// The number the next item pushed gets.
    pub fn end(&self) -> usize {
        self.end
    }

    /// How many items are held.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether no item is held.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Where item number `i` is among those held; None when it was dropped or is past the last.
    pub fn place(&self, i: usize) -> Option<usize> {
        // where none in between went, and behind the last that did
        let from_first = i.checked_sub(self.first())?;
        if self.numbers.get(from_first) == Some(&i) {
            return Some(from_first);
        }
        self.numbers.binary_search(&i).ok()
    }

    /// Item number `i`; None when it was dropped or is past the last.
    pub fn get(&self, i: usize) -> Option<&T> {
        self.items.get(self.place(i)?)
    }

    pub(crate) fn get_mut(&mut self, i: usize) -> Option<&mut T> {
        let place = self.place(i)?;
        self.items.get_mut(place)
    }

    /// The last item and its number.
    pub fn last(&self) -> Option<(usize, &T)> {
        Some((*self.numbers.last()?, self.items.last()?))
    }

    /// The items held, in order.
    pub fn iter(&self) -> core::slice::Iter<'_, T> {
        self.items.iter()
    }

    #[expect(clippy::iter_without_into_iter, reason = "changing the items is the crate's own, never a caller's")]
    pub(crate) fn iter_mut(&mut self) -> core::slice::IterMut<'_, T> {
        self.items.iter_mut()
    }

    /// The items held with their numbers, in order.
    pub fn numbered(&self) -> impl DoubleEndedIterator<Item = (usize, &T)> + ExactSizeIterator {
        self.numbers.iter().copied().zip(&self.items)
    }

    /// The numbers of the items held, in order.
    pub fn numbers(&self) -> &[usize] {
        &self.numbers
    }

    /// The items held, as a slice: that at place `p` has the number at place `p` of [Self::numbers].
    pub fn as_slice(&self) -> &[T] {
        &self.items
    }

    pub(crate) fn push(&mut self, t: T) {
        self.push_at(self.end, t);
    }

    /// Push `t` as item number `i`, at least [Self::end]: no item has the numbers between.
    pub(crate) fn push_at(&mut self, i: usize, t: T) {
        debug_assert!(i >= self.end, "numbers only grow");
        self.numbers.push(i);
        self.items.push(t);
        self.end = i + 1;
    }

    /// Drop the items numbered `end` and after.
    pub(crate) fn truncate(&mut self, end: usize) {
        self.end = self.end.min(end.max(self.first()));
        let n = self.numbers.partition_point(|i| *i < end);
        self.numbers.truncate(n);
        self.items.truncate(n);
    }

    /// Drop the items numbered below `first`; a list that held none of them starts at `first` empty.
    pub(crate) fn drop_before(&mut self, first: usize) {
        let n = self.numbers.partition_point(|i| *i < first);
        self.numbers.drain(..n);
        self.items.drain(..n);
        if self.items.is_empty() {
            self.end = self.end.max(first);
        }
    }

    /// Keep only the items whose number `keep` is true of.
    pub(crate) fn retain(&mut self, mut keep: impl FnMut(usize) -> bool) {
        let mut numbers = self.numbers.iter();
        self.items.retain(|_| numbers.next().is_some_and(|i| keep(*i)));
        self.numbers.retain(|i| keep(*i));
    }
}

impl<T> FromIterator<(usize, T)> for Numbered<T> {
    /// The list of these items, their numbers in order.
    fn from_iter<I: IntoIterator<Item = (usize, T)>>(items: I) -> Self {
        let mut list = Self::starting_at(0);
        for (i, t) in items {
            list.push_at(i, t);
        }
        list
    }
}

impl<T: Clone> Numbered<T> {
    /// A copy of the items held, in order.
    pub fn to_vec(&self) -> Vec<T> {
        self.items.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Drops, pushes and searches agree with a plain list across segment edges.
    #[test]
    fn a_held_list_is_a_list_with_its_front_dropped() {
        let mut h = Held::default();
        let mut v: Vec<u64> = Vec::new();
        let mut next = 0;
        for (push, drop) in [(3000, 1), (10, 1023), (2048, 1024), (5, 0), (1, 2000), (4000, 4000), (7, 3)] {
            for _ in 0..push {
                h.push(next);
                v.push(next);
                next += 1;
            }
            h.drop_front(drop);
            v.drain(..drop.min(v.len()));
            assert_eq!(h.to_vec(), v);
            assert_eq!(h.len(), v.len());
            assert_eq!(h.first(), v.first());
            assert_eq!(h.last(), v.last());
            assert_eq!(h.iter().rev().copied().collect::<Vec<_>>(), v.iter().rev().copied().collect::<Vec<_>>());
            for probe in [0, next / 3, next / 2, next.saturating_sub(1), next + 1] {
                assert_eq!(h.partition_point(|x| *x < probe), v.partition_point(|x| *x < probe), "{probe}");
            }
        }
        assert_eq!(h.pop(), v.pop());
        assert_eq!(h.clone().into_vec(), v);
    }

    /// Retains agree with a plain list's across segment edges and after drops, moving items within the segments held.
    #[test]
    fn a_retain_keeps_items_in_place() {
        for (len, drop) in [(10, 0), (3000, 700), (2048, 1024), (5000, 1)] {
            for every in [2, 3, 1000, 7000] {
                let mut h = Held::default();
                let mut v: Vec<u64> = (0..len).collect();
                h.extend(v.iter().copied());
                h.drop_front(drop);
                v.drain(..drop);
                let segments = h.segments.iter().map(|s| s.as_ptr()).collect::<Vec<_>>();
                h.retain(|t| t % every != 1);
                v.retain(|t| t % every != 1);
                assert_eq!(h.to_vec(), v, "{len} items, {drop} dropped, every {every}");
                assert_eq!((h.len(), h.first(), h.last()), (v.len(), v.first(), v.last()));
                let kept = h.segments.iter().map(|s| s.as_ptr()).collect::<Vec<_>>();
                assert_eq!(Some(&kept[..]), segments.get(..kept.len()), "the segments kept in place");
                h.push(99_999);
                v.push(99_999);
                assert_eq!(h.to_vec(), v, "a push after a retain");
            }
        }
        let mut h = Held::from(vec![1, 2, 3]);
        let stamp = h.stamp();
        h.retain(|_| true);
        assert_eq!(h.stamp(), stamp, "a list that lost none is the same list");
        h.retain(|_| false);
        assert!(h.is_empty());
    }

    /// A list keeps its stamp while items are added at the end or dropped at the start, counting those dropped; any
    /// other change, or a list started again, gives a stamp no list had.
    #[test]
    fn a_list_keeps_its_stamp_while_it_only_grows_and_drops() {
        let mut h = Held::from((0..10).collect::<Vec<u32>>());
        let first = h.stamp();
        h.push(10);
        h.drop_front(3);
        assert_eq!((h.stamp(), h.dropped(), h.first()), (first, 3, Some(&3)));
        let mut seen = vec![first];
        let mut changed = |h: &Held<u32>| {
            assert!(!seen.contains(&h.stamp()), "a stamp no list had");
            seen.push(h.stamp());
        };
        h.insert(2, 99);
        changed(&h);
        assert_eq!(h.dropped(), 0, "counted from the new stamp");
        h.pop();
        changed(&h);
        *h.get_mut(0).expect("an item") = 7;
        changed(&h);
        h.retain(|t| *t != 7);
        changed(&h);
        h.drop_front(h.len());
        h.push(1);
        changed(&h);
        assert_eq!(h.clone().stamp(), h.stamp(), "a copy holds the same items");
    }

    /// Items keep their numbers when those before them are dropped.
    #[test]
    fn a_numbered_list_keeps_numbers_across_drops() {
        let mut n = Numbered::starting_at(3);
        for t in [10, 11, 12, 13] {
            n.push(t);
        }
        assert_eq!((n.first(), n.end(), n.get(4), n.get(2)), (3, 7, Some(&11), None));
        n.drop_before(5);
        assert_eq!((n.first(), n.end(), n.get(5), n.get(4), n.last()), (5, 7, Some(&12), None, Some((6, &13))));
        n.drop_before(9);
        assert!(n.is_empty());
        assert_eq!((n.first(), n.end()), (9, 9));
        n.push(20);
        assert_eq!(n.numbered().collect::<Vec<_>>(), [(9, &20)]);
        n.truncate(9);
        assert_eq!(n.end(), 9);
    }
    /// Items keep their numbers when some in between are dropped, and the numbers of those gone are never given again.
    #[test]
    fn a_numbered_list_keeps_numbers_across_holes() {
        let mut n: Numbered<u32> = (3..).zip([10, 11, 12, 13, 14]).collect();
        n.retain(|i| i != 4 && i != 7);
        assert_eq!((n.first(), n.end(), n.len()), (3, 8, 3));
        assert_eq!(n.numbered().collect::<Vec<_>>(), [(3, &10), (5, &12), (6, &13)]);
        assert_eq!([3, 4, 5, 6, 7, 8].map(|i| n.get(i).copied()), [Some(10), None, Some(12), Some(13), None, None]);
        assert_eq!(n.last(), Some((6, &13)));
        n.push(20);
        assert_eq!((n.get(8), n.place(8)), (Some(&20), Some(3)));
        n.drop_before(4);
        assert_eq!((n.first(), n.place(5)), (5, Some(0)));
        n.truncate(6);
        assert_eq!((n.end(), n.numbers()), (6, &[5][..]));
    }
}
