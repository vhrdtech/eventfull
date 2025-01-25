use std::fmt::{Debug, Formatter};
use std::marker::PhantomData;
use std::ops::{Range, RangeBounds, RangeInclusive};

use arrow::array::{BufferBuilder, GenericByteArray, GenericByteBuilder};
use arrow::buffer::Buffer;
use arrow::datatypes::{ArrowNativeType, GenericBinaryType};

use crate::time::Instant;
use crate::util::range_bounds_to_range;

/// Growing array of events with associated start and optionally stop instants in time.
/// Intervals are kept in a sorted order, to guarantee `O(log(N))` access time. Only push_back
/// operation is supported, which is `O(1)`.
/// Range iterator is provided to iterate over a subset of intervals overlapping with a query.
/// If all intervals are zero length, then only start instants are kept in memory.
pub struct EventStoreBuilder<D> {
    starts: BufferBuilder<i64>,
    // TODO: Switch to u32 durations to save some RAM?
    /// If None - all intervals are 0 length.
    ends: Option<BufferBuilder<i64>>,
    data_store: D,
}

pub struct EventStore<D> {
    starts: Buffer,
    ends: Option<Buffer>,
    data_store: D,
}

pub trait EventStoreDataBuilder<'a> {
    type Type;
    type FilledStoreType;

    fn append(&mut self, value: Self::Type);

    fn capacity(&self) -> usize;
    fn len(&self) -> usize;

    fn finish(&mut self) -> Self::FilledStoreType;
}

pub trait EventStoreDataAccessor<'a> {
    type Type;

    fn get(&'a self, idx: usize) -> Option<Self::Type>;
}

pub struct EventStorePrimitiveDataBuilder<T: ArrowNativeType> {
    data: BufferBuilder<T>,
}

impl<'a, T: ArrowNativeType> EventStoreDataBuilder<'a> for EventStorePrimitiveDataBuilder<T> {
    type Type = T;
    type FilledStoreType = EventStorePrimitiveData<T>;

    fn append(&mut self, value: Self::Type) {
        self.data.append(value);
    }

    fn capacity(&self) -> usize {
        self.data.capacity()
    }

    fn len(&self) -> usize {
        self.data.len()
    }

    fn finish(&mut self) -> Self::FilledStoreType {
        EventStorePrimitiveData {
            data: self.data.finish(),
            _phantom: PhantomData::default(),
        }
    }
}

impl<'a, T: ArrowNativeType> EventStoreDataAccessor<'a> for EventStorePrimitiveDataBuilder<T> {
    type Type = T;

    fn get(&'a self, idx: usize) -> Option<Self::Type> {
        self.data.as_slice().get(idx).copied()
    }
}

impl<T: ArrowNativeType> EventStorePrimitiveDataBuilder<T> {
    pub fn with_capacity(capacity: usize) -> Self {
        EventStorePrimitiveDataBuilder {
            data: BufferBuilder::new(capacity),
        }
    }
}

pub struct EventStorePrimitiveData<T> {
    data: Buffer,
    _phantom: PhantomData<T>,
}

impl<'a, T: ArrowNativeType> EventStoreDataAccessor<'a> for EventStorePrimitiveData<T> {
    type Type = &'a T;

    fn get(&'a self, idx: usize) -> Option<Self::Type> {
        self.data.typed_data::<T>().get(idx)
    }
}

pub struct EventStoreByteArrayDataBuilder {
    data: GenericByteBuilder<GenericBinaryType<i32>>,
    data_capacity: usize,
}

impl<'a> EventStoreDataBuilder<'a> for EventStoreByteArrayDataBuilder {
    type Type = &'a [u8];
    type FilledStoreType = EventStoreByteArrayData;

    fn append(&mut self, value: &[u8]) {
        self.data.append_value(value);
    }

    fn capacity(&self) -> usize {
        self.data_capacity
    }

