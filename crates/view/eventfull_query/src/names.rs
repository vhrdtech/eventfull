//! Runs and tracks as answers name them and as people type them.

use std::collections::BTreeMap;

use eventfull_core::{RunId, TrackId};
use eventfull_store::layout::run_name;
use eventfull_time::ClockKey;
use serde::Serialize;

use crate::clocks::key;
use crate::error::QueryError;
use crate::text;

/// Digits of an id that are shown when they tell it apart.
const SHORT_DIGITS: usize = 8;
/// Digits of a run's record in its name; its nonce follows.
const RECORD_DIGITS: usize = 32;
/// Names an error lists.
const NAMES_LISTED_MAX: usize = 8;

/// A run, as answers name it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunName {
    /// Its id: 48 hex digits.
    pub id: String,
    /// The least of it to type: 8 digits, more where another run shares them.
    pub short: String,
}

/// A track, as answers name it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TrackName {
    /// Its id: 16 hex digits.
    pub id: String,
    /// Its name as its producer gave it, with what tells it from others of that name.
    pub name: String,
}

/// The id of `track` in hex.
pub(crate) fn track_id(track: TrackId) -> String {
    format!("{:016x}", track.0)
}

/// A track with its name; its id where it has none.
pub(crate) fn track_name(track: TrackId, name: &str) -> TrackName {
    let id = track_id(track);
    let name = if name.is_empty() { id.clone() } else { text::name(name) };
    TrackName { id, name }
}

/// The runs of a source, to name them and to find them by what is typed.
#[derive(Debug, Clone, Default)]
pub(crate) struct RunNames {
    ids: Vec<RunId>,
    /// Runs by the first digits of their name
    shared: BTreeMap<String, u32>,
}

impl RunNames {
    pub(crate) fn new(ids: Vec<RunId>) -> Self {
        let mut shared = BTreeMap::new();
        for id in &ids {
            *shared.entry(start(&run_name(id))).or_default() += 1;
        }
        Self { ids, shared }
    }

    /// `run` as answers name it, also one the source does not hold.
    pub(crate) fn of(&self, run: RunId) -> RunName {
        let id = run_name(&run);
        let mut short = start(&id);
        if self.shared.get(&short).is_some_and(|n| *n > 1) {
            // two runs of one record differ in their nonce alone
            short = format!("{short}-{}", id.get(RECORD_DIGITS..).unwrap_or_default());
        }
        RunName { id, short }
    }

    /// The run typed as `typed`: the first digits of its id, or of its record and its nonce with a `-` between.
    pub(crate) fn find(&self, typed: &str) -> Result<RunId, QueryError> {
        let asked = typed.trim().to_ascii_lowercase();
        let (record, nonce) = asked.split_once('-').unwrap_or((&asked, ""));
        let matches = |id: &RunId| {
            let name = run_name(id);
            !record.is_empty() && name.starts_with(record) && name.get(RECORD_DIGITS..).is_some_and(|n| n.starts_with(nonce))
        };
        let found: Vec<RunId> = self.ids.iter().copied().filter(matches).collect();
        let short = |id: &RunId| self.of(*id).short;
        one("run", typed, &found, short, || self.ids.iter().map(short).collect())
    }
}

fn start(name: &str) -> String {
    name.get(..SHORT_DIGITS).unwrap_or(name).to_owned()
}

/// The one of `found`; else an error that names those found, or some of `all`.
fn one<T: Copy>(
    what: &'static str,
    typed: &str,
    found: &[T],
    name: impl Fn(&T) -> String,
    all: impl FnOnce() -> Vec<String>,
) -> Result<T, QueryError> {
    let typed = text::name(typed);
    match found {
        [one] => Ok(*one),
        [] => {
            let mut near = all();
            if near.len() > NAMES_LISTED_MAX {
                let left = near.len() - NAMES_LISTED_MAX;
                near.truncate(NAMES_LISTED_MAX);
                near.push(format!("{left} more"));
            }
            Err(QueryError::NotFound { what, typed, near })
        }
        many => Err(QueryError::Ambiguous {
            what,
            typed,
            among: many.iter().take(NAMES_LISTED_MAX).map(name).collect(),
            left: many.len().saturating_sub(NAMES_LISTED_MAX),
        }),
    }
}

