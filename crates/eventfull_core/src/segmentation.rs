use crate::track::{EntryKey, TrackInner, TrackIter, TrackPiece};
use crate::{Duration, Instant};
use std::ops::RangeInclusive;

/// Iterator that yields groups of events if more than one event fits inside the time_window.
/// Additionally, events flags are logically ORed together, to get insight into what a group might
/// contain.
///
/// Iterator yields one of the two:
/// * Group(range, N, flags) - indicating that there are N events in the given range;
/// * Single(range, flags) - individual event that falls outside the requested segmentation window.
pub struct SegmentedTrackIter<'a> {
    pub(crate) main_track: &'a TrackInner,
    // pub(crate) segmented_tracks: &'a [(Duration, TrackInner)],
    // pub(crate) current_segmentation_level: Option<usize>,
    // pub(crate) iters: Vec<(bool, TrackIter<'a>)>,
    pub(crate) main_iter: Option<TrackIter<'a>>,
    pub(crate) segmented_iter: Option<TrackIter<'a>>,
    pub(crate) requested_window: Duration,
    pub(crate) level_window: Option<Duration>,
    pub(crate) lookahead: Option<Segment>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Segment {
    Group {
        range: RangeInclusive<Instant>,
        count: u32,
        flags: u32,
    },
    Single {
        range: RangeInclusive<Instant>,
        key: EntryKey,
        flags: u32,
    },
}

impl<'a> SegmentedTrackIter<'a> {
    /// Returns current segmentation level window size being used for this iterator.
    /// If main track is used, None is returned.
    pub fn level_window(&self) -> Option<Duration> {
        self.level_window
    }

    fn next_impl(&mut self) -> Option<Segment> {
        if let Some(main_iter) = &mut self.main_iter {
            if let Some((range, key, _, flags)) = main_iter.next() {
                return Some(Segment::Single { range, key, flags });
            } else {
                self.main_iter = None;
            }
        }
        if let Some(segmented_iter) = &mut self.segmented_iter {
            if let Some((range, _, state, flags)) = segmented_iter.next() {
                let state = u32::from_be_bytes(state.try_into().expect("internal error"));
                return if state == STATE_BYPASS {
                    self.main_iter = Some(self.main_track.iter(range));
                    self.next_impl()
                } else {
                    Some(Segment::Group {
                        range,
                        count: state + 1,
                        flags,
                    })
                };
            } else {
                self.segmented_iter = None
            }
        }
        None
    }

    fn merge_if_too_small(&mut self, mut segment: Segment) -> Option<Segment> {
        if segment.width() >= self.requested_window.0 {
            Some(segment)
        } else {
            while segment.width() < self.requested_window.0 {
                match self.next_impl() {
                    Some(next_segment) => {
                        let would_be_segment = segment.merge(&next_segment);
                        if would_be_segment.width() >= self.requested_window.0 {
                            self.lookahead = Some(next_segment);
                            break;
                        }
                        segment = would_be_segment;
                    }
                    None => break,
                }
            }
            Some(segment)
        }
    }
}

impl<'a> Iterator for SegmentedTrackIter<'a> {
    type Item = Segment;

    fn next(&mut self) -> Option<Self::Item> {
        // self.next_impl()
        match self.lookahead.take() {
            Some(segment) => self.merge_if_too_small(segment),
            None => {
                let segment = self.next_impl()?;
                self.merge_if_too_small(segment.clone())
            }
        }
    }
}

const STATE_BYPASS: u32 = 0;

