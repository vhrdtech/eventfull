//! The tracks that the project's newest changes touched, by version (CORE-286): what a subscriber that looks again is told
//! of in one set.
//!
//! Each change of the version is noted with its tracks, under one lock with the version, so a version read is one noted. What
//! is kept is bounded: one who last looked before the oldest change kept is told that any track may be touched.

use std::collections::VecDeque;
use std::sync::atomic::Ordering;

use eventfull_core::{Touched, TouchedTracks};

use super::ProjectInner;

/// Most changes of a project whose tracks are kept for a subscriber to be told of: past them it is told all tracks.
///
/// A person makes as many in hours; an import, or the first read of a file, in a moment, and after it everything is read anyway.
pub const TOUCHED_ENTRIES_MAX: usize = 4096;

/// Most tracks kept for all these changes together, each counted once per change: some 256 kB.
const TOUCHED_TRACKS_KEPT_MAX: usize = 16 * eventfull_core::TOUCHED_TRACKS_MAX;

/// The tracks of the newest changes, each change with a number of its own, from 1.
#[derive(Debug, Default)]
pub(crate) struct TouchedLog {
    /// The number of the newest change, 0 before the first.
    newest: u64,
    /// The tracks of the changes up to the newest, oldest first.
    kept: VecDeque<TouchedTracks>,
    /// The tracks named in [Self::kept], those named twice counted twice.
    named: usize,
}

/// How many tracks `tracks` names.
fn named_in(tracks: &TouchedTracks) -> usize {
    match tracks {
        TouchedTracks::Named(named) => named.len(),
        TouchedTracks::All => 0,
    }
}

impl TouchedLog {
    /// The number of the newest change.
    pub(crate) fn newest(&self) -> u64 {
        self.newest
    }

    /// The next change touched `tracks`.
    pub(crate) fn note(&mut self, tracks: TouchedTracks) {
        self.newest += 1;
        self.named += named_in(&tracks);
        self.kept.push_back(tracks);
        while (self.kept.len() > TOUCHED_ENTRIES_MAX || self.named > TOUCHED_TRACKS_KEPT_MAX)
            && let Some(oldest) = self.kept.pop_front()
        {
            self.named -= named_in(&oldest);
        }
    }

    /// The tracks of every change after number `from` up to number `to`, joined; all where one of them is not kept, or `to` is
    /// before `from`.
    pub(crate) fn since(&self, from: u64, to: u64) -> TouchedTracks {
        let before_kept = self.newest - self.kept.len() as u64;
        let place = |number: u64| usize::try_from(number.checked_sub(before_kept)?).ok();
        let changes = place(from)
            .zip(place(to))
            .and_then(|(from, to)| (from <= to && to <= self.kept.len()).then(|| self.kept.range(from..to)));
        let Some(changes) = changes else { return TouchedTracks::All };
        let mut tracks = TouchedTracks::NONE;
        for change in changes {
            tracks.join(change);
            if tracks == TouchedTracks::All {
                break;
            }
        }
        tracks
    }
}

impl ProjectInner {
    /// The version moves on by a change that touched `touched`, whose memory-only tracks are found here: no entry names one.
    pub(super) fn note_touched(&self, touched: Touched) {
        let Touched { mut tracks, runs } = touched;
        if !runs.is_empty() {
            let memory = self.memory_tracks();
            for run in runs {
                tracks.add(memory.tracks_of(run));
            }
        }
        let mut log = self.touched.held("no panic holds the tracks touched");
        log.note(tracks);
        self.version.store(log.newest(), Ordering::Release);
    }

    /// The tracks touched after version `from` up to version `to` ([Self::version]); all where too many changes lie between.
    pub(crate) fn touched_since(&self, from: u64, to: u64) -> TouchedTracks {
        self.touched.held("no panic holds the tracks touched").since(from, to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eventfull_core::{TOUCHED_TRACKS_MAX, TrackId};

    fn of(tracks: impl IntoIterator<Item = u64>) -> TouchedTracks {
        tracks.into_iter().map(TrackId).collect()
    }

    #[test]
    fn who_is_behind_is_told_the_tracks_of_each_change_since_once() {
        let mut log = TouchedLog::default();
        assert_eq!(log.since(0, 0), TouchedTracks::NONE);
        for tracks in [of([1, 2]), of([]), of([2, 3])] {
            log.note(tracks);
        }
        assert_eq!(log.newest(), 3);
        assert_eq!(log.since(0, 3), of([1, 2, 3]));
        assert_eq!(log.since(1, 3), of([2, 3]));
        assert_eq!(log.since(1, 2), TouchedTracks::NONE, "only the version moved");
        assert_eq!(log.since(0, 1), of([1, 2]), "nothing past the version asked for");
        assert_eq!(log.since(3, 3), TouchedTracks::NONE);
        assert_eq!(log.since(0, 4), TouchedTracks::All, "a change not noted");
        assert_eq!(log.since(3, 2), TouchedTracks::All, "backwards");
        log.note(TouchedTracks::All);
        assert_eq!(log.since(2, 4), TouchedTracks::All);
    }

    #[test]
    fn what_is_kept_is_bounded_and_past_it_all_are_told() {
        let mut log = TouchedLog::default();
        let changes = TOUCHED_ENTRIES_MAX as u64 + 10;
        for _ in 0..changes {
            log.note(of([7]));
        }
        assert_eq!(log.kept.len(), TOUCHED_ENTRIES_MAX);
        assert_eq!(log.since(10, changes), of([7]), "every one is kept");
        assert_eq!(log.since(9, changes), TouchedTracks::All, "one is not");

        // as many tracks as one change names: few such changes are kept
        for _ in 0..100 {
            log.note(of(0..TOUCHED_TRACKS_MAX as u64));
        }
        assert!(log.named <= TOUCHED_TRACKS_KEPT_MAX, "{} tracks", log.named);
        assert_eq!(log.since(log.newest() - 1, log.newest()), of(0..TOUCHED_TRACKS_MAX as u64));
        assert_eq!(log.since(log.newest() - 100, log.newest()), TouchedTracks::All);
    }

    #[test]
    fn a_joined_set_past_the_limit_is_all() {
        let mut log = TouchedLog::default();
        let most = TOUCHED_TRACKS_MAX as u64;
        log.note(of(0..most));
        log.note(of([0]));
        assert_eq!(log.since(0, 2), of(0..most), "as many as the limit, one of them twice");
        log.note(of([most]));
        assert_eq!(log.since(0, 3), TouchedTracks::All);
    }
}
