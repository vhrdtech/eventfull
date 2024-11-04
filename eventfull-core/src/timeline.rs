use std::collections::HashMap;
use std::ops::{Range, RangeBounds};
use std::sync::Arc;

use tokio::sync::RwLock;

use crate::event::{EventKind, EventRef, TrackId};
use crate::event_store::{
    EventStore, EventStoreBuilder, EventStoreByteArrayData, EventStoreByteArrayDataBuilder,
    EventStoreDataBuilder, EventStoreIter,
};
use crate::time::Instant;
use crate::util::range_bounds_to_range;

// use crate::segmentation::SegmentedTrackIter;

/// Timeline is a collection of tracks, where each track represents a time series of events.
#[derive(Clone)]
pub struct Timeline {
    stable_order: Vec<TrackId>,
    tracks: HashMap<TrackId, Arc<RwLock<Track>>>,
}

impl Timeline {
    pub fn new() -> Self {
        Timeline {
            stable_order: vec![],
            tracks: Default::default(),
        }
    }

    pub fn push_track(&mut self, track: Track) {
        self.stable_order.push(track.track_id.clone());
        self.tracks
            .insert(track.track_id.clone(), Arc::new(RwLock::new(track)));
    }

    pub fn get(&self, track_id: TrackId) -> Option<Arc<RwLock<Track>>> {
        self.tracks.get(&track_id).map(|t| t.clone())
    }

    pub fn tracks(&self) -> impl Iterator<Item = TrackId> + '_ {
        self.stable_order.iter().cloned()
    }
}

/// Track is a collection of events stored as a sorted list of smaller [pieces](TrackPiece).
///
/// Potentially a Bloom filter associated with each piece could be used to quickly filter out pieces,
/// that might contain an event of interest.
pub struct Track {
    /// Same TrackId as in Timeline tracks HashMap, kept here as well for convenience.
    track_id: TrackId,
    // Mapping from time spans [t1, t2) to TrackPiece holding that span data.
    // index: IntervalListBuilder<IntervalListPrimitiveData<usize>>,
    /// Track pieces in sorted order.
    pieces: Vec<TrackPiece>,
    /// Maximum amount of events per TrackPiece.
    /// New TrackPiece will be created when reached.
    /// If None, only data size will be used to determine when to create new TrackPiece.
    max_events_per_piece: Option<usize>,
    /// How many bytes to reserve for each TrackPiece data.
    /// New TrackPiece will be created when reached.
    data_reserve_bytes: usize, // TODO: self-adjusting prediction based on previous TrackPieces?
    _ty: EventKind,
    // start: Instant,
    // end: Instant,
    // bloom filter for each piece?
}

/// Iterator yielding (`Range<Instant>`, [Event]) for a subset of the Track intersecting with a query.
pub struct TrackIter<'a> {
    range: Range<Instant>,
    pieces: &'a [TrackPiece],
    current_piece_idx: Option<usize>,
    current_piece_iter: EventStoreIterAny<'a>,
}

impl<'a> TrackIter<'a> {
    pub fn empty() -> Self {
        TrackIter {
            range: Instant(0)..Instant(0),
            pieces: &[],
            current_piece_idx: None,
            current_piece_iter: EventStoreIterAny::Empty,
        }
    }
}