    fn len(&self) -> usize {
        self.data.values_slice().len()
    }

    fn finish(&mut self) -> Self::FilledStoreType {
        EventStoreByteArrayData {
            data: self.data.finish(),
        }
    }
}

impl<'a> EventStoreDataAccessor<'a> for EventStoreByteArrayDataBuilder {
    type Type = &'a [u8];

    fn get(&'a self, idx: usize) -> Option<Self::Type> {
        let offsets = self.data.offsets_slice();
        let offset = offsets[idx] as usize;
        let end = offsets[idx + 1] as usize;
        Some(&self.data.values_slice()[offset..end])
    }
}

impl EventStoreByteArrayDataBuilder {
    pub fn new(item_capacity: usize, data_capacity: usize) -> Self {
        EventStoreByteArrayDataBuilder {
            data: GenericByteBuilder::with_capacity(item_capacity, data_capacity),
            data_capacity,
        }
    }
}

pub struct EventStoreByteArrayData {
    data: GenericByteArray<GenericBinaryType<i32>>,
}

impl<'a> EventStoreDataAccessor<'a> for EventStoreByteArrayData {
    type Type = &'a [u8];

    fn get(&'a self, idx: usize) -> Option<Self::Type> {
        Some(self.data.value(idx))
    }
}

/// Iterator yielding each interval and associated data.
pub struct EventStoreIter<'a, A> {
    starts: &'a [i64],
    ends: Option<&'a [i64]>,
    data_store: &'a A,
    next_idx: usize,
    len: usize,
}

impl<'b, D: EventStoreDataBuilder<'b>> EventStoreBuilder<D> {
    pub fn new(data_store: D) -> Self {
        EventStoreBuilder {
            starts: BufferBuilder::new(1024),
            ends: None,
            data_store,
        }
    }

    pub fn with_capacity(elements: usize, data_store: D) -> Self {
        EventStoreBuilder {
            starts: BufferBuilder::new(elements * 8),
            ends: None,
            data_store,
        }
    }

    pub fn append(&mut self, interval: Range<Instant>, value: D::Type) {
        let start = interval.start;
        let end = interval.end;
        if let Some(last_start) = self.starts.as_slice().last() {
            // TODO: Log error?
            if *last_start >= start.0 {
                return;
            }
        }
        self.starts.append(start.0);
        self.data_store.append(value);
        if start != end {
            match &mut self.ends {
                None => {
                    let mut ends = self.populate_ends();
                    ends.append(end.0);
                    self.ends = Some(ends);
                }
                Some(ends) => {
                    ends.append(end.0);
                }
            }
        }
    }

    fn populate_ends(&self) -> BufferBuilder<i64> {
        let mut ends = BufferBuilder::new(self.starts.capacity());
        let skip_last_idx = self.starts.len().saturating_sub(1);
        for prev_start in &self.starts.as_slice()[..skip_last_idx] {
            ends.append(*prev_start);
        }
        ends
    }

    // TODO: pub fn insert_many(&mut self, intervals: &[(Range<Instant>, T)]) {
    //
    // }

    /// Returns the last interval of the interval list.
    /// TODO: If overlap_limit is > 1, and there are overlapping intervals at the end of the list, returns the biggest one?
    pub fn last(&self) -> Option<Range<Instant>> {
        self.starts.as_slice().last().and_then(|last_start| {
            let last_end = self.ends.as_ref().and_then(|ends| ends.as_slice().last());
            Some(Instant(*last_start)..Instant(*last_end.unwrap_or(last_start)))
        })
    }

    /// Modify the end of the latest interval in this list in O(1) time. Can be used to efficiently
    /// grow the last interval without removing/adding or searching for it.
    /// Does nothing if this list is empty.
    pub fn modify_last_end(&mut self, new_end: Instant) {
        if self.starts.is_empty() {
            return;
        }
        if let Some(ends) = &mut self.ends {
            if let Some(last_end) = ends.as_slice_mut().last_mut() {
                *last_end = new_end.0;
            }
        } else {
            let mut ends = self.populate_ends();
            ends.append(new_end.0);
            self.ends = Some(ends);
        }
    }