pub(crate) fn segment_track(
    range: RangeInclusive<Instant>,
    set_flags: u32,
    segmented: &mut [(Duration, TrackInner)],
) -> usize {
    let mut added_bytes = 0;

    for (level, segmented_track) in segmented {
        if segmented_track.is_empty() {
            let state = STATE_BYPASS;
            segmented_track.insert(range.clone(), &state.to_be_bytes(), set_flags);
            added_bytes += 4 + 16;
        } else {
            let mut start_new_group = false;
            segmented_track.modify_last(|group_range, value, flags| {
                let mut state = u32::from_be_bytes(value.try_into().expect("internal error"));
                if range.end().0 - group_range.start().0 <= level.0 as i64 {
                    // grow group
                    state += 1;
                    *flags |= set_flags;
                    value.copy_from_slice(&state.to_be_bytes());
                    Some(*range.end())
                } else {
                    if state == STATE_BYPASS {
                        if range.start().0 - group_range.end().0 <= level.0 as i64 {
                            // stop bypass and start a group
                            start_new_group = true;
                            None
                        } else {
                            // grow bypass
                            Some(*range.end())
                        }
                    } else {
                        start_new_group = true;
                        None
                    }
                }
            });
            if start_new_group {
                let v = STATE_BYPASS;
                segmented_track.insert(range.clone(), &v.to_be_bytes(), set_flags);
                added_bytes += 4 + 16;
            }
        }
    }
    added_bytes
}

pub(crate) fn force_new_segmented_piece(
    range: RangeInclusive<Instant>,
    set_flags: u32,
    segmented: &mut [(Duration, TrackInner)],
) {
    for (_, segmented_track) in segmented {
        if let Some((last_piece, _key)) = segmented_track.pieces.last_mut() {
            match last_piece {
                TrackPiece::NonPeriodicVariableSize {
                    starts, ends, data, ..
                }
                | TrackPiece::NonPeriodicFixedSize {
                    starts, ends, data, ..
                } => {
                    starts.shrink_to_fit();
                    if let Some(ends) = ends {
                        ends.shrink_to_fit();
                    }
                    data.shrink_to_fit();
                    if let TrackPiece::NonPeriodicVariableSize {
                        data_offsets: data_size,
                        ..
                    } = last_piece
                    {
                        data_size.shrink_to_fit();
                    }
                }
            }
        };
        let state = STATE_BYPASS;
        segmented_track.insert_new_piece(
            range.clone(),
            &state.to_be_bytes(),
            set_flags,
            segmented_track.pieces.len(),
        );
    }
}

impl Segment {
    pub fn range(&self) -> RangeInclusive<Instant> {
        match self {
            Segment::Group { range, .. } => range.clone(),
            Segment::Single { range, .. } => range.clone(),
        }
    }

    fn merge(&self, other: &Segment) -> Segment {
        let new_range = *self.range().start()..=*other.range().end();
        let (prev_count, prev_flags) = match self {
            Segment::Group { count, flags, .. } => (*count, *flags),
            Segment::Single { flags, .. } => (1, *flags),
        };
        match other {
            Segment::Group { count, flags, .. } => Segment::Group {
                count: prev_count + *count,
                range: new_range,
                flags: prev_flags | *flags,
            },
            Segment::Single { flags, .. } => Segment::Group {
                count: prev_count + 1,
                range: new_range,
                flags: prev_flags | *flags,
            },
        }
    }

    pub fn flags(&self) -> u32 {
        match self {
            Segment::Group { flags, .. } | Segment::Single { flags, .. } => *flags,
        }
    }

    fn width(&self) -> u64 {
        (self.range().end().0 - self.range().start().0) as u64
    }

    #[cfg(test)]
    fn group(range: RangeInclusive<i64>, count: u32, flags: u32) -> Self {
        Segment::Group {
            range: Instant(*range.start())..=Instant(*range.end()),
            count,
            flags,
        }
    }