enum EventStoreIterAny<'a> {
    Empty,
    ByteArrayBuilder(EventStoreIter<'a, EventStoreByteArrayDataBuilder>),
    ByteArray(EventStoreIter<'a, EventStoreByteArrayData>),
}

/// Track piece keeps a bunch of [Event's](Event) each associated with a point or span in time, sorted by it.
///
/// Under the hood two types of event lists are kept - non-periodic where each individual event is
/// stored separately. And periodic, which only stores a start of a run of events.
///
/// TODO: Implement non-periodic to periodic optimisation, finding subsets of events that fit a certain sample time.
/// TODO: Implement periodic event support, so that outside interface stays the same.
// #[derive(Debug)]
pub enum TrackPiece {
    // NonPeriodicGrowingUnit,
    // NonPeriodicGrowingBit,
    NonPeriodicGrowingByteArray {
        store_builder: EventStoreBuilder<EventStoreByteArrayDataBuilder>,
    },
    NonPeriodicFilledByteArray {
        store: EventStore<EventStoreByteArrayData>,
    },
    // PeriodicGrowingF32,
    // PeriodicGrowingBit,
    // PeriodicGrowing {
    //     start: Instant,
    //     period: Duration,
    //     data: MutableBuffer,
    // },
    // PeriodicFilled {
    //     batch: RecordBatch
    // },
}

impl Track {
    pub fn new(track_id: TrackId, ty: EventKind) -> Self {
        Track {
            track_id,
            _ty: ty,
            pieces: vec![],
            max_events_per_piece: None,
            data_reserve_bytes: 4 * 1024 * 1024,
        }
    }

    pub fn range(&self) -> Option<Range<Instant>> {
        if let (Some(start), Some(end)) = (self.pieces.first(), self.pieces.last()) {
            // assuming that last piece is not empty
            if let (Some(start), Some(end)) = (start.start(), end.end()) {
                Some(start..end)
            } else {
                None
            }
        } else {
            None
        }
    }

    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    // pub fn push_non_periodic(&mut self, range: Range<Instant>, event: EventRef<'_>) {
    //     let Some(timeline_range) = self.index.range() else {
    //         // empty Timeline
    //         self.insert_track_pieces(events);
    //         return;
    //     };
    //     if range.start >= timeline_range.end {
    //         // get latest interval
    //         let (_, latest_piece_idx) = self.index.last().expect("");
    //         let latest_piece_idx = *latest_piece_idx;
    //         let latest_piece = self.pieces.get_mut(latest_piece_idx).expect("");
    //     }
    // }

    /// Append one Event.
    /// TODO: Error on middle insert.
    /// TODO: Handle push front as well.
    pub fn append_non_periodic(&mut self, range: &Range<Instant>, event: EventRef<'_>) {
        let Some(timeline_range) = self.range() else {
            // empty Timeline
            self.pieces.push(self.create_piece(range.clone(), event));
            return;
        };
        if range.start >= timeline_range.end {
            let latest_piece = self.pieces.last_mut().expect("");
            if let TrackPiece::NonPeriodicGrowingByteArray {
                store_builder: intervals_builder,
            } = latest_piece
            {
                let bytes_left = intervals_builder.data_store().capacity()
                    - intervals_builder.data_store().len();
                if event.size_bytes() <= bytes_left {
                    match event {
                        EventRef::BytesStream(bytes) => {
                            intervals_builder.append(range.clone(), bytes);
                        }
                        _ => unimplemented!(),
                    }
                } else {
                    *latest_piece = TrackPiece::NonPeriodicFilledByteArray {
                        store: intervals_builder.finish(),
                    };
                    self.pieces.push(self.create_piece(range.clone(), event));
                }
            }
        } else {
            // TODO: Push in front or in between pieces, but not in the middle of existing pieces (erroneous use).
        }
    }

    fn create_piece(&self, range: Range<Instant>, event: EventRef<'_>) -> TrackPiece {
        let item_capacity = self.max_events_per_piece.unwrap_or(1024);
        let mut store_builder = EventStoreBuilder::new(EventStoreByteArrayDataBuilder::new(
            item_capacity,
            self.data_reserve_bytes,
        ));
        if let EventRef::BytesStream(bytes) = event {
            store_builder.append(range.clone(), bytes);
        }
        TrackPiece::NonPeriodicGrowingByteArray { store_builder }
    }

    /// TODO: Error out when len(ranges) != len(data).
    /// TODO: timestamps: Either<ranges, start>, data, rename to push and handle both?
    // append_non_periodic_run
    // append_periodic_run
    // pub fn append_non_periodic(&mut self, range: &Range<Instant>, event: EventRef<'_>) {
    //     let (events_start_at, events_end_at) =
    //         if let (Some(first), Some(last)) = (ranges.first(), ranges.last()) {
    //             (first.start, last.end)
    //         } else {
    //             // empty input
    //             return;
    //         };
    //     let Some(timeline_range) = self.range() else {
    //         // empty Timeline
    //         self.insert_track_pieces(ranges, values);
    //         return;
    //     };
    //     if events_start_at >= timeline_range.end {
    //         let latest_piece = self.pieces.last_mut().expect("");
    //
    //         // determine how many events will fit in the latest piece, if any
    //         let mut will_fit_in_piece = ranges.len();
    //         match &latest_piece.main {
    //             TrackPiece::NonPeriodicGrowingByteArray {
    //                 store_builder: intervals_builder
    //             } => {
    //                 if let Some(max_intervals_per_piece) = self.max_events_per_piece {
    //                     if intervals_builder.len() + ranges.len() > max_intervals_per_piece {
    //                         will_fit_in_piece = max_intervals_per_piece - intervals_builder.len();
    //                     }
    //                 }
    //                 let bytes_left = intervals_builder.data_store().capacity() - intervals_builder.data_store().len();
    //                 let will_fit_based_on_data = Self::count_fit_values(bytes_left, values);
    //                 will_fit_in_piece = will_fit_in_piece.min(will_fit_based_on_data);
    //             }
    //             TrackPiece::NonPeriodicFilledByteArray { .. } => {
    //                 will_fit_in_piece = 0;
    //             }
    //         }
    //         if will_fit_in_piece == 0 {
    //             // Finish growing latest piece (if it's still in growing state).
    //             if let TrackPiece::NonPeriodicGrowingByteArray {
    //                 store_builder: intervals_builder
    //             } = &mut latest_piece.main
    //             {
    //                 latest_piece.main = TrackPiece::NonPeriodicFilledByteArray {
    //                     store: intervals_builder.finish(),
    //                 };
    //             }
    //             self.insert_track_pieces(ranges, values);
    //         } else {
    //             latest_piece.extend(
    //                 &ranges[..will_fit_in_piece],
    //                 &values[..will_fit_in_piece],
    //             );
    //             self.insert_track_pieces(&ranges[will_fit_in_piece..], &values[will_fit_in_piece..]);
    //         }
    //     } else {
    //         // TODO: Push in front or in between pieces, but not in the middle of existing pieces (erroneous use).
    //     }
    // }

    // fn count_fit_values(bytes_left: usize, values: &[EventRef<'_>]) -> usize {
    //     if let Some(first) = values.first() {
    //         if first.is_const_size() {
    //             bytes_left / first.size_bytes()
    //         } else {
    //             let mut will_fit = 0;
    //             let mut bytes_left = bytes_left;
    //             for v in values {
    //                 let size_bytes = v.size_bytes();
    //                 if bytes_left >= size_bytes {
    //                     bytes_left -= size_bytes;
    //                     will_fit += 1;
    //                 } else {
    //                     break;
    //                 }
    //             }
    //             will_fit
    //         }
    //     } else {
    //         0
    //     }
    // }

    // fn insert_track_pieces(&mut self, mut ranges: &[Range<Instant>], mut values: &[EventRef<'_>]) {
    //     // Create one or more pieces with remaining range-values.
    //     while ranges.len() > 0 {
    //         let mut will_fit_in_piece = Self::count_fit_values(self.data_reserve_bytes, values);
    //         if let Some(max_intervals_per_piece) = self.max_events_per_piece {
    //             will_fit_in_piece = max_intervals_per_piece.min(will_fit_in_piece);
    //         }
    //         // TODO: use a hint from previous pieces if max_intervals_per_piece is None
    //         let piece = TrackPiece::new_non_periodic(
    //             self.max_events_per_piece.unwrap_or(128),
    //             self.data_reserve_bytes,
    //             &ranges[..will_fit_in_piece],
    //             &values[..will_fit_in_piece]
    //         );
    //         self.pieces.push(TrackInner {
    //             main: piece,
    //             overflows: vec![],
    //         });
    //         ranges = &ranges[will_fit_in_piece..];
    //         values = &values[will_fit_in_piece..];
    //     }
    // }

    /// Get a (`Range<Instant>`, &[Event]) iterator over a subset of intervals that intersects with `range`.
    pub fn iter(&self, range: impl RangeBounds<Instant>) -> TrackIter<'_> {
        let Some(full_range) = self.range() else {
            return TrackIter::empty();
        };
        let range = range_bounds_to_range(range, &full_range);
        let Some((idx, piece)) = self
            .pieces
            .iter()
            .enumerate()
            .find(|(_, p)| p.range().unwrap().contains(&range.start))
        else {
            return TrackIter::empty();
        };
        TrackIter {
            range: range.clone(),
            pieces: &self.pieces,
            current_piece_idx: Some(idx),
            current_piece_iter: piece.iter(range),
        }
    }

    // /// Get a segmented representation of this Track, combining consecutive runs of events so that
    // /// no more than `len_window` of events are grouped together. Additionally, keep track of gaps
    // /// between groups of events, so that a gap of more than `time_window` would yield a new group.
    // pub fn segmented(
    //     &self,
    //     range: impl RangeBounds<Instant>,
    //     time_window: Duration,
    //     len_window: usize,
    // ) -> SegmentedTrackIter<'_> {
    //     let track_iter = self.iter(range);
    //     SegmentedTrackIter {
    //         track_iter,
    //         time_window,
    //         len_window,
    //         next_segment: None,
    //     }
    // }

    /// Returns the total number of events
    pub fn len(&self) -> u64 {
        let mut len = 0;
        for piece in &self.pieces {
            match piece {
                TrackPiece::NonPeriodicGrowingByteArray { store_builder } => {
                    len += store_builder.len() as u64;
                }
                TrackPiece::NonPeriodicFilledByteArray { store } => {
                    len += store.len() as u64;
                }
            }
        }
        len
    }

    /// Returns the total number of pieces this Track consists of.
    pub fn len_pieces(&self) -> usize {
        self.pieces.len()
    }
}