/// A clock by what a person calls it.
#[derive(Debug, Clone)]
pub(crate) struct NamedClock {
    /// What it goes by in memory
    pub clock: ClockKey,
    /// Its key as its runs define it
    pub key: ClockKey,
    pub name: String,
}

/// The clock of `all` typed as `typed`: its whole name, else the first digits of its key, else the first letters of its
/// name.
pub(crate) fn find_clock(all: &[NamedClock], typed: &str) -> Result<ClockKey, QueryError> {
    let typed = typed.trim();
    let digits = typed.to_ascii_lowercase();
    type Way<'a> = &'a dyn Fn(&NamedClock) -> bool;
    let ways: [Way<'_>; 3] = [
        &|c| !typed.is_empty() && c.name == typed,
        &|c| !digits.is_empty() && key(c.key).starts_with(&digits),
        &|c| !typed.is_empty() && c.name.starts_with(typed),
    ];
    let found = ways.iter().map(|way| all.iter().filter(|c| way(c)).collect::<Vec<_>>()).find(|f| !f.is_empty());
    let shown = |c: &&NamedClock| format!("{} ({})", text::name(&c.name), key(c.key));
    one("clock", typed, &found.unwrap_or_default(), shown, || all.iter().map(|c| shown(&c)).collect()).map(|c| c.clock)
}

/// The track of `all` typed as `typed`: its whole name, else the first digits of its id, else the first letters of its
/// name.
pub(crate) fn find_track(all: &[(TrackId, String)], typed: &str) -> Result<TrackId, QueryError> {
    let typed = typed.trim();
    let id = typed.to_ascii_lowercase();
    type Way<'a> = &'a dyn Fn(&(TrackId, String)) -> bool;
    let ways: [Way<'_>; 3] = [
        &|(_, name)| name == typed,
        &|(t, _)| !id.is_empty() && track_id(*t).starts_with(&id),
        &|(_, name)| !typed.is_empty() && name.starts_with(typed),
    ];
    let mut found: Vec<&(TrackId, String)> = Vec::new();
    for way in ways {
        found = all.iter().filter(|t| way(t)).collect();
        if !found.is_empty() {
            break;
        }
    }
    let shown = |t: &&(TrackId, String)| format!("{} ({})", text::name(&t.1), start(&track_id(t.0)));
    one("track", typed, &found, shown, || all.iter().map(|t| shown(&t)).collect()).map(|t| t.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(record: u8, nonce: u64) -> RunId {
        RunId { record: [record; 16], nonce }
    }

    #[test]
    fn runs_of_one_record_are_told_apart_by_their_nonce() {
        let names = RunNames::new(vec![run(1, 5), run(1, 6), run(2, 7)]);
        assert_eq!(names.of(run(2, 7)).short, "02020202");
        for r in [run(1, 5), run(1, 6), run(2, 7)] {
            let n = names.of(r);
            assert_eq!(names.find(&n.short).expect("by its short name"), r);
            assert_eq!(names.find(&n.id).expect("by its id"), r);
        }
        assert!(matches!(names.find("01"), Err(QueryError::Ambiguous { left: 0, .. })));
        assert!(matches!(names.find("9"), Err(QueryError::NotFound { .. })));
        assert!(matches!(names.find(""), Err(QueryError::NotFound { .. })));
    }

    #[test]
    #[expect(clippy::indexing_slicing, reason = "the test indexes the list it made")]
    fn a_whole_name_wins_over_an_id_and_a_longer_name() {
        let all = vec![
            (TrackId(0xab00_0000_0000_0000), "rx".to_owned()),
            (TrackId(2), "rx.level".to_owned()),
            (TrackId(3), "ab".to_owned()),
        ];
        assert_eq!(find_track(&all, "rx").expect("whole"), all[0].0);
        assert_eq!(find_track(&all, "ab").expect("whole before id"), all[2].0);
        assert_eq!(find_track(&all, "AB0").expect("id"), all[0].0);
        assert_eq!(find_track(&all, "rx.").expect("start"), all[1].0);
        assert!(matches!(find_track(&all, "r"), Err(QueryError::Ambiguous { .. })));
        assert!(find_track(&all, "").is_err());
    }
}
