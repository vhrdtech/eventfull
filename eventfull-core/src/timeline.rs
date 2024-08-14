use std::collections::HashMap;
use std::ops::{Range, RangeBounds};
use std::sync::Arc;

use tokio::sync::RwLock;

use crate::event::{Event, EventRun, EventTy, TrackId};
use crate::interval_list::{IntervalList, IntervalListIter, IntervalListValueIter};
use crate::time::Instant;
use crate::util::range_bounds_to_range;
use crate::{Duration, SegmentedTrackIter};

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
        self.stable_order.push(track.track_id);
        self.tracks
            .insert(track.track_id, Arc::new(RwLock::new(track)));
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
    // start: NanoSeconds,
    // end: NanoSeconds,
    track_id: TrackId,
    ty: EventTy,
    index: IntervalList<usize>,
    // bloom filter for each piece?
    pieces: Vec<TrackPiece>,
    max_intervals_per_piece: usize,
}

/// Iterator yielding (`Range<Instant>`, [Event]) for a subset of the Track intersecting with a query.
pub struct TrackIter<'a> {
    range: Range<Instant>,
    pieces_indices: IntervalListValueIter<'a, usize>,
    pieces: &'a [TrackPiece],
    current_piece_iter: Option<IntervalListIter<'a, Event>>,
}

/// Track piece keeps a bunch of [events](Event) each associated with a point or span in time, sorted by it.
///
/// Under the hood two types of event lists are kept - non-periodic where each individual event is
/// stored separately. And periodic, which only stores a start of a run of events.
///
/// TODO: Implement non-periodic to periodic optimisation, finding subsets of events that fit a certain sample time.
/// TODO: Implement periodic event support, so that outside interface stays the same.
#[derive(Debug)]
pub struct TrackPiece {
    // start: NanoSeconds,
    // end: NanoSeconds,
    non_periodic: IntervalList<Event>,
    periodic_event_count: u64,
    periodic: IntervalList<EventRun>,
    // non_periodic: HashMap<TrackId, IntervalMap<NanoSeconds, Event, u16>>,
    // periodic: HashMap<TrackId, IntervalMap<NanoSeconds, PeriodicEvent, u16>>,
}

impl Track {
    pub fn new(track_id: TrackId, ty: EventTy) -> Self {
        Track {
            track_id,
            ty,
            index: IntervalList::new(),
            pieces: vec![],
            max_intervals_per_piece: u16::MAX as usize,
        }
    }

    pub fn range(&self) -> Option<Range<Instant>> {
        self.index.range()
    }

    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    /// Push a batch of non-periodic Events, ranges must be sorted
    /// TODO: Only appending case is covered
    pub fn push_non_periodic(&mut self, events: &[(Range<Instant>, Event)]) {
        let (events_start_at, events_end_at) =
            if let (Some(first), Some(last)) = (events.first(), events.last()) {
                (first.0.start, last.0.end)
            } else {
                return;
            };
        if let Some(timeline_range) = self.index.range() {
            if events_start_at >= timeline_range.end {
                // get latest interval
                let (_, latest_piece_idx) = self.index.last().expect("");
                let latest_piece_idx = *latest_piece_idx;
                let latest_piece = self.pieces.get_mut(latest_piece_idx).expect("");

                let would_be_len = latest_piece.non_periodic.len() + events.len();
                if would_be_len > self.max_intervals_per_piece {
                    let mid = self.max_intervals_per_piece - latest_piece.non_periodic.len();
                    let (left_part, right_part) = events.split_at(mid);
                    // update latest piece if it's not full
                    if !left_part.is_empty() {
                        for (interval, event) in left_part {
                            latest_piece.non_periodic.insert(interval.clone(), *event);
                        }
                        let left_part_ends_at = left_part.last().expect("").0.end;
                        self.index.modify_last_end(left_part_ends_at);
                    }

                    // create new piece (-s) with remaining events
                    self.insert_track_pieces(right_part);
                } else {
                    // extend existing and update index range
                    for (interval, event) in events {
                        latest_piece.non_periodic.insert(interval.clone(), *event);
                    }
                    self.index.modify_last_end(events_end_at);
                }
            } else {
            }
        } else {
            // empty Timeline
            self.insert_track_pieces(events);
        }
    }

    fn insert_track_pieces(&mut self, events: &[(Range<Instant>, Event)]) {
        for chunk in events.chunks(self.max_intervals_per_piece) {
            let mut non_periodic = IntervalList::new();
            non_periodic.reserve(self.max_intervals_per_piece);
            for (i, v) in chunk {
                non_periodic.insert(i.clone(), *v);
            }
            let piece = TrackPiece {
                periodic_event_count: 0,
                non_periodic,
                periodic: IntervalList::new(),
            };
            self.pieces.push(piece);
            let piece_starts_at = chunk.first().expect("").0.start;
            let piece_ends_at = chunk.last().expect("").0.end;
            self.index
                .insert(piece_starts_at..piece_ends_at, self.pieces.len() - 1);
        }
    }