impl<'a> Iterator for TrackIter<'a> {
    type Item = (Range<Instant>, EventRef<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.current_piece_iter {
            EventStoreIterAny::Empty => return None,
            EventStoreIterAny::ByteArrayBuilder(iter) => {
                if let Some((range, bytes)) = iter.next() {
                    return Some((range, EventRef::BytesStream(bytes)));
                }
            }
            EventStoreIterAny::ByteArray(iter) => {
                if let Some((range, bytes)) = iter.next() {
                    return Some((range, EventRef::BytesStream(bytes)));
                }
            }
        }
        let Some(current_idx) = self.current_piece_idx else {
            self.current_piece_iter = EventStoreIterAny::Empty;
            return None;
        };
        if current_idx + 1 >= self.pieces.len() {
            self.current_piece_iter = EventStoreIterAny::Empty;
            return None;
        }
        let piece = &self.pieces[current_idx + 1];
        self.current_piece_idx = Some(current_idx + 1);
        self.current_piece_iter = piece.iter(self.range.clone());
        self.next()
    }
}

impl TrackPiece {
    pub fn start(&self) -> Option<Instant> {
        match self {
            TrackPiece::NonPeriodicGrowingByteArray { store_builder } => store_builder.start(),
            TrackPiece::NonPeriodicFilledByteArray { store } => store.start(),
        }
    }

