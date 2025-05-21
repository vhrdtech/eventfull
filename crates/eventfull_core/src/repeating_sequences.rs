use crate::{Instant, Timeline, Track, TrackId, Ty};
use std::ops::RangeInclusive;
use tracing::info;

/// Find repeating sequences with specified depth in src track and put them onto dst track.
/// Example with depth = 2: src = [0, 1, 2, 3, 1, 2, 1, 2, 1, 2, 3, 3, 3, 1, 2]
/// dst = [(1, 2), (3)]. Durations of events will be the sum of the sequences.
/// Data type of dst must be either the List of src type or Unit, dst will be cleared prior to operation.
///
/// Works on any track type, comparing binary data. There might also be more specific methods that
/// work on typed data, yielding better results.
pub fn repeating_sequences(src: &Track, dst: &mut Track, depth: usize, propagate_flags: bool) {
    dst.clear();
    if depth == 0 {
        return;
    }
    let is_dst_unit = dst.ty() == Ty::Unit;
    let mut history: Vec<HistoryItem> = Vec::with_capacity(depth);
    let mut state = State::Searching;
    for (range, _key, data, flags) in src.iter(..) {
        let mut save_to_history = true;
        let mut clear_history = false; // clear history after match, otherwise different kind of matches will be found, see tests
        // println!("next data is {data:?} {range:?} current state: {state:?}");
        if !history.is_empty() {
            match &mut state {
                State::Searching => {
                    for (idx, h) in history.iter_mut().enumerate() {
                        if data == h.data {
                            // TODO: compare flags as well, make it a setting
                            state = State::PotentialMatch {
                                acc_range: *h.first_match_range.start()..=*range.end(),
                                idx,
                                acc_flags: flags,
                                matched: false,
                            };
                            save_to_history = false;
                            h.last_match_range = range.clone();
                            break;
                        }
                    }
                }
                State::PotentialMatch { acc_range, idx, acc_flags, matched } => {
                    if let Some(h) = history.get(*idx) {
                        if h.data == data {
                            *acc_flags |= flags;
                            *acc_range = *acc_range.start()..=*range.end();
                            *matched = true;
                            save_to_history = false;
                        } else {
                            // try to match further
                            let next_idx = *idx + 1;
                            let mut matched_at_least_once = *matched;
                            let next_idx = if next_idx >= depth {
                                matched_at_least_once = true;
                                0
                            } else {
                                next_idx
                            };
                            if history.get(next_idx).map(|h| data == h.data).unwrap_or(false) {
                                state = State::PotentialMatch {
                                    acc_range: *acc_range.start()..=*range.end(),
                                    idx: next_idx,
                                    acc_flags: *acc_flags | flags,
                                    // when track ends on a match, see starts_from_match_end_on_match test
                                    matched: matched_at_least_once || next_idx == depth - 1,
                                };
                                save_to_history = false;
                            } else {
                                if matched_at_least_once {
                                    // println!("emit {:?} {:?}", acc_range, h.data);
                                    let data = if is_dst_unit { &[] } else { h.data.as_slice() };
                                    let flags = if propagate_flags { *acc_flags } else { 0 };
                                    dst.insert(acc_range.clone(), data, flags);
                                    clear_history = true;
                                    state = State::Searching;
                                } else {
                                    // replace unmatched sample with a new one, to not lose data, see test bait
                                    if next_idx < history.len() {
                                        history.remove(next_idx);
                                    }
                                    for h in &mut history {
                                        h.bump_to_last();
                                    }
                                    save_to_history = true;
                                    state = State::Searching;
                                }
                            }
                        }
                    }
                }
            }
        }
        if clear_history {
            history.clear();
        }
        if save_to_history {
            // println!("saving");
            if history.len() < depth {
                history.push(HistoryItem::new(range, data, flags));
            } else {
                history.rotate_left(1);
                if let Some(h) = history.last_mut() {
                    h.replace(range, data, flags);
                }
            }
        }
        // println!("history: {history:?} current state: {state:?}\n");
    }
    if let State::PotentialMatch { acc_range, idx, acc_flags, matched } = state {
        if matched {
            if let Some(h) = history.get(idx) {
                let data = if is_dst_unit { &[] } else { h.data.as_slice() };
                let flags = if propagate_flags { acc_flags } else { 0 };
                dst.insert(acc_range, data, flags);
            }
            // println!("final emit");
        }
    }
}

#[derive(Debug)]
enum State {
    Searching,
    PotentialMatch {
        acc_range: RangeInclusive<Instant>,
        idx: usize,
        acc_flags: u32,
        matched: bool,
    },
}

#[derive(Debug)]
struct HistoryItem {
    first_match_range: RangeInclusive<Instant>,
    data: Vec<u8>,
    flags: u32,
    last_match_range: RangeInclusive<Instant>,
}