    /// Get a (`Range<Instant>`, &[Event]) iterator over a subset intervals that intersects with `range`.
    pub fn iter(&self, range: impl RangeBounds<Instant>) -> TrackIter<'_> {
        let full_range = self.range().unwrap_or(Instant(0)..Instant(0));
        let range = range_bounds_to_range(range, full_range);
        TrackIter {
            range: range.clone(),
            pieces_indices: self.index.values(range),
            pieces: &self.pieces,
            current_piece_iter: None,
        }
    }

    /// Get a segmented representation of this Track, combining consecutive runs of events so that
    /// no more than `len_window` of events are grouped together. Additionally, keep track of gaps
    /// between groups of events, so that a gap of more than `time_window` would yield a new group.
    pub fn segmented(
        &self,
        range: impl RangeBounds<Instant>,
        time_window: Duration,
        len_window: usize,
    ) -> SegmentedTrackIter<'_> {
        let track_iter = self.iter(range);
        SegmentedTrackIter {
            track_iter,
            time_window,
            len_window,
            next_segment: None,
        }
    }

    /// Returns the total number of events indexed as non-periodic in this Track.
    pub fn len_non_periodic_only(&self) -> u64 {
        let mut len = 0;
        for piece in &self.pieces {
            len += piece.non_periodic.len() as u64;
        }
        len
    }

    /// Returns the total number of events indexed as periodic in this Track.
    pub fn len_periodic_only(&self) -> u64 {
        let mut len = 0;
        for piece in &self.pieces {
            len += piece.periodic_event_count;
        }
        len
    }

    /// Returns the total number of pieces this Track consists of.
    pub fn len_pieces(&self) -> usize {
        self.pieces.len()
    }
}