    /// Returns the number of intervals in this interval list.
    pub fn len(&self) -> usize {
        self.starts.len()
    }

    /// Returns `true` if this list is empty.
    pub fn is_empty(&self) -> bool {
        self.starts.is_empty()
    }

    pub fn data_store(&self) -> &D {
        &self.data_store
    }

    fn iter_idx_range(&self, range: impl RangeBounds<Instant>) -> Option<RangeInclusive<usize>> {
        let full_range = self.range()?;
        let range = range_bounds_to_range(range, &full_range);
        // println!("{range:?}");
        let start_idx = self
            .starts
            .as_slice()
            .binary_search_by(|start| start.cmp(&range.start.0));
        // println!("start: {start_idx:?}");
        let start_idx = if range.start < full_range.start {
            None
        } else {
            match start_idx {
                Ok(i) => {
                    // range.start landed exactly at the start point of the interval at index i
                    Some(i /* - overlap_limit */)
                }
                Err(i) => {
                    // range.start is larger than the start point of the interval at index i - 1
                    let i = i.saturating_sub(1 /* + overlap_limit */);
                    let end = self
                        .ends
                        .as_ref()
                        .map(|ends| ends.as_slice()[i])
                        .unwrap_or(self.starts.as_slice()[i]);
                    if end > range.start.0 {
                        Some(i)
                    } else {
                        Some(i + 1)
                    }
                }
            }
        };
        let end_idx = if range.end < full_range.start {
            None
        } else {
            let end_idx = self
                .starts
                .as_slice()
                .binary_search_by(|start| start.cmp(&range.end.0));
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
            Some(end_idx)
        };
        // println!("{:?} {:?}", start_idx, end_idx);
        match (start_idx, end_idx) {
            (Some(start_idx), Some(end_idx)) => Some(start_idx..=end_idx),
            (None, Some(end_idx)) => Some(0..=end_idx),
            _ => None,
        }
    }

    /// Get a (range, value) iterator over a subset of intervals that intersects with `range`.
    pub fn iter(&self, range: impl RangeBounds<Instant>) -> EventStoreIter<'_, D> {
        if self.is_empty() {
            return EventStoreIter {
                starts: &[],
                ends: None,
                data_store: &self.data_store,
                next_idx: 0,
                len: 0,
            };
        }
        let Some(idx_range) = self.iter_idx_range(range) else {
            return EventStoreIter {
                starts: &[],
                ends: None,
                data_store: &self.data_store,
                next_idx: 0,
                len: 0,
            };
        };
        let starts = &self.starts.as_slice()[idx_range.clone()];
        let ends = self.ends.as_ref().map(|ends| &ends.as_slice()[idx_range]);
        EventStoreIter {
            starts,
            ends,
            next_idx: 0,
            len: starts.len(),
            data_store: &self.data_store,
        }
    }

    pub fn start(&self) -> Option<Instant> {
        self.starts.as_slice().first().map(|s| Instant(*s))
    }

    pub fn end(&self) -> Option<Instant> {
        let last_start = self.starts.as_slice().last()?;
        let end = self
            .ends
            .as_ref()
            .map(|ends| ends.as_slice().last())
            .flatten()
            .unwrap_or(last_start);
        Some(Instant(*end))
    }

    pub fn range(&self) -> Option<Range<Instant>> {
        if let (Some(start), Some(end)) = (self.start(), self.end()) {
            Some(start..end)
        } else {
            None
        }
    }

    pub fn finish(&mut self) -> EventStore<D::FilledStoreType> {
        EventStore {
            starts: self.starts.finish(),
            ends: self.ends.as_mut().map(|ends| ends.finish()),
            data_store: self.data_store.finish(),
        }
    }
}

