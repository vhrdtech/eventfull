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
}
