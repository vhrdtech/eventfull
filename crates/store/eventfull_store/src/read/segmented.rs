//! [Segmented]: a growing list kept as shared segments, whose copies share them.

use std::sync::Arc;

/// Items a segment holds.
pub(super) const SEGMENT: usize = 64;

/// A growing array kept as shared segments of `N` items ([SEGMENT] unless named): a copy shares all of them, and
/// appending to a copy copies only its last segment. Every segment but the last is full. Its first items can be dropped
/// ([Self::drop_front]): whole segments go, and the first is read from `skip` on.
#[derive(Debug, Clone)]
pub(super) struct Segmented<T, const N: usize = SEGMENT> {
    pub(super) segments: Vec<Arc<Vec<T>>>,
    /// Items dropped at the start of the first segment
    skip: usize,
    len: usize,
}

impl<T, const N: usize> Default for Segmented<T, N> {
    fn default() -> Self {
        Self { segments: Vec::new(), skip: 0, len: 0 }
    }
}

impl<T, const N: usize> Segmented<T, N> {
    /// About how many bytes its items take, those shared with a copy too.
    pub(super) fn held_bytes(&self) -> usize {
        crate::held_bytes::of_segments(&self.segments)
    }
}

impl<T: Clone, const N: usize> Segmented<T, N> {
    /// Items held.
    pub(super) fn len(&self) -> usize {
        self.len
    }

    pub(super) fn push(&mut self, t: T) {
        match self.segments.last_mut() {
            Some(last) if last.len() < N => Arc::make_mut(last).push(t),
            _ => self.segments.push(Arc::new(vec![t])),
        }
        self.len += 1;
    }

    pub(super) fn get(&self, i: usize) -> Option<&T> {
        let i = i.checked_add(self.skip).filter(|_| i < self.len)?;
        self.segments.get(i / N)?.get(i % N)
    }

    pub(super) fn last(&self) -> Option<&T> {
        self.len.checked_sub(1).and_then(|i| self.get(i))
    }

    /// Keep the first `len` items; a copy shares the segments before the cut.
    pub(super) fn truncate(&mut self, len: usize) {
        if len >= self.len {
            return;
        }
        if len == 0 {
            *self = Self::default();
            return;
        }
        let end = self.skip + len;
        self.segments.truncate(end.div_ceil(N));
        if let Some(last) = self.segments.last_mut() {
            Arc::make_mut(last).truncate(end - (end - 1) / N * N);
        }
        self.len = len;
    }

    /// Drop the first `n` items: the segments they fill whole go, a copy keeps them.
    pub(super) fn drop_front(&mut self, n: usize) {
        if n >= self.len {
            *self = Self::default();
            return;
        }
        let skip = self.skip + n;
        self.segments.drain(..skip / N);
        self.skip = skip % N;
        self.len -= n;
    }

    /// The items of segment `k`, the first of the first one dropped; empty past the last.
    pub(super) fn slice(&self, k: usize) -> &[T] {
        let seg = self.segments.get(k).map_or(&[][..], |s| s.as_slice());
        if k == 0 { seg.get(self.skip..).unwrap_or_default() } else { seg }
    }

    /// The items segment by segment, in order.
    pub(super) fn slices(&self) -> impl Iterator<Item = &[T]> {
        (0..self.segments.len()).map(|k| self.slice(k))
    }

    /// The items from `i` on, in order.
    pub(super) fn iter_from(&self, i: usize) -> impl Iterator<Item = &T> {
        (i..self.len).map(|i| self.get(i).expect("below the length"))
    }

    /// The index of the first item for which `pred` is false, `pred` true for a prefix of the items.
    pub(super) fn partition_point(&self, pred: impl Fn(&T) -> bool) -> usize {
        let s = self.segments.partition_point(|seg| seg.last().is_some_and(&pred));
        // the first segment's last item may be live while its dropped ones don't hold to the order
        let before = |k: usize| if k == 0 { 0 } else { k * N - self.skip };
        match self.segments.get(s) {
            Some(_) => (before(s) + self.slice(s).partition_point(&pred)).min(self.len),
            None => self.len,
        }
    }
}