impl<'a> Iterator for TrackIter<'a> {
    type Item = (Range<Instant>, &'a Event);

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(current_piece_iter) = &mut self.current_piece_iter {
            if let Some((range, event)) = current_piece_iter.next() {
                return Some((range, event));
            }
        }
        if let Some(next_piece_idx) = self.pieces_indices.next() {
            let mut next_piece_iter = self.pieces[*next_piece_idx]
                .non_periodic
                .iter(self.range.clone());
            let range_event = next_piece_iter.next();
            self.current_piece_iter = Some(next_piece_iter);
            range_event
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::event::EventId;

    use super::*;

    #[test]
    fn empty() {
        let mut track = Track::new(TrackId(0), EventTy::RawBytes);
        track.max_intervals_per_piece = 4;
        track.push_non_periodic(&[(Instant(0)..Instant(10), Event::no_data(EventId(0)))]);
        // println!("index: {:?}", track.index);
        // println!("pieces: {:?}", track.pieces);
        assert_eq!(
            track.index.iter(..).collect::<Vec<_>>(),
            &[(Instant(0)..Instant(10), &0)]
        );
        assert_eq!(track.pieces.len(), 1);
        assert_eq!(
            &track.pieces[0]
                .non_periodic
                .iter(..)
                .map(|(i, v)| (i, v.event_id))
                .collect::<Vec<_>>(),
            &[(Instant(0)..Instant(10), EventId(0))]
        );
    }

    #[test]
    fn one_by_one() {
        let mut track = Track::new(TrackId(0), EventTy::RawBytes);
        track.max_intervals_per_piece = 4;
        track.push_non_periodic(&[(Instant(0)..Instant(10), Event::no_data(EventId(0)))]);
        // println!("pieces: {:?}", track.pieces);
        track.push_non_periodic(&[(Instant(10)..Instant(20), Event::no_data(EventId(1)))]);
        track.push_non_periodic(&[(Instant(20)..Instant(30), Event::no_data(EventId(2)))]);
        track.push_non_periodic(&[(Instant(30)..Instant(40), Event::no_data(EventId(3)))]);
        track.push_non_periodic(&[(Instant(40)..Instant(50), Event::no_data(EventId(4)))]);
    }

    #[test]
    fn over_max_from_empty() {
        let mut track = Track::new(TrackId(0), EventTy::RawBytes);
        track.max_intervals_per_piece = 4;
        track.push_non_periodic(&[
            (Instant(0)..Instant(10), Event::no_data(EventId(0))),
            (Instant(10)..Instant(20), Event::no_data(EventId(1))),
            (Instant(20)..Instant(30), Event::no_data(EventId(2))),
            (Instant(30)..Instant(40), Event::no_data(EventId(3))),
            (Instant(40)..Instant(50), Event::no_data(EventId(4))),
        ]);
        // println!("index: {:?}", track.index);
        // println!("pieces: {:?}", track.pieces);
        assert_eq!(
            track.index.iter(..).collect::<Vec<_>>(),
            &[
                (Instant(0)..Instant(40), &0),
                (Instant(40)..Instant(50), &1)
            ]
        );
        assert_eq!(track.pieces.len(), 2);
        assert_eq!(
            &track.pieces[0]
                .non_periodic
                .iter(..)
                .map(|(i, v)| (i, v.event_id))
                .collect::<Vec<_>>(),
            &[
                (Instant(0)..Instant(10), EventId(0)),
                (Instant(10)..Instant(20), EventId(1)),
                (Instant(20)..Instant(30), EventId(2)),
                (Instant(30)..Instant(40), EventId(3)),
            ]
        );
        assert_eq!(
            &track.pieces[1]
                .non_periodic
                .iter(..)
                .map(|(i, v)| (i, v.event_id))
                .collect::<Vec<_>>(),
            &[(Instant(40)..Instant(50), EventId(4)),]
        );
    }

    #[test]
    fn over_max() {
        let mut track = Track::new(TrackId(0), EventTy::RawBytes);
        track.max_intervals_per_piece = 4;
        track.push_non_periodic(&[
            (Instant(0)..Instant(10), Event::no_data(EventId(0))),
            (Instant(10)..Instant(20), Event::no_data(EventId(1))),
            (Instant(20)..Instant(30), Event::no_data(EventId(2))),
        ]);
        track.push_non_periodic(&[
            (Instant(30)..Instant(40), Event::no_data(EventId(3))),
            (Instant(40)..Instant(50), Event::no_data(EventId(4))),
        ]);
        // println!("index: {:?}", track.index);
        // println!("pieces: {:?}", track.pieces);
        assert_eq!(
            track.index.iter(..).collect::<Vec<_>>(),
            &[
                (Instant(0)..Instant(40), &0),
                (Instant(40)..Instant(50), &1)
            ]
        );
        assert_eq!(track.pieces.len(), 2);
    }

    #[test]
    fn over_max2() {
        let mut track = Track::new(TrackId(0), EventTy::RawBytes);
        track.max_intervals_per_piece = 4;
        track.push_non_periodic(&[
            (Instant(0)..Instant(10), Event::no_data(EventId(0))),
            (Instant(10)..Instant(20), Event::no_data(EventId(1))),
            (Instant(20)..Instant(30), Event::no_data(EventId(2))),
            (Instant(30)..Instant(40), Event::no_data(EventId(3))),
        ]);
        track.push_non_periodic(&[(Instant(40)..Instant(50), Event::no_data(EventId(4)))]);
        // println!("index: {:?}", track.index);
        // println!("pieces: {:?}", track.pieces);
        assert_eq!(
            track.index.iter(..).collect::<Vec<_>>(),
            &[
                (Instant(0)..Instant(40), &0),
                (Instant(40)..Instant(50), &1)
            ]
        );
        assert_eq!(track.pieces.len(), 2);
    }

    #[test]
    fn track_iter() {
        let mut track = Track::new(TrackId(0), EventTy::RawBytes);
        track.max_intervals_per_piece = 4;
        track.push_non_periodic(&[
            (Instant(0)..Instant(10), Event::no_data(EventId(0))),
            (Instant(10)..Instant(20), Event::no_data(EventId(1))),
            (Instant(20)..Instant(30), Event::no_data(EventId(2))),
        ]);
        track.push_non_periodic(&[
            (Instant(30)..Instant(40), Event::no_data(EventId(3))),
            (Instant(40)..Instant(50), Event::no_data(EventId(4))),
        ]);
        let mut iter = track.iter(..);
        assert_eq!(
            iter.next(),
            Some((Instant(0)..Instant(10), &Event::no_data(EventId(0))))
        );
        assert_eq!(
            iter.next(),
            Some((Instant(10)..Instant(20), &Event::no_data(EventId(1))))
        );
        assert_eq!(
            iter.next(),
            Some((Instant(20)..Instant(30), &Event::no_data(EventId(2))))
        );
        assert_eq!(
            iter.next(),
            Some((Instant(30)..Instant(40), &Event::no_data(EventId(3))))
        );
        assert_eq!(
            iter.next(),
            Some((Instant(40)..Instant(50), &Event::no_data(EventId(4))))
        );
        assert!(iter.next().is_none());
    }
}
