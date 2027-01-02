//! What changed, kept for several readers.

use std::collections::{BTreeMap, BTreeSet};

use eventfull_core::{RunId, TrackId};
use eventfull_marks_api::limits::MOVED_MAX;
use eventfull_marks_api::{AskOwned, At, MovedOwned, NewsOwned, RunMovedOwned};

/// How far one reader of the news has read. A new one has read nothing, and is told that anything may have moved.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Seen(u64);

/// The news so far, each thing once with when it last moved. It stays small: where more moved than
/// [MOVED_MAX] tracks or runs, any may have.
#[derive(Debug, Default)]
pub struct NewsLog {
    /// The number of the last news, from 1
    count: u64,
    at: Option<At>,
    tracks: Kept<TrackId>,
    runs: Kept<RunId>,
    lanes: u64,
    project: u64,
}

#[derive(Debug)]
struct Kept<T> {
    /// The last news after which any may have moved
    any: u64,
    moved: BTreeMap<T, u64>,
}

impl<T> Default for Kept<T> {
    fn default() -> Self {
        Self { any: 0, moved: BTreeMap::new() }
    }
}

impl<T: Ord + Copy> Kept<T> {
    /// None for `moved`: any.
    fn add(&mut self, count: u64, moved: Option<&[T]>) {
        if let Some(moved) = moved {
            self.moved.extend(moved.iter().map(|t| (*t, count)));
        }
        if moved.is_none() || self.moved.len() > MOVED_MAX {
            self.any = count;
            self.moved.clear();
        }
    }

    /// None: any.
    fn since(&self, seen: u64) -> Option<Vec<T>> {
        (self.any <= seen).then(|| self.moved.iter().filter(|(_, count)| **count > seen).map(|(t, _)| *t).collect())
    }
}

impl NewsLog {
    /// Adds `news`. Any kind that this version does not know may mean anything.
    pub fn add(&mut self, news: &NewsOwned) {
        self.count += 1;
        self.at = Some(news.at);
        let tracks = if let MovedOwned::Of(tracks) = &news.tracks {
            Some(&tracks[..])
        } else {
            None
        };
        self.tracks.add(self.count, tracks);
        let runs = if let RunMovedOwned::Of(runs) = &news.runs {
            Some(&runs[..])
        } else {
            None
        };
        self.runs.add(self.count, runs);
        if news.lanes {
            self.lanes = self.count;
        }
        if news.project {
            self.project = self.count;
        }
    }

    /// Anything may have moved: news were missed.
    pub fn add_any(&mut self, at: At) {
        self.add(&NewsOwned {
            at,
            tracks: MovedOwned::Any,
            runs: RunMovedOwned::Any,
            lanes: true,
            project: true,
        });
    }

    /// What moved since `seen`, which is then up to date; None when nothing did.
    pub fn since(&self, seen: &mut Seen) -> Option<NewsOwned> {
        let from = std::mem::replace(&mut seen.0, self.count);
        let at = self.at.filter(|_| from < self.count)?;
        if from == 0 {
            return Some(NewsOwned {
                at,
                tracks: MovedOwned::Any,
                runs: RunMovedOwned::Any,
                lanes: true,
                project: true,
            });
        }
        Some(NewsOwned {
            at,
            tracks: self.tracks.since(from).map_or(MovedOwned::Any, MovedOwned::Of),
            runs: self.runs.since(from).map_or(RunMovedOwned::Any, RunMovedOwned::Of),
            lanes: self.lanes > from,
            project: self.project > from,
        })
    }
}

/// Whether the answer to `ask` may be another one after `news`.
pub fn concerns(news: &NewsOwned, ask: &AskOwned) -> bool {
    let has_runs = !matches!(&news.runs, RunMovedOwned::Of(runs) if runs.is_empty());
    match ask {
        AskOwned::Clocks(_) | AskOwned::Tracks(_) | AskOwned::Types(_) => news.lanes,
        AskOwned::Project | AskOwned::Runs(_) => news.project || news.lanes || has_runs,
        AskOwned::User(_) => news.project || news.lanes,
        AskOwned::Items(ask) => match &news.tracks {
            MovedOwned::Of(tracks) => {
                let moved: BTreeSet<_> = tracks.iter().collect();
                news.lanes || ask.lanes.iter().any(|l| moved.contains(&l.track))
            }
            _ => true,
        },
        AskOwned::Unknown(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use eventfull_marks_api::SessionId;

    use super::*;

    fn news(tracks: impl IntoIterator<Item = u64>, version: u64) -> NewsOwned {
        let at = At { session: SessionId([0; 16]), version };
        let tracks = MovedOwned::Of(tracks.into_iter().map(TrackId).collect());
        NewsOwned {
            at,
            tracks,
            runs: RunMovedOwned::Of(vec![]),
            lanes: false,
            project: false,
        }
    }

    #[test]
    fn each_reader_is_told_once_of_what_moved_since_it_looked() {
        let mut log = NewsLog::default();
        let (mut early, mut late) = (Seen::default(), Seen::default());
        assert_eq!(log.since(&mut early), None, "nothing happened yet");
        log.add(&news([1], 1));
        assert_eq!(log.since(&mut early).map(|n| n.tracks), Some(MovedOwned::Any), "one who never looked");
        log.add(&news([2], 2));
        log.add(&news([3, 2], 3));
        assert_eq!(log.since(&mut early), Some(news([2, 3], 3)));
        assert_eq!(log.since(&mut early), None);
        assert_eq!(log.since(&mut late).map(|n| n.tracks), Some(MovedOwned::Any));
    }

    #[test]
    fn past_the_limit_any_track_may_have_moved() {
        let max = u64::try_from(MOVED_MAX).expect("fits");
        let mut log = NewsLog::default();
        log.add(&news([], 1));
        let mut seen = Seen::default();
        log.since(&mut seen);
        log.add(&news(0..max, 2));
        let mut other = seen;
        assert_eq!(log.since(&mut other), Some(news(0..max, 2)));
        log.add(&news([max], 3));
        assert_eq!(log.since(&mut seen).map(|n| n.tracks), Some(MovedOwned::Any));
        assert!(log.tracks.moved.is_empty(), "nothing is kept of them");
    }
}
