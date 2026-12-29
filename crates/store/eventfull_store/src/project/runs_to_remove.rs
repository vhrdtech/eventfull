//! Which runs a compact removes (CORE-262): every hidden one, or those an app names.
//!
//! A run named is refused by its name when the project still needs it: nothing is removed then. The backfill run of a run is
//! read through that run alone, so the two go together: one named without the other is refused, by the name of both.

use std::collections::{BTreeMap, BTreeSet};

use eventfull_core::{FactRef, ProjectModel, RunId, TrackId};

use crate::error::{RunRefused, StoreError};

/// Why a run named to a compact stays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunNeeded {
    /// A put shows it.
    Shown,
    /// It is pinned on `track`.
    Pinned { track: TrackId },
    /// The value at path `path`, or an older version of it, names it.
    NamedByPath { path: String },
    /// It was never closed. A run whose writer died is recovered first.
    NotClosed,
    /// Its bytes are in the file of project `project`.
    OtherProject { project: eventfull_core::ProjectId },
    /// A compact removed its bytes before.
    Removed,
    /// Its late items are in its backfill run `backfill`, which was not named: name both.
    HasBackfill { backfill: RunId },
    /// It holds the late items of run `of`, which was not named and has its bytes: name both.
    BackfillOf { of: RunId },
}

/// The runs an app names, with what is known of the project's backfill runs.
#[derive(Debug)]
pub(crate) struct NamedRuns {
    runs: BTreeSet<RunId>,
    backfills: Backfills,
}

/// Whose backfill run each run of a project is, of those that hold bytes.
#[derive(Debug, Default)]
pub(crate) struct Backfills {
    /// The runs that read, each with the run whose late items it holds
    pub of: BTreeMap<RunId, Option<RunId>>,
    /// The runs that do not read, each with the run named whose backfill run goes by its id, if one's does
    pub unread: BTreeMap<RunId, Option<RunId>>,
}

/// Which runs a compact is asked to remove.
#[derive(Debug)]
pub(crate) enum Which {
    /// Every hidden run that no version of a path names.
    Hidden,
    /// These and no other.
    Named(NamedRuns),
}

/// The runs a compact removes.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ToRemove {
    pub runs: Vec<RunId>,
    /// Those of them to hide first
    pub hide: Vec<RunId>,
    /// The hidden runs that keep their bytes
    pub kept: Vec<RunId>,
}

impl Which {
    /// Whether no run is named: nothing is asked for.
    pub(crate) fn is_nothing(&self) -> bool {
        matches!(self, Self::Named(named) if named.runs.is_empty())
    }

    /// The runs to remove of the project of `model`; refused where one named is needed.
    pub(crate) fn in_model(&self, model: &ProjectModel) -> Result<ToRemove, StoreError> {
        // the runs of other projects are theirs to compact
        let runs = model.state.runs.iter().filter(|(id, r)| r.hidden && !r.removed && !model.is_foreign(**id));
        let hidden: BTreeSet<RunId> = runs.map(|(id, _)| *id).collect();
        let Self::Named(named) = self else {
            let needed = model.runs_of_paths();
            let (kept, runs) = hidden.into_iter().partition(|id| needed.contains(id));
            return Ok(ToRemove { runs, hide: Vec::new(), kept });
        };
        named.check(model)?;
        let hide = named.runs.iter().filter(|r| !hidden.contains(r)).copied().collect();
        let kept = hidden.iter().filter(|r| !named.runs.contains(r)).copied().collect();
        Ok(ToRemove { runs: named.runs.iter().copied().collect(), hide, kept })
    }
}

impl NamedRuns {
    pub(crate) fn new(runs: &[RunId], backfills: Backfills) -> Self {
        Self { runs: runs.iter().copied().collect(), backfills }
    }

    /// Refused by the name of the first run the project of `model` still needs.
    fn check(&self, model: &ProjectModel) -> Result<(), StoreError> {
        if self.runs.is_empty() {
            return Ok(());
        }
        let paths = model.runs_with_paths();
        let pins: BTreeMap<RunId, TrackId> = model.state.pins.keys().map(|(track, run)| (*run, *track)).collect();
        for &run in &self.runs {
            let refused = |why| Err(StoreError::Runs(RunRefused::Needed { run, why }));
            let Some(state) = model.state.runs.get(&run) else {
                return Err(StoreError::Runs(RunRefused::NotFound { run }));
            };
            if model.is_foreign(run) {
                let Some(project) = model.data_in(run) else {
                    return Err(StoreError::Runs(RunRefused::NotFound { run }));
                };
                return refused(RunNeeded::OtherProject { project });
            }
            if state.removed {
                return refused(RunNeeded::Removed);
            }
            if !state.is_closed() {
                return refused(RunNeeded::NotClosed);
            }
            if model
                .state
                .puts
                .range(FactRef { run, ordinal: 0 }..=FactRef { run, ordinal: u64::MAX })
                .next()
                .is_some()
            {
                return refused(RunNeeded::Shown);
            }
            if let Some(&track) = pins.get(&run) {
                return refused(RunNeeded::Pinned { track });
            }
            if let Some(path) = paths.get(&run) {
                return refused(RunNeeded::NamedByPath { path: (*path).to_owned() });
            }
        }
        self.check_backfills(model)
    }

    /// Refused where a run and its backfill run are not both named.
    fn check_backfills(&self, model: &ProjectModel) -> Result<(), StoreError> {
        let refused = |run, why| Err(StoreError::Runs(RunRefused::Needed { run, why }));
        let has_bytes = |run: RunId| model.state.runs.get(&run).is_some_and(|r| !r.removed);
        for (&run, state) in model.state.runs.iter().filter(|(id, r)| !r.removed && !model.is_foreign(**id)) {
            let named = self.runs.contains(&run);
            let of = self.backfills.of.get(&run).or_else(|| self.backfills.unread.get(&run).filter(|of| of.is_some()));
            match of {
                Some(Some(of)) if named && !self.runs.contains(of) && has_bytes(*of) => {
                    return refused(run, RunNeeded::BackfillOf { of: *of });
                }
                Some(Some(of)) if !named && self.runs.contains(of) => {
                    return refused(*of, RunNeeded::HasBackfill { backfill: run });
                }
                Some(_) => {}
                // whether another run shows its items can't be told: only a hidden one is known to be wanted no more
                None if self.backfills.unread.contains_key(&run) => {
                    if named && !state.hidden {
                        return Err(StoreError::Runs(RunRefused::Unreadable { run }));
                    }
                }
                // begun or closed since the project's runs were looked at
                None => return Err(StoreError::Runs(RunRefused::Writing { run })),
            }
        }
        Ok(())
    }
}