    pub fn end(&self) -> Option<Instant> {
        match self {
            TrackPiece::NonPeriodicGrowingByteArray { store_builder } => store_builder.end(),
            TrackPiece::NonPeriodicFilledByteArray { store } => store.end(),
        }
    }

    pub fn range(&self) -> Option<Range<Instant>> {
        match self {
            TrackPiece::NonPeriodicGrowingByteArray { store_builder } => store_builder.range(),
            TrackPiece::NonPeriodicFilledByteArray { store } => store.range(),
        }
    }

    fn iter(&self, range: Range<Instant>) -> EventStoreIterAny<'_> {
        match self {
            TrackPiece::NonPeriodicGrowingByteArray { store_builder } => {
                EventStoreIterAny::ByteArrayBuilder(store_builder.iter(range))
            }
            TrackPiece::NonPeriodicFilledByteArray { store } => {
                EventStoreIterAny::ByteArray(store.iter(range))
            }
        }
    }

    // fn new_non_periodic(reserve_range_slots: usize, reserve_data_bytes: usize, ranges: &[Range<Instant>], values: &[EventRef<'_>]) -> Self {
    //     let mut timestamps = PrimitiveBuilder::with_capacity(reserve_range_slots);
    //     let mut data_lengths = Vec::with_capacity(reserve_range_slots);
    //     let mut data_values = MutableBuffer::with_capacity(reserve_data_bytes);
    //     timestamps.extend(ranges.iter().map(|r| ))
    //     TrackPiece::NonPeriodicGrowingByteArray {
    //         timestamps,
    //         data_lengths,
    //         data_values,
    //     }
    // }
    //
    // fn extend(&mut self, ) {
    //     match self {
    //         TrackPiece::NonPeriodicGrowingByteArray { .. } => {}
    //         TrackPiece::NonPeriodicFilledByteArray { .. } => {
    //
    //         }
    //     }
    // }
}

#[cfg(test)]
mod tests {
    use super::*;