impl<'a, D: EventStoreDataAccessor<'a>> EventStore<D> {
    pub fn is_empty(&self) -> bool {
        self.starts.is_empty()
    }

    /// Returns the number of intervals in this interval list.
    pub fn len(&self) -> usize {
        self.starts.len()
    }

    pub fn start(&self) -> Option<Instant> {
        self.starts.typed_data::<i64>().first().map(|s| Instant(*s))
    }

    pub fn end(&self) -> Option<Instant> {
        let last_start = self.starts.typed_data::<i64>().last()?;
        let end = self
            .ends
            .as_ref()
            .map(|ends| ends.typed_data::<i64>().last())
            .flatten()
            .unwrap_or(last_start);
        Some(Instant(*end))
    }

    pub fn range(&self) -> Option<Range<Instant>> {
        if let (Some(start), Some(end)) = (self.start(), self.end()) {
            Some(start..end)
        } else {
            None
        }
    }

    fn iter_idx_range(&self, range: impl RangeBounds<Instant>) -> Option<RangeInclusive<usize>> {
        let full_range = self.range()?;
        let range = range_bounds_to_range(range, &full_range);
        // println!("{range:?}");
        let start_idx = self
            .starts
            .typed_data::<i64>()
            .binary_search_by(|start| start.cmp(&range.start.0));
        // println!("start: {start_idx:?}");
        let start_idx = if range.start < full_range.start {
            None
        } else {
            match start_idx {
                Ok(i) => {
                    // range.start landed exactly at the start point of the interval at index i
                    Some(i /* - overlap_limit */)
                }
                Err(i) => {
                    // range.start is larger than the start point of the interval at index i - 1
                    let i = i.saturating_sub(1 /* + overlap_limit */);
                    let end = self
                        .ends
                        .as_ref()
                        .map(|ends| ends.typed_data::<i64>()[i])
                        .unwrap_or(self.starts.typed_data::<i64>()[i]);
                    if end > range.start.0 {
                        Some(i)
                    } else {
                        Some(i + 1)
                    }
                }
            }
        };
        let end_idx = if range.end < full_range.start {
            None
        } else {
            let end_idx = self
                .starts
                .typed_data::<i64>()
                .binary_search_by(|start| start.cmp(&range.end.0));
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
            Some(end_idx)
        };
        // println!("{:?} {:?}", start_idx, end_idx);
        match (start_idx, end_idx) {
            (Some(start_idx), Some(end_idx)) => Some(start_idx..=end_idx),
            (None, Some(end_idx)) => Some(0..=end_idx),
            _ => None,
        }
    }

    pub fn iter(&self, range: impl RangeBounds<Instant>) -> EventStoreIter<'_, D> {
        if self.is_empty() {
            return EventStoreIter {
                starts: &[],
                ends: None,
                data_store: &self.data_store,
                next_idx: 0,
                len: 0,
            };
        }
        let Some(idx_range) = self.iter_idx_range(range) else {
            return EventStoreIter {
                starts: &[],
                ends: None,
                data_store: &self.data_store,
                next_idx: 0,
                len: 0,
            };
        };
        let starts = &self.starts.typed_data::<i64>()[idx_range.clone()];
        let ends = self
            .ends
            .as_ref()
            .map(|ends| &ends.typed_data::<i64>()[idx_range]);
        EventStoreIter {
            starts,
            ends,
            next_idx: 0,
            len: starts.len(),
            data_store: &self.data_store,
        }
    }
}

// impl<'a> IntervalListIter<'a> {
//     pub fn empty() -> Self {
//         IntervalListIter {
//             starts: &[],
//             ends: None,
//             next_idx: 0,
//             len: 0,
//         }
//     }
// }