impl HistoryItem {
    fn new(range: RangeInclusive<Instant>, data: &[u8], flags: u32) -> Self {
        Self {
            first_match_range: range.clone(),
            last_match_range: range,
            data: data.to_vec(),
            flags,
        }
    }

    fn replace(&mut self, range: RangeInclusive<Instant>, data: &[u8], flags: u32) {
        self.first_match_range = range.clone();
        self.last_match_range = range;
        self.data.resize(data.len(), 0);
        self.data.copy_from_slice(data);
        self.flags = flags;
    }

    fn bump_to_last(&mut self) {
        self.first_match_range = self.last_match_range.clone();
    }
}

pub async fn repeating_sequences_worker(mut timeline: Timeline, src: TrackId, dst: TrackId, depth: usize) {
    let Some(src) = timeline.get(&src) else {
        return;
    };
    let src = src.read().await;
    let mut dst = Track::new(dst, Ty::Unit, 1024, 0);
    let instant = std::time::Instant::now();
    repeating_sequences(&src, &mut dst, depth, false);
    let r = timeline.try_broadcast_track(dst.into_shared());
    let dt = std::time::Instant::now() - instant;
    info!("repeating_sequences_worker: {r:?}, took {}ms", dt.as_millis());
}

#[cfg(test)]
mod tests {
    use crate::repeating_sequences::repeating_sequences;
    use crate::track::ek;
    use crate::ty::BinaryFormat;
    use crate::{Instant, Track, TrackId, Ty};

    fn create_byte_buffer_track(numbers: &[u8]) -> Track {
        let mut track = Track::new(TrackId("test".into()), Ty::ByteBuffer { format: BinaryFormat::Raw }, 1024, 1024);
        for (idx, number) in numbers.iter().enumerate() {
            track.insert(Instant::delta(idx as i64), &[*number], 0);
        }
        track
    }

    fn create_unit_track() -> Track {
        Track::new(TrackId("dst".into()), Ty::Unit, 1024, 0)
    }

    #[test]
    fn sanity() {
        let track = create_byte_buffer_track(&[1, 2, 3, 4]);
        let mut dst = create_unit_track();
        repeating_sequences(&track, &mut dst, 2, false);
        let mut iter = dst.iter(..);
        assert!(iter.next().is_none());

        let track = create_byte_buffer_track(&[]);
        let mut dst = create_unit_track();
        repeating_sequences(&track, &mut dst, 2, false);
        let mut iter = dst.iter(..);
        assert!(iter.next().is_none());
    }

    #[test]
    fn starts_from_match_ends_on_match() {
        let track = create_byte_buffer_track(&[1, 1, 1, 1, 2, 1, 2, 1]);
        let mut dst = create_unit_track();
        repeating_sequences(&track, &mut dst, 2, false);
        let mut iter = dst.iter(..);
        assert_eq!(iter.next(), Some((Instant::range(0..=3), ek(0, 0), &[][..], 0)));
        assert_eq!(iter.next(), Some((Instant::range(4..=7), ek(0, 1), &[][..], 0)));
        assert!(iter.next().is_none());

        // if not clearing history, an alternative result could be achieved [1, (1, 2)]
    }

    #[test]
    fn starts_from_match() {
        let track = create_byte_buffer_track(&[1, 1, 1, 1, 2, 1, 2, 1, 3]);
        let mut dst = create_unit_track();
        repeating_sequences(&track, &mut dst, 2, false);
        let mut iter = dst.iter(..);
        assert_eq!(iter.next(), Some((Instant::range(0..=3), ek(0, 0), &[][..], 0)));
        assert_eq!(iter.next(), Some((Instant::range(4..=7), ek(0, 1), &[][..], 0)));
        assert!(iter.next().is_none());
    }

    #[test]
    fn the_only_sequence() {
        let track = create_byte_buffer_track(&[1, 1, 1, 1]);
        let mut dst = create_unit_track();
        repeating_sequences(&track, &mut dst, 2, false);
        let mut iter = dst.iter(..);
        assert_eq!(iter.next(), Some((Instant::range(0..=3), ek(0, 0), &[][..], 0)));
        assert!(iter.next().is_none());
    }

    #[test]
    fn incomplete() {
        let track = create_byte_buffer_track(&[7, 6, 5, 1, 2, 1, 7, 6]);
        let mut dst = create_unit_track();
        repeating_sequences(&track, &mut dst, 2, false);
        let mut iter = dst.iter(..);
        assert!(iter.next().is_none());
    }

    #[test]
    fn bait() {
        let track = create_byte_buffer_track(&[7, 6, 5, 1, 2, 1, 3, 1, 3, 7, 6]);
        let mut dst = create_unit_track();
        repeating_sequences(&track, &mut dst, 2, false);
        let mut iter = dst.iter(..);
        assert_eq!(iter.next(), Some((Instant::range(5..=8), ek(0, 0), &[][..], 0)));
        assert!(iter.next().is_none());
    }
}