    // #[test]
    // fn empty() {
    //     let mut track = Track::new(TrackId(0), EventTy::RawBytes);
    //     track.max_intervals_per_piece = 4;
    //     track.push_non_periodic(&[(Instant(0)..Instant(10), Event::no_data(EventId(0)))]);
    //     // println!("index: {:?}", track.index);
    //     // println!("pieces: {:?}", track.pieces);
    //     assert_eq!(
    //         track.index.iter(..).collect::<Vec<_>>(),
    //         &[(Instant(0)..Instant(10), &0)]
    //     );
    //     assert_eq!(track.pieces.len(), 1);
    //     assert_eq!(
    //         &track.pieces[0]
    //             .non_periodic
    //             .iter(..)
    //             .map(|(i, v)| (i, v.event_id))
    //             .collect::<Vec<_>>(),
    //         &[(Instant(0)..Instant(10), EventId(0))]
    //     );
    // }
    //
    #[test]
    fn one_by_one() {
        let mut track = Track::new(TrackId("a".into()), EventKind::BytesStream);
        track.append_non_periodic(&(Instant(0)..Instant(0)), EventRef::BytesStream(&[1, 2, 3]));
        track.append_non_periodic(&(Instant(1)..Instant(1)), EventRef::BytesStream(&[4, 5]));
        track.append_non_periodic(&(Instant(2)..Instant(2)), EventRef::BytesStream(&[6, 7, 8]));
        let mut iter = track.iter(..);
        // let mut iter = track.iter(Instant(0)..Instant(10));
        assert_eq!(
            iter.next(),
            Some((Instant(0)..Instant(0), EventRef::BytesStream(&[1, 2, 3])))
        );
        assert_eq!(
            iter.next(),
            Some((Instant(1)..Instant(1), EventRef::BytesStream(&[4, 5])))
        );
        assert_eq!(
            iter.next(),
            Some((Instant(2)..Instant(2), EventRef::BytesStream(&[6, 7, 8])))
        );
        assert!(iter.next().is_none());
    }

