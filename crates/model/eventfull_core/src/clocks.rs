//! The clocks a project keeps for what names them (CORE-235).
//!
//! What a person's entry names of a run's clock is saved by the run and the key ([ClockRef]). The run says what the clock
//! is, and may be gone later: trimmed, discarded, in a project that is let go, or closed without the clock, which no
//! track was on. So the entry that names a clock keeps it too ([Entry::clocks](crate::Entry::clocks)), once for all
//! entries: one [KeptClock] for each clock that some entry named, however many name it.
//!
//! An undo leaves them. They go with a trim or a compact, once the project does not have the run and neither an item nor a
//! map segment names it, nor would after an undo ([ProjectModel::kept_unneeded]).
//!
//! At most [KEPT_CLOCKS_MAX] of one run. A writer asks [ProjectModel::check_clocks] before it writes an entry. A file that
//! holds more all the same reads: the first ones count, and the others are not taken but told
//! ([ProjectModel::kept_clocks_over]). What names one of them is on the clock its run says, else on none known.

use std::collections::{BTreeMap, BTreeSet};
use std::vec::Vec;

use crate::blobs::items_of;
use crate::entry::{CallOwned, KeptClock};
use crate::ids::{ClockRef, RunId};
use crate::model::ProjectModel;
use crate::project::{Limit, Refusal, UserRefusal};
use crate::touched::TouchedTracks;
use crate::user::{OnOwned, UserItemOwned};

/// Clocks kept of one run.
///
/// Only a clock that a mark names is kept. A run of a module has 256 clocks at most, and a recording one for each device
/// or bus it listens to: this is sixteen times the first and far above the second. One run's clocks stay near 160 kB.
pub const KEPT_CLOCKS_MAX: usize = 4096;

/// The clocks kept of one run ([ProjectState::kept](crate::ProjectState::kept)).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeptClocks {
    /// In the order of their keys, each key once; at most [KEPT_CLOCKS_MAX].
    pub clocks: Vec<KeptClock>,
    /// A prune took the run out of the project: it came before every run held.
    pub trimmed: bool,
}

impl KeptClocks {
    /// The clock kept under `key`.
    pub fn clock(&self, key: eventfull_time::ClockKey) -> Option<&KeptClock> {
        let i = self.clocks.binary_search_by_key(&key, |c| c.key).ok()?;
        self.clocks.get(i)
    }

    /// Keep `clock`; one kept under its key before stays, as what named that means it. False when there is no room for it.
    pub(crate) fn keep(&mut self, clock: KeptClock) -> bool {
        let Err(i) = self.clocks.binary_search_by_key(&clock.key, |c| c.key) else {
            return true;
        };
        let room = self.clocks.len() < KEPT_CLOCKS_MAX;
        if room {
            self.clocks.insert(i, clock);
        }
        room
    }

    /// How many clocks more it takes.
    pub fn room(&self) -> usize {
        KEPT_CLOCKS_MAX.saturating_sub(self.clocks.len())
    }
}

impl ProjectModel {
    /// Refuse `clocks` of an entry about to be written that would leave more than [KEPT_CLOCKS_MAX] kept of a run. An entry
    /// read from a file is applied without them instead ([Self::kept_clocks_over]).
    pub fn check_clocks(&self, clocks: &[KeptClock]) -> Result<(), Refusal> {
        let is_kept = |c: &KeptClock| self.state.kept.get(&c.run).is_some_and(|k| k.clock(c.key).is_some());
        let new: BTreeSet<_> = clocks.iter().filter(|c| !is_kept(c)).map(|c| (c.run, c.key)).collect();
        let mut of_run: BTreeMap<RunId, usize> = BTreeMap::new();
        for (run, _) in new {
            *of_run.entry(run).or_default() += 1;
        }
        let fits = |(run, new): (&RunId, &usize)| *new <= self.state.kept.get(run).map_or(KEPT_CLOCKS_MAX, KeptClocks::room);
        if of_run.iter().all(fits) {
            Ok(())
        } else {
            Err(Refusal::User(UserRefusal::OverLimit(Limit::KeptClocks)))
        }
    }

    /// How many clocks past [KEPT_CLOCKS_MAX] of a run the entries applied and the slots this model was made of held, those
    /// a compact keeps of a run it removes among them: not taken. One that several entries hold counts for each.
    pub fn kept_clocks_over(&self) -> u64 {
        self.clocks_over
    }

    /// Take what an entry of `call`, just applied, keeps of `clocks`; the runs whose clocks changed.
    pub(crate) fn keep_clocks(&mut self, call: &CallOwned, clocks: &[KeptClock]) -> Vec<RunId> {
        for c in clocks {
            let is_gone = self.state.runs.get(&c.run).is_none_or(|r| r.removed);
            let kept = self.state.kept.entry(c.run).or_default();
            if is_gone && kept.clock(c.key).is_none() {
                // the run says its clocks no more: by what is kept of them the clocks of others are named
                self.tracks_aside = TouchedTracks::All;
            }
            self.clocks_over += u64::from(!kept.keep(*c));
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
            if !self.state.runs.contains_key(run) && self.state.kept.remove(run).is_some() {
                self.tracks_aside = TouchedTracks::All;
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

    /// Whether `call` puts an item or a map segment on a clock that an entry kept and nothing knows any more: its run is
    /// gone, and a compact or a trim let go of what was kept of it. False for a clock no entry held ever kept.
    pub(crate) fn puts_on_forgotten_clock(&self, call: &CallOwned) -> bool {
        let is_known = |run: RunId| self.data_in(run).is_some() || self.kept_clocks().contains_key(&run);
        let runs: BTreeSet<RunId> = call.clocks_of_runs().into_iter().filter_map(|c| c.run).collect();
        runs.into_iter()
            .any(|run| !self.state.kept.contains_key(&run) && self.was_kept(run) && !is_known(run))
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
