//! Which tick an item number of an input stands for.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use eventfull_time::Tick;
use ww_tape::{ItemNum, TrackNum};

/// The most notes kept of a track: past it every other one goes.
const NOTES_MAX: usize = 512;

/// For tracks of a feed: every item that starts before a tick has a number below the one noted with it.
///
/// What reads a track notes it, and it holds whoever read it: several readers of one track may note it. The side that works the
/// items off says how far it came by number ([Position](eventfull_feed_api::Position)); this gives the tick for it. A note that
/// is missing makes the tick an earlier one, never a later one.
#[derive(Debug, Clone, Default)]
pub(crate) struct Notes(Arc<Mutex<ByTrack>>);

/// The notes of each track, in order of their numbers.
type ByTrack = BTreeMap<TrackNum, VecDeque<(ItemNum, Tick)>>;

impl Notes {
    /// Every item of `track` that starts before `until` has a number below `next`.
    pub(crate) fn note(&self, track: TrackNum, next: ItemNum, until: Tick) {
        let mut all = self.held();
        let notes = all.entry(track).or_default();
        let at = notes.partition_point(|(item, _)| *item <= next);
        if at.checked_sub(1).and_then(|before| notes.get(before)).is_some_and(|(_, known)| *known >= until) {
            return;
        }
        // those that say less now: a number as high or higher, no later tick
        let less = notes.iter().skip(at).take_while(|(_, tick)| *tick <= until).count();
        drop(notes.drain(at..at + less));
        let same = at.checked_sub(1).filter(|before| notes.get(*before).is_some_and(|(item, _)| *item == next));
        match same.and_then(|before| notes.get_mut(before)) {
            Some(note) => note.1 = until,
            None => notes.insert(at, (next, until)),
        }
        if notes.len() > NOTES_MAX {
            let last = notes.len() - 1;
            let mut place = 0;
            notes.retain(|_| {
                let stays = place % 2 == 0 || place == last;
                place += 1;
                stays
            });
        }
    }

    /// The tick before which every item of `track` has a number below `next`, as far as it is known. Notes before it are
    /// forgotten: a side that works items off goes on, never back.
    pub(crate) fn until(&self, track: TrackNum, next: ItemNum) -> Option<Tick> {
        let mut all = self.held();
        let notes = all.get_mut(&track)?;
        let at = notes.partition_point(|(item, _)| *item <= next).checked_sub(1)?;
        drop(notes.drain(..at));
        notes.front().map(|(_, until)| *until)
    }

    /// A list of notes is whole after each change, also where a panic held it.
    fn held(&self) -> MutexGuard<'_, ByTrack> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TRACK: TrackNum = TrackNum::new(3);

    fn until(notes: &Notes, next: u64) -> Option<i64> {
        notes.until(TRACK, ItemNum::new(next)).map(|t| t.0)
    }

    fn noted(all: &[(u64, i64)]) -> Notes {
        let notes = Notes::default();
        for (next, tick) in all {
            notes.note(TRACK, ItemNum::new(*next), Tick(*tick));
        }
        notes
    }

    #[test]
    fn a_number_gives_the_latest_tick_known_for_it() {
        let notes = noted(&[(0, 5), (10, 100), (20, 200), (20, 250)]);
        assert_eq!(until(&notes, 9), Some(5));
        assert_eq!(until(&notes, 15), Some(100));
        assert_eq!(until(&notes, 20), Some(250), "time went on without an item");
        assert_eq!(until(&notes, 15), None, "what lies before was forgotten");
        assert_eq!(notes.until(TrackNum::new(4), ItemNum::new(50)), None, "another track");
    }

    #[test]
    fn notes_of_two_readers_go_together() {
        let notes = noted(&[(10, 100), (30, 300), (12, 90), (20, 300), (5, 50)]);
        assert_eq!(until(&notes, 5), Some(50));
        assert_eq!(until(&notes, 13), Some(100), "the earlier tick says less");
        assert_eq!(until(&notes, 25), Some(300), "the lower number says more");
    }

    #[test]
    fn many_notes_lose_exactness_and_never_say_too_much() {
        let notes = noted(&[]);
        for n in 0..100_000u64 {
            notes.note(TRACK, ItemNum::new(n), Tick(i64::try_from(n).expect("small")));
        }
        let held = notes.held().get(&TRACK).map_or(0, VecDeque::len);
        assert!(held <= NOTES_MAX, "{held}");
        let at = until(&notes, 50_000).expect("the first stays");
        assert!(at <= 50_000, "{at}");
        assert_eq!(until(&notes, 99_999), Some(99_999), "the newest stays");
    }
}
