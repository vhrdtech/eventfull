//! The tracks that the project's newest changes touched, by version (CORE-286): what a subscriber that looks again is told
//! of in one set.
//!
//! Each change of the version is noted with its tracks, under one lock with the version, so a version read is one noted. What
//! is kept is bounded: one who last looked before the oldest change kept is told that any track may be touched.

use std::collections::VecDeque;
use std::sync::atomic::Ordering;

use eventfull_core::{Touched, TouchedTracks, TrackId};

use super::ProjectInner;

/// Most changes of a project whose tracks are kept for a subscriber to be told of: past them it is told all tracks.
///
/// A person makes as many in hours; an import, or the first read of a file, in a moment, and after it everything is read anyway.
pub const TOUCHED_ENTRIES_MAX: usize = 4096;

/// Most tracks kept for all these changes together, each counted once per change: at most 256 KiB.
const TOUCHED_TRACKS_KEPT_MAX: usize = 16 * eventfull_core::TOUCHED_TRACKS_MAX;

/// The tracks of the newest changes, each change with a number of its own, from 1.
///
/// Every project open to read holds one, and most changes name one track: the tracks lie in one list, not in a set each.
#[derive(Debug, Default)]
pub(crate) struct TouchedLog {
    /// The number of the newest change, 0 before the first.
    newest: u64,
    /// What each change up to the newest named, oldest first.
    kept: VecDeque<Named>,
    /// The tracks that the changes of [Self::kept] named, one change after the other.
    tracks: VecDeque<TrackId>,
}

/// What one change named.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Named {
    /// The next so many of [TouchedLog::tracks], at most [TOUCHED_TRACKS_MAX](eventfull_core::TOUCHED_TRACKS_MAX).
    Tracks(u16),
    All,
}

const _: () = assert!(eventfull_core::TOUCHED_TRACKS_MAX <= u16::MAX as usize, "a change's tracks are counted in 16 bits");

impl Named {
    /// How many tracks the change has in [TouchedLog::tracks].
    fn count(self) -> usize {
        match self {
            Self::Tracks(n) => usize::from(n),
            Self::All => 0,
        }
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
        let named = match &tracks {
            TouchedTracks::Named(named) => u16::try_from(named.len()).map_or(Named::All, Named::Tracks),
            TouchedTracks::All => Named::All,
        };
        if let (Named::Tracks(_), TouchedTracks::Named(tracks)) = (named, tracks) {
            self.tracks.extend(tracks);
        }
        self.kept.push_back(named);
        while (self.kept.len() > TOUCHED_ENTRIES_MAX || self.tracks.len() > TOUCHED_TRACKS_KEPT_MAX)
            && let Some(oldest) = self.kept.pop_front()
        {
            self.tracks.drain(..oldest.count());
        }
    }

    /// The tracks of every change after number `from` up to number `to`, joined; all where one of them is not kept, or `to` is
    /// before `from`.
    pub(crate) fn since(&self, from: u64, to: u64) -> TouchedTracks {
        let before_kept = self.newest - self.kept.len() as u64;
        let place = |number: u64| usize::try_from(number.checked_sub(before_kept)?).ok();
        let Some((from, to)) = place(from).zip(place(to)).filter(|(from, to)| from <= to && *to <= self.kept.len()) else {
            return TouchedTracks::All;
        };
        if self.kept.range(from..to).any(|n| *n == Named::All) {
            return TouchedTracks::All;
        }
        let count = |changes: std::ops::Range<usize>| self.kept.range(changes).map(|n| n.count()).sum::<usize>();
        let end = self.tracks.len() - count(to..self.kept.len());
        self.tracks.range(end - count(from..to)..end).copied().collect()
    }
}

impl ProjectInner {
    /// The version moves on by a change that touched `touched`, whose memory-only tracks are found here: no entry names one.
    ///
    /// Of a change of the model it is called with the model's lock held, so that who reads the version under that lock reads the
    /// one of the model they see.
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
    use eventfull_core::TOUCHED_TRACKS_MAX;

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
        assert!(log.tracks.len() <= TOUCHED_TRACKS_KEPT_MAX, "{} tracks", log.tracks.len());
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
