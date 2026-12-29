//! Runs prepared beside what is shown, and what an import that was cut off left (CORE-259).
//!
//! An import writes its runs kept back ([RunOptions::kept_back](crate::RunOptions::kept_back)), makes a withheld put of each
//! ([Store::prepare_put]), and shows them all with one [ShowPuts](eventfull_core::ShowPuts) made inside
//! [Store::call_made_as], so that it is checked against the project as it is then. A process that ends before that entry
//! leaves runs that nothing ever showed: [Store::never_shown] finds them at the next open.

use std::collections::BTreeSet;
use std::convert::Infallible;

use eventfull_core::{Actor, CallOwned, ClockSpan, EntryRef, FactRef, PutOwned, RunId, TrackId};

use crate::describe::Described;
use crate::error::{RunRefused, StoreError};
use crate::store::{Aborted, Store};

/// A put to be made withheld: a run over its tracks, shown once a [ShowPuts](eventfull_core::ShowPuts) names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedPut {
    pub run: RunId,
    pub tracks: Vec<TrackId>,
    /// The part of the run it will show; all it holds when none
    pub range: Option<ClockSpan>,
    /// Puts made before that it goes over besides the tracks' newest layers: a run's put over those of the copies it lies
    /// beside
    pub over: Vec<FactRef>,
}

impl Store {
    /// Record `put` without showing it, over the tracks' newest layers as they are now. Made by `actor`, a machine's: a
    /// person's next undo would else be this put, with nothing to see. Checked as [Store::put] is, against the layers shown
    /// now, and refused for an unsaved run ([RunRefused::Unsaved]).
    pub fn prepare_put(&self, actor: Actor, put: PreparedPut, aborted: Aborted) -> Result<FactRef, StoreError> {
        let PreparedPut { run, tracks, range, over } = put;
        if self.is_unsaved(run) {
            return Err(StoreError::Runs(RunRefused::Unsaved { run }));
        }
        self.inner.check_put(run, &tracks, range, aborted, None)?;
        let made = self.call_made_as(actor, |model, _| {
            let tops = tracks.iter().flat_map(|t| model.put_tops(*t));
            let over: BTreeSet<FactRef> = tops.chain(over).collect();
            Ok::<_, Infallible>(CallOwned::Put(PutOwned {
                run,
                tracks,
                range,
                over: over.into_iter().collect(),
                from: None,
                withheld: true,
            }))
        });
        match made {
            Ok(EntryRef::Fact(at)) => Ok(at),
            Ok(EntryRef::Project(_)) => unreachable!("a put is a call about its run, on its facts track"),
            Err(crate::CallMadeError::Store(e)) => Err(e),
            Err(crate::CallMadeError::Maker(never)) => match never {},
        }
    }

    /// The project's own runs that no put ever showed and whose definitions `is_of` takes, in the order they began: what
    /// an import that was cut off left, when `is_of` looks for its mark. A run counts as shown once a plain put or a
    /// [ShowPuts](eventfull_core::ShowPuts) named it, in force or not: an undone import is not among them, as a redo needs
    /// its runs. Left out too are a run with a writer, a hidden or removed one, one that is pinned or that a path names,
    /// and one whose definitions don't read.
    ///
    /// An import still under way looks the same: ask before one begins. A run found may be unclosed.
    ///
    /// # Errors
    ///
    /// [Refused::SlotsLeftOut](crate::Refused::SlotsLeftOut) where the open left out slots of the state, which may be the
    /// put that showed a run.
    pub fn never_shown(&self, is_of: impl Fn(&Described) -> bool) -> Result<Vec<RunId>, StoreError> {
        let project = self.project();
        project.inner().no_slot_left_out("a search for runs never shown")?;
        // a writer that just went has its definitions on their way to the pieces, where they are read from now on
        project.flush()?;
        let mut found: Vec<(u64, RunId)> = project.inner().with_model(|m| {
            let used: BTreeSet<RunId> = m.state.pins.keys().map(|(_, run)| *run).chain(m.runs_with_paths().into_keys()).collect();
            let runs = m
                .state
                .runs
                .iter()
                .filter(|(run, r)| !(r.hidden || r.removed || used.contains(run) || m.was_ever_shown(**run)));
            runs.map(|(run, r)| (r.began, *run)).collect()
        });
        found.sort_unstable();
        let own = |run: RunId| project.data_in(run) == Some(project.id()) && !self.has_writer(run);
        let is_of = |run: RunId| self.described(run).is_ok_and(|d| is_of(&d));
        Ok(found.into_iter().map(|(_, run)| run).filter(|run| own(*run) && is_of(*run)).collect())
    }
}