impl<'a, D: EventStoreDataAccessor<'a>> Iterator for EventStoreIter<'a, D> {
    type Item = (Range<Instant>, D::Type);

    fn next(&mut self) -> Option<Self::Item> {
        if self.next_idx < self.len {
            let start = self.starts[self.next_idx];
            let end = self.ends.map(|ends| ends[self.next_idx]).unwrap_or(start);
            let value = self.data_store.get(self.next_idx).unwrap();
            self.next_idx += 1;
            Some((Instant(start)..Instant(end), value))
        } else {
            None
        }
    }
}

impl<D> Debug for EventStoreBuilder<D> {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "[")?;
        let len = self.starts.len();
        for (idx, start) in self.starts.as_slice().iter().enumerate() {
            // let value = self.data_store.get(idx).unwrap().clone();
            if let Some(end) = self.ends.as_ref().map(|ends| ends.as_slice()[idx]) {
                write!(f, "{start}..{end}")?;
            } else {
                write!(f, "{start}")?;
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
    use crate::time::Instant;

    use super::*;

    #[test]
    fn sanity_check() {
        let mut list =
            EventStoreBuilder::new(EventStorePrimitiveDataBuilder::<u8>::with_capacity(64));
        list.append(Instant(0)..Instant(10), 1);
        list.append(Instant(10)..Instant(20), 2);

        assert_eq!(list.range(), Some(Instant(0)..Instant(20)));
        assert_eq!(list.last(), Some(Instant(10)..Instant(20)));
    }
    //
    // #[test]
    // fn iterator_open_range() {
    //     let list: IntervalListBuilder = IntervalListBuilder::new();
    //     let mut iter = list.iter(..);
    //     assert!(iter.next().is_none());
    //
    //     let mut list = IntervalListBuilder::new();
    //     list.append(Instant(0)..Instant(10));
    //     let mut iter = list.iter(..);
    //     assert_eq!(iter.next(), Some(Instant(0)..Instant(10)));
    //     assert!(iter.next().is_none());
    //
    //     let mut list = IntervalListBuilder::new();
    //     list.append(Instant(0)..Instant(10));
    //     list.append(Instant(10)..Instant(20));
    //     let mut iter = list.iter(..);
    //     assert_eq!(iter.next(), Some(Instant(0)..Instant(10)));
    //     assert_eq!(iter.next(), Some(Instant(10)..Instant(20)));
    //     assert!(iter.next().is_none());
    //
    //     let mut list = IntervalListBuilder::new();
    //     list.append(Instant(0)..Instant(10));
    //     list.append(Instant(10)..Instant(20));
    //     list.append(Instant(20)..Instant(30));
    //     let mut iter = list.iter(..);
    //     assert_eq!(iter.next(), Some(Instant(0)..Instant(10)));
    //     assert_eq!(iter.next(), Some(Instant(10)..Instant(20)));
    //     assert_eq!(iter.next(), Some(Instant(20)..Instant(30)));
    //     assert!(iter.next().is_none());
    // }

    #[test]
    fn iterator_bigger_range() {
        let mut list =
            EventStoreBuilder::new(EventStorePrimitiveDataBuilder::<u8>::with_capacity(64));
        list.append(Instant(0)..Instant(10), 1);
        list.append(Instant(10)..Instant(20), 2);
        list.append(Instant(30)..Instant(40), 3);
        let mut iter = list.iter(Instant(-10)..Instant(50));
        assert_eq!(iter.next(), Some((Instant(0)..Instant(10), 1)));
        assert_eq!(iter.next(), Some((Instant(10)..Instant(20), 2)));
        assert_eq!(iter.next(), Some((Instant(30)..Instant(40), 3)));
        assert!(iter.next().is_none());
    }

    #[test]
    fn byte_arrays() {
        let mut list = EventStoreBuilder::new(EventStoreByteArrayDataBuilder::new(8, 64));
        list.append(Instant(0)..Instant(10), &[1, 2, 3]);
        list.append(Instant(10)..Instant(20), &[4, 5]);
        list.append(Instant(30)..Instant(40), &[6, 7, 8, 9]);
        let mut iter = list.iter(Instant(-10)..Instant(50));
        assert_eq!(iter.next(), Some((Instant(0)..Instant(10), &[1, 2, 3][..])));
        assert_eq!(iter.next(), Some((Instant(10)..Instant(20), &[4, 5][..])));
        assert_eq!(
            iter.next(),
            Some((Instant(30)..Instant(40), &[6, 7, 8, 9][..]))
        );
        assert!(iter.next().is_none());
    }

    //
    // #[test]
    // fn iterator_mixed() {
    //     let mut list = IntervalListBuilder::new();
    //     list.append(Instant(0)..Instant(10));
    //     list.append(Instant(10)..Instant(20));
    //     list.append(Instant(30)..Instant(40));
    //
    //     let mut iter = list.iter(Instant(0)..Instant(5));
    //     assert_eq!(iter.next(), Some(Instant(0)..Instant(10)));
    //     assert!(iter.next().is_none());
    //
    //     let mut iter = list.iter(Instant(0)..Instant(10));
    //     assert_eq!(iter.next(), Some(Instant(0)..Instant(10)));
    //     assert!(iter.next().is_none());
    //
    //     let mut iter = list.iter(Instant(5)..Instant(15));
    //     assert_eq!(iter.next(), Some(Instant(0)..Instant(10)));
    //     assert_eq!(iter.next(), Some(Instant(10)..Instant(20)));
    //     assert!(iter.next().is_none());
    //
    //     let mut iter = list.iter(Instant(25)..Instant(50));
    //     assert_eq!(iter.next(), Some(Instant(30)..Instant(40)));
    //     assert!(iter.next().is_none());
    //
    //     let mut iter = list.iter(Instant(25)..=Instant(30));
    //     assert_eq!(iter.next(), Some(Instant(30)..Instant(40)));
    //     assert!(iter.next().is_none());
    //
    //     let mut iter = list.iter(Instant(31)..Instant(39));
    //     assert_eq!(iter.next(), Some(Instant(30)..Instant(40)));
    //     assert!(iter.next().is_none());
    // }
    //
    // #[test]
    // fn range_bounds() {
    //     let mut list = IntervalListBuilder::new();
    //     list.append(Instant(0)..Instant(10));
    //     list.append(Instant(10)..Instant(20));
    //     list.append(Instant(30)..Instant(40));
    //
    //     let mut iter = list.iter(..);
    //     assert_eq!(iter.next(), Some(Instant(0)..Instant(10)));
    //     assert_eq!(iter.next(), Some(Instant(10)..Instant(20)));
    //     assert_eq!(iter.next(), Some(Instant(30)..Instant(40)));
    //     assert!(iter.next().is_none());
    // }
    //
    // #[test]
    // fn delta() {
    //     let mut list = IntervalListBuilder::new();
    //     list.append(Instant(0)..Instant(0));
    //     list.append(Instant(10)..Instant(10));
    //     list.append(Instant(20)..Instant(20));
    //
    //     let mut iter = list.iter(Instant(-10)..Instant(-1));
    //     assert!(iter.next().is_none());
    //
    //     let mut iter = list.iter(Instant(-10)..=Instant(0));
    //     assert_eq!(iter.next(), Some(Instant(0)..Instant(0)));
    //     assert!(iter.next().is_none());
    //
    //     let mut iter = list.iter(Instant(0)..Instant(10));
    //     assert_eq!(iter.next(), Some(Instant(0)..Instant(0)));
    //     assert!(iter.next().is_none());
    //
    //     let mut iter = list.iter(Instant(5)..Instant(15));
    //     assert_eq!(iter.next(), Some(Instant(10)..Instant(10)));
    //     assert!(iter.next().is_none());
    //
    //     let mut iter = list.iter(Instant(21)..);
    //     assert!(iter.next().is_none());
    // }
}
