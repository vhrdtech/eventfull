// Iterator that yields segments if more than one event fits inside the time_window or if more than
// len_window events are already grouped.
//
// For example: given events: `||||||| ||| |`, time window = 1 space and len window = 4.
// Output: `G(0..4), G(4..6), G(7..9), E(9)`.
// pub struct SegmentedTrackIter<'a> {
//     pub(crate) track_iter: TrackIter<'a>,
//     pub(crate) time_window: Duration,
//     pub(crate) len_window: usize,
//     pub(crate) next_segment: Option<(Range<Instant>, Segment<'a>)>,
// }
//
// #[derive(Copy, Clone)]
// pub enum Segment<'a> {
//     Single(&'a Event),
//     Group(usize),
// }
//
// impl<'a> Segment<'a> {
//     fn len(&self) -> usize {
//         match self {
//             Segment::Single(_) => 1,
//             Segment::Group(len) => *len,
//         }
//     }
//
//     fn increment(&mut self) {
//         *self = match self {
//             Segment::Single(_) => Segment::Group(2),
//             Segment::Group(len) => Segment::Group(*len + 1),
//         }
//     }
// }
//
// impl<'a> Iterator for SegmentedTrackIter<'a> {
//     type Item = (Range<Instant>, Segment<'a>);
//
//     fn next(&mut self) -> Option<Self::Item> {
//         let mut current_segment = self.next_segment.take();
//         while let Some((range, event)) = self.track_iter.next() {
//             match &mut current_segment {
//                 None => {
//                     current_segment = Some((range, Segment::Single(event)));
//                     continue;
//                 }
//                 Some((segment_range, segment)) => {
//                     if segment.len() >= self.len_window
//                         || range.start - segment_range.end > self.time_window
//                     {
//                         self.next_segment = Some((range, Segment::Single(event)));
//                         break;
//                     }
//                     segment.increment();
//                     segment_range.end = range.end;
//                 }
//             }
//         }
//         current_segment
//     }
// }

use crate::track::{TrackInner, TrackPiece};
use crate::{Duration, Instant};
use std::ops::RangeInclusive;

const STATE_BYPASS: u32 = 0;

pub(crate) fn segment_track(
    range: RangeInclusive<Instant>,
    segmented: &mut [(Duration, TrackInner)],
) {
    for (level, segmented_track) in segmented {
        if segmented_track.is_empty() {
            let state = STATE_BYPASS;
            segmented_track.insert(range.clone(), &state.to_le_bytes());
        } else {
            let mut start_new_group = false;
            segmented_track.modify_last(|group_range, value| {
                let mut state = u32::from_le_bytes(value.try_into().expect("internal error"));
                if range.end().0 - group_range.start().0 <= level.0 as i64 {
                    // grow group
                    state += 1;
                    value.copy_from_slice(&state.to_le_bytes());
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
                segmented_track.insert(range.clone(), &v.to_le_bytes());
            }
        }
    }
}

pub(crate) fn force_new_segmented_piece(
    range: RangeInclusive<Instant>,
    segmented: &mut [(Duration, TrackInner)],
) {
    for (_, segmented_track) in segmented {
        if let Some(last_piece) = segmented_track.pieces.last_mut() {
            match last_piece {
                TrackPiece::NonPeriodicComplex {
                    starts, ends, data, ..
                }
                | TrackPiece::NonPeriodicPrimitive { starts, ends, data } => {
                    starts.shrink_to_fit();
                    if let Some(ends) = ends {
                        ends.shrink_to_fit();
                    }
                    data.shrink_to_fit();
                    if let TrackPiece::NonPeriodicComplex { data_size, .. } = last_piece {
                        data_size.shrink_to_fit();
                    }
                }
            }
        };
        let state = STATE_BYPASS.to_le_bytes();
        segmented_track.insert_new_piece(range.clone(), &state, segmented_track.pieces.len());
    }
}

#[cfg(test)]
mod tests {
    use crate::{Duration, Instant, Track, TrackId, Ty};

    #[test]
    fn varying_density() {
        let mut track = Track::new(TrackId("test".into()), Ty::Unit, 1024, 0);
        track.enable_segmentation([Duration(10)]);
        for instant in [
            0, 1, 2, 3, 4, 30, 31, 33, 35, 37, 50, 61, 100, 120, 121, 122, 123, 124, 125,
        ] {
            track.insert(Instant(instant)..=Instant(instant), &[]);
        }
        track.set_active(Instant(100), false);
    }

    #[test]
    fn main_force_splits_segmented() {
        let mut track = Track::new(TrackId("test".into()), Ty::Unit, 4, 0);
        track.enable_segmentation([Duration(10)]);
        for instant in [0, 1, 2, 3, 4, 30, 31, 33] {
            track.insert(Instant(instant)..=Instant(instant), &[]);
        }
        track.set_active(Instant(100), false);
    }
}
