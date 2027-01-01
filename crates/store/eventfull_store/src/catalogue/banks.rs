//! The banks of digital signals a store shows (CORE-284), each in each run that has it.

use std::collections::BTreeMap;
use std::sync::Arc;

use eventfull_core::{RunId, TrackId};
use eventfull_time::ClockKey;
use ww_tape::TrackKindOwned;

use crate::clock_names::ClockNames;
use crate::describe::{Described, track_def_id};

/// What a view knows of a bank of digital signals in one run: its signals are in the track's definition there
/// ([Store::described](crate::Store::described)).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BankFacts {
    /// The bank's track.
    pub id: TrackId,
    /// The run.
    pub run: RunId,
    /// Whether the run is being written, in this process or another.
    pub live: bool,
    /// Whether no newer run has the bank.
    pub is_newest: bool,
    /// The producer's name for people; the id in hex when the producer gave none.
    pub label: String,
    /// The clock its changes count.
    pub clock: ClockKey,
}

/// The banks of `runs`: of each run `shown` says so of with the bank's track, whether it is being written by `is_live`, by
/// label, the newest run of a bank first.
pub(super) fn banks_of(
    runs: &BTreeMap<RunId, Arc<Described>>,
    names: &ClockNames,
    shown: impl Fn(RunId, TrackId) -> Option<usize>,
    is_live: impl Fn(RunId) -> bool,
) -> Vec<BankFacts> {
    let mut found = Vec::new();
    for (&run, described) in runs {
        for def in described.tracks.values().filter(|t| matches!(t.kind, TrackKindOwned::Levels(_))) {
            let id = track_def_id(def);
            let (Some(age), Some(clock)) = (shown(run, id), described.clocks.get(&def.clock.get())) else {
                continue;
            };
            let label = if def.label.is_empty() {
                format!("{:016x}", id.0)
            } else {
                def.label.clone()
            };
            let clock = names.name(run, clock.key());
            found.push((age, BankFacts { id, run, live: is_live(run), is_newest: false, label, clock }));
        }
    }
    found.sort_by(|(age, a), (other, b)| (&a.label, a.id, age, a.run).cmp(&(&b.label, b.id, other, b.run)));
    let mut before = None;
    for (_, bank) in &mut found {
        bank.is_newest = before.replace(bank.id) != Some(bank.id);
    }
    found.into_iter().map(|(_, bank)| bank).collect()
}