    #[cfg(test)]
    fn single(range: RangeInclusive<i64>, key: EntryKey, flags: u32) -> Self {
        Segment::Single {
            range: Instant(*range.start())..=Instant(*range.end()),
            key,
            flags,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::segmentation::Segment;
    use crate::track::ek;
    use crate::{Duration, Instant, Track, TrackId, Ty};

    /// Check that events get grouped and that flags are logically ORed within a group
    #[test]
    fn varying_density() {
        let mut track = Track::new(TrackId("test".into()), Ty::Unit, 1024, 0);
        track.enable_segmentation([Duration(10)]);
        for (instant, flags) in [
            (0, 0b1),
            (1, 0b10),
            (2, 0b1),
            (3, 0),
            (4, 0b1000),
            (30, 0),
            (31, 0b1),
            (33, 0b1000),
            (35, 0),
            (37, 0),
            (50, 0),
            (61, 0b1),
            (100, 0b1),
            (120, 0b10),
            (121, 0b100),
            (122, 0b1000),
            (123, 0),
            (124, 0b10000),
            (125, 0b1000000),
        ] {
            track.insert(Instant::delta(instant), &[], flags);
        }
        let mut iter = track.segmented_iter(Duration(10), ..);
        assert!(iter.main_iter.is_none());
        assert!(iter.segmented_iter.is_some());
        assert_eq!(iter.next(), Some(Segment::group(0..=4, 5, 0b1011)));
        assert_eq!(iter.next(), Some(Segment::group(30..=37, 5, 0b1001)));
        assert_eq!(iter.next(), Some(Segment::single(50..=50, ek(0, 10), 0)));
        assert!(iter.main_iter.is_some());
        assert_eq!(iter.next(), Some(Segment::single(61..=61, ek(0, 11), 0b1)));
        assert_eq!(
            iter.next(),
            Some(Segment::single(100..=100, ek(0, 12), 0b1))
        );

        // This event should technically be in the next group, but it's not that important,
        // because segmented iter is used as a rendering optimization, and it saves some compute time.
        // assert_eq!(iter.next(), Some(Segment::single(120..=120)));
        // assert_eq!(iter.next(), Some(Segment::group(121..=125, 5)));

        // Above is fixed because of additional merging in iterator impl, in the data structures 120 event is separate
        assert_eq!(iter.next(), Some(Segment::group(120..=125, 6, 0b1011110)));
        assert_eq!(iter.next(), None);
    }

    /// Check that when window is smaller than gaps between events, main track iterator is used underneath
    #[test]
    fn full_bypass() {
        let mut track = Track::new(TrackId("test".into()), Ty::Unit, 1024, 0);
        track.enable_segmentation([Duration(10)]);
        for (instant, flags) in [(10, 0b101), (30, 0b1000), (50, 0b1), (70, 0b11), (90, 0b0)] {
            track.insert(Instant::delta(instant), &[], flags);
        }
        let mut iter = track.segmented_iter(Duration(5), ..);
        assert!(iter.main_iter.is_some());
        assert!(iter.segmented_iter.is_none());
        assert_eq!(iter.next(), Some(Segment::single(10..=10, ek(0, 0), 0b101)));
        assert_eq!(
            iter.next(),
            Some(Segment::single(30..=30, ek(0, 1), 0b1000))
        );
        assert_eq!(iter.next(), Some(Segment::single(50..=50, ek(0, 2), 0b1)));
        assert_eq!(iter.next(), Some(Segment::single(70..=70, ek(0, 3), 0b11)));
        assert_eq!(iter.next(), Some(Segment::single(90..=90, ek(0, 4), 0)));
        assert!(iter.next().is_none());
    }

    /// Check that when requested window is larger than enabled segmentation levels, events are still grouped while iterating
    #[test]
    fn group_while_iterating() {
        let mut track = Track::new(TrackId("test".into()), Ty::Unit, 1024, 0);
        track.enable_segmentation([Duration(10)]);
        for (instant, flags) in [
            (1, 0),
            (2, 0),
            (3, 0b1),
            (4, 0b10),
            (10, 0),
            (11, 0b100),
            (12, 0),
            (13, 0),
            (20, 0b1),
            (21, 0),
            (22, 0),
            (23, 0b1000),
        ] {
            track.insert(Instant::range(instant..=instant), &[], flags);
        }
        let mut iter = track.segmented_iter(Duration(100), ..);
        assert_eq!(iter.next(), Some(Segment::group(1..=23, 12, 0b1111)));
        assert!(iter.next().is_none());
    }
}