    #[test]
    fn finish_piece() {
        let mut track = Track::new(TrackId("a".into()), EventKind::BytesStream);
        track.data_reserve_bytes = 8;
        track.append_non_periodic(
            &(Instant(0)..Instant(0)),
            EventRef::BytesStream(&[1, 2, 3, 4, 5]),
        );
        track.append_non_periodic(&(Instant(1)..Instant(1)), EventRef::BytesStream(&[6, 7, 8]));
        assert_eq!(track.pieces.len(), 1);
        track.append_non_periodic(&(Instant(2)..Instant(2)), EventRef::BytesStream(&[9, 10]));
        assert_eq!(track.pieces.len(), 2);

        // let mut iter = track.iter(..);
        let mut iter = track.iter(Instant(0)..Instant(10));
        assert_eq!(
            iter.next(),
            Some((
                Instant(0)..Instant(0),
                EventRef::BytesStream(&[1, 2, 3, 4, 5])
            ))
        );
        assert_eq!(
            iter.next(),
            Some((Instant(1)..Instant(1), EventRef::BytesStream(&[6, 7, 8])))
        );
        assert_eq!(
            iter.next(),
            Some((Instant(2)..Instant(2), EventRef::BytesStream(&[9, 10])))
        );
        assert!(iter.next().is_none());
    }
    //
    // #[test]
    // fn over_max_from_empty() {
    //     let mut track = Track::new(TrackId(0), EventTy::RawBytes);
    //     track.max_intervals_per_piece = 4;
    //     track.push_non_periodic(&[
    //         (Instant(0)..Instant(10), Event::no_data(EventId(0))),
    //         (Instant(10)..Instant(20), Event::no_data(EventId(1))),
    //         (Instant(20)..Instant(30), Event::no_data(EventId(2))),
    //         (Instant(30)..Instant(40), Event::no_data(EventId(3))),
    //         (Instant(40)..Instant(50), Event::no_data(EventId(4))),
    //     ]);
    //     // println!("index: {:?}", track.index);
    //     // println!("pieces: {:?}", track.pieces);
    //     assert_eq!(
    //         track.index.iter(..).collect::<Vec<_>>(),
    //         &[
    //             (Instant(0)..Instant(40), &0),
    //             (Instant(40)..Instant(50), &1)
    //         ]
    //     );
    //     assert_eq!(track.pieces.len(), 2);
    //     assert_eq!(
    //         &track.pieces[0]
    //             .non_periodic
    //             .iter(..)
    //             .map(|(i, v)| (i, v.event_id))
    //             .collect::<Vec<_>>(),
    //         &[
    //             (Instant(0)..Instant(10), EventId(0)),
    //             (Instant(10)..Instant(20), EventId(1)),
    //             (Instant(20)..Instant(30), EventId(2)),
    //             (Instant(30)..Instant(40), EventId(3)),
    //         ]
    //     );
    //     assert_eq!(
    //         &track.pieces[1]
    //             .non_periodic
    //             .iter(..)
    //             .map(|(i, v)| (i, v.event_id))
    //             .collect::<Vec<_>>(),
    //         &[(Instant(40)..Instant(50), EventId(4)),]
    //     );
    // }
    //
    // #[test]
    // fn over_max() {
    //     let mut track = Track::new(TrackId(0), EventTy::RawBytes);
    //     track.max_intervals_per_piece = 4;
    //     track.push_non_periodic(&[
    //         (Instant(0)..Instant(10), Event::no_data(EventId(0))),
    //         (Instant(10)..Instant(20), Event::no_data(EventId(1))),
    //         (Instant(20)..Instant(30), Event::no_data(EventId(2))),
    //     ]);
    //     track.push_non_periodic(&[
    //         (Instant(30)..Instant(40), Event::no_data(EventId(3))),
    //         (Instant(40)..Instant(50), Event::no_data(EventId(4))),
    //     ]);
    //     // println!("index: {:?}", track.index);
    //     // println!("pieces: {:?}", track.pieces);
    //     assert_eq!(
    //         track.index.iter(..).collect::<Vec<_>>(),
    //         &[
    //             (Instant(0)..Instant(40), &0),
    //             (Instant(40)..Instant(50), &1)
    //         ]
    //     );
    //     assert_eq!(track.pieces.len(), 2);
    // }
    //
    // #[test]
    // fn over_max2() {
    //     let mut track = Track::new(TrackId(0), EventTy::RawBytes);
    //     track.max_intervals_per_piece = 4;
    //     track.push_non_periodic(&[
    //         (Instant(0)..Instant(10), Event::no_data(EventId(0))),
    //         (Instant(10)..Instant(20), Event::no_data(EventId(1))),
    //         (Instant(20)..Instant(30), Event::no_data(EventId(2))),
    //         (Instant(30)..Instant(40), Event::no_data(EventId(3))),
    //     ]);
    //     track.push_non_periodic(&[(Instant(40)..Instant(50), Event::no_data(EventId(4)))]);
    //     // println!("index: {:?}", track.index);
    //     // println!("pieces: {:?}", track.pieces);
    //     assert_eq!(
    //         track.index.iter(..).collect::<Vec<_>>(),
    //         &[
    //             (Instant(0)..Instant(40), &0),
    //             (Instant(40)..Instant(50), &1)
    //         ]
    //     );
    //     assert_eq!(track.pieces.len(), 2);
    // }
    //
    // #[test]
    // fn track_iter() {
    //     let mut track = Track::new(TrackId(0), EventTy::RawBytes);
    //     track.max_intervals_per_piece = 4;
    //     track.push_non_periodic(&[
    //         (Instant(0)..Instant(10), Event::no_data(EventId(0))),
    //         (Instant(10)..Instant(20), Event::no_data(EventId(1))),
    //         (Instant(20)..Instant(30), Event::no_data(EventId(2))),
    //     ]);
    //     track.push_non_periodic(&[
    //         (Instant(30)..Instant(40), Event::no_data(EventId(3))),
    //         (Instant(40)..Instant(50), Event::no_data(EventId(4))),
    //     ]);
    //     let mut iter = track.iter(..);
    //     assert_eq!(
    //         iter.next(),
    //         Some((Instant(0)..Instant(10), &Event::no_data(EventId(0))))
    //     );
    //     assert_eq!(
    //         iter.next(),
    //         Some((Instant(10)..Instant(20), &Event::no_data(EventId(1))))
    //     );
    //     assert_eq!(
    //         iter.next(),
    //         Some((Instant(20)..Instant(30), &Event::no_data(EventId(2))))
    //     );
    //     assert_eq!(
    //         iter.next(),
    //         Some((Instant(30)..Instant(40), &Event::no_data(EventId(3))))
    //     );
    //     assert_eq!(
    //         iter.next(),
    //         Some((Instant(40)..Instant(50), &Event::no_data(EventId(4))))
    //     );
    //     assert!(iter.next().is_none());
    // }
}
