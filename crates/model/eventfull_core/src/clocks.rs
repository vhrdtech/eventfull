//! The clocks a project keeps for what names them (CORE-235).
//!
//! What a person's entry names of a run's clock is saved by the run and the key ([ClockRef]). The run says what the clock
//! is, and may be gone later: trimmed, discarded, in a project that is let go, or closed without the clock, which no
//! track was on. So the entry that names a clock keeps it too ([Entry::clocks](crate::Entry::clocks)), once for all
//! entries: one [KeptClock] for each clock that some entry named, however many name it.
//!
//! An undo leaves them. They go with a trim or a compact, once the project does not have the run and neither an item nor a
//! map segment names it, nor would after an undo ([ProjectModel::kept_unneeded]).

use std::collections::{BTreeMap, BTreeSet};
use std::vec::Vec;

use crate::blobs::items_of;
use crate::entry::{CallOwned, KeptClock};
use crate::ids::{ClockRef, RunId};
use crate::model::ProjectModel;
use crate::user::{OnOwned, UserItemOwned};

/// The clocks kept of one run ([ProjectState::kept](crate::ProjectState::kept)).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeptClocks {
    /// Each key once.
    pub clocks: Vec<KeptClock>,
    /// A prune took the run out of the project: it came before every run held.
    pub trimmed: bool,
}

impl KeptClocks {
    /// The clock kept under `key`.
    pub fn clock(&self, key: eventfull_time::ClockKey) -> Option<&KeptClock> {
        self.clocks.iter().find(|c| c.key == key)
    }

    /// Keep `clock`; one kept under its key before stays, as what named that means it.
    pub(crate) fn keep(&mut self, clock: KeptClock) {
        if self.clock(clock.key).is_none() {
            self.clocks.push(clock);
        }
    }
}

impl ProjectModel {
    /// Take what an entry of `call`, just applied, keeps of `clocks`; the runs whose clocks changed.
    pub(crate) fn keep_clocks(&mut self, call: &CallOwned, clocks: &[KeptClock]) -> Vec<RunId> {
        for c in clocks {
            self.state.kept.entry(c.run).or_default().keep(*c);
        }
        if let CallOwned::Prune(p) = call {
            for run in p.runs.iter().flatten() {
                if let Some(kept) = self.state.kept.get_mut(run) {
                    kept.trimmed = true;
                }
            }
        }
        let runs: BTreeSet<RunId> = clocks.iter().map(|c| c.run).collect();
        runs.into_iter().collect()
    }

    /// Let go what is kept of `runs`, of which the project has none.
    pub(crate) fn forget_clocks(&mut self, runs: &[RunId]) {
        for run in runs {
            if !self.state.runs.contains_key(run) {
                self.state.kept.remove(run);
            }
        }
    }

    /// The clocks kept by run: those of this project and, where it keeps none of a run, those of the projects beneath. One
    /// beneath tells of no run that another project holds, this one or a third: a file from elsewhere would say what a
    /// clock here is.
    pub fn kept_clocks(&self) -> BTreeMap<RunId, &KeptClocks> {
        let mut kept: BTreeMap<RunId, &KeptClocks> = self.state.kept.iter().map(|(run, k)| (*run, k)).collect();
        for (_, beneath) in self.bands() {
            for (run, k) in beneath.kept_clocks() {
                let held = self.data_in(run);
                if held.is_none() || held == beneath.data_in(run) {
                    kept.entry(run).or_insert(k);
                }
            }
        }
        kept
    }

    /// The runs whose kept clocks nothing needs once the runs `leaving` left the project: it does not have them, and no
    /// item, no map segment and no entry held, which an undo may take back, names them.
    pub fn kept_unneeded(&self, leaving: &[RunId]) -> Vec<RunId> {
        let has = |run: &RunId| self.state.runs.contains_key(run) && !leaving.contains(run);
        let gone: Vec<RunId> = self.state.kept.keys().filter(|run| !has(run)).copied().collect();
        if gone.is_empty() {
            return gone;
        }
        let held = self.held_calls().flat_map(CallOwned::clocks_of_runs);
        let named: BTreeSet<RunId> = self.clocks_named().into_iter().chain(held).filter_map(|c| c.run).collect();
        gone.into_iter().filter(|run| !named.contains(run)).collect()
    }

    /// The clocks that user items and manual map segments name by a run now. An anchor on items that names no run, as older
    /// builds saved it, is on the clock of the items' run.
    pub fn clocks_named(&self) -> BTreeSet<ClockRef> {
        let mut named: BTreeSet<ClockRef> = self.state.manual_pairs().flat_map(|(from, to)| [from, to]).collect();
        for item in self.state.items.values() {
            let of_items = item.anchors.iter().filter(|a| a.run.is_none()).filter_map(|a| match &a.on {
                OnOwned::Items { first, .. } => Some(ClockRef { key: a.clock, run: Some(first.run) }),
                _ => None,
            });
            named.extend(of_items);
            named.extend(clocks_of(item));
        }
        named.retain(|c| c.run.is_some());
        named
    }
}

impl CallOwned {
    /// The clocks that the items and the map segment this call puts name by a run; one named twice is there twice.
    pub fn clocks_of_runs(&self) -> Vec<ClockRef> {
        let mut clocks = match self {
            Self::PutMapSegment(p) => vec![p.clocks().0, p.clocks().1],
            Self::DropMapSegment(d) => vec![d.clocks().0, d.clocks().1],
            _ => items_of(self).into_iter().flat_map(clocks_of).collect(),
        };
        clocks.retain(|c| c.run.is_some());
        clocks
    }
}

/// The clocks that the anchors of `item`, and the sources of the clip it holds, name.
fn clocks_of(item: &UserItemOwned) -> Vec<ClockRef> {
    let mut clocks: Vec<ClockRef> = item.anchors.iter().map(|a| a.clock_ref()).collect();
    if let Some(Ok(clip)) = item.clip() {
        clocks.extend(clip.sources.iter().map(|s| s.clock_ref()));
    }
    clocks
}
