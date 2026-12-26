//! Which outputs are shown: one takes the place of another, and one that nobody needs is hidden.
//!
//! Every entry is one of the machine, so no Undo of a person steps on it. Where a person showed the run that goes, that
//! step is taken back as a whole, and their next Undo is of the step before it.

use std::collections::BTreeSet;
use std::convert::Infallible;
use std::error::Error;

use eventfull_core::{
    Actor, ActorId, CallOwned, EntryRef, FactRef, Pin, ProjectState, PutOwned, Revert, RunId, RunOnly, RunState, Shows, TrackId, Unpin,
    WithdrawOwned,
};
use eventfull_feed::RunsError;
use eventfull_store::describe::track_def_id;
use eventfull_store::{Store, StoreError};
use exact_units::Bytes;

use super::runs;

/// Who makes the entries: the store's own actor, which is no person.
const MACHINE: Actor = Actor { id: ActorId(u64::from_be_bytes(*b"evfstore")), session: 0 };

/// Shows `new` where `old` is shown, then hides `old`.
pub(super) fn replace(store: &Store, old: RunId, new: RunId) -> Result<(), RunsError> {
    if old == new {
        return Err(runs("a run does not take its own place"));
    }
    let state = store.project().state();
    let (was, is) = (known(&state, old)?, known(&state, new)?);
    if was.hidden {
        return Ok(());
    }
    if !is.is_closed() || is.ended_aborted() || is.hidden {
        return Err(runs("the new output is not whole, so the old one stays"));
    }
    may_go(store, &state, old)?;
    show_instead(store, &state, (old, new), &is.tracks).map_err(RunsError)?;
    hide(store, &state, old).map_err(runs)
}

/// Hides `run`, ended first where nobody ended it.
pub(super) fn take_back(store: &Store, run: RunId) -> Result<(), RunsError> {
    let state = store.project().state();
    if known(&state, run)?.hidden {
        return Ok(());
    }
    may_go(store, &state, run)?;
    hide(store, &state, run).map_err(runs)
}

fn known(state: &ProjectState, run: RunId) -> Result<&RunState, RunsError> {
    state.runs.get(&run).ok_or_else(|| runs("the store of the outputs has no such run"))
}

/// Refused where the store would not hide `run`: asked before anything changes.
fn may_go(store: &Store, state: &ProjectState, run: RunId) -> Result<(), RunsError> {
    if !known(state, run)?.is_closed() && store.has_writer(run) {
        return Err(runs("the output is still written"));
    }
    if let Some((path, _)) = state.paths.iter().find(|(_, value)| value.runs.contains(&run)) {
        return Err(runs(format!("the output stays: {path} names it")));
    }
    Ok(())
}

/// Puts and pins run `new` wherever `old` is shown and `new`, which has `tracks`, is not yet.
fn show_instead(
    store: &Store,
    state: &ProjectState,
    (old, new): (RunId, RunId),
    tracks: &BTreeSet<TrackId>,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    for (_, put) in state.puts.iter().filter(|(at, _)| at.run == old) {
        let is_there = |track: &TrackId| {
            let mut puts = state.puts.iter().filter(|(at, _)| at.run == new);
            puts.any(|(_, p)| p.range == put.range && p.tracks.contains(track))
        };
        let shown: Vec<TrackId> = put.tracks.iter().filter(|t| tracks.contains(t) && !is_there(t)).copied().collect();
        if shown.is_empty() {
            continue;
        }
        // over what is on top at that moment: nothing comes between
        store.call_made_as(MACHINE, |model, _| {
            let over: BTreeSet<FactRef> = shown.iter().flat_map(|track| model.put_tops(*track)).collect();
            Ok::<_, Infallible>(CallOwned::Put(PutOwned {
                run: new,
                tracks: shown,
                range: put.range,
                over: over.into_iter().collect(),
                from: None,
            }))
        })?;
    }
    for ((track, run), range) in &state.pins {
        if *run == old && tracks.contains(track) && !state.pins.contains_key(&(*track, new)) {
            store.call_as(MACHINE, CallOwned::Pin(Pin { track: *track, run: new, range: *range }))?;
        }
    }
    Ok(())
}

/// Hides `run`, which `state` has: ended, shown nowhere, then hidden.
fn hide(store: &Store, state: &ProjectState, run: RunId) -> Result<(), StoreError> {
    if state.runs.get(&run).is_some_and(|r| !r.is_closed()) {
        // what an open of the project writes about a run that nobody ended
        store.call_as(MACHINE, CallOwned::Recovered(RunOnly { run }))?;
        store.call_as(MACHINE, CallOwned::Closed(RunOnly { run }))?;
    }
    for (at, put) in state.puts.iter().filter(|(at, _)| at.run == run) {
        let tracks = put.tracks.iter().copied().collect();
        let withdraw = CallOwned::Withdraw(WithdrawOwned { put: *at, tracks });
        take_off(store, Some(EntryRef::Fact(*at)), withdraw)?;
    }
    for (track, _) in state.pins.keys().filter(|(_, pinned)| *pinned == run) {
        let made = store.layers(*track).into_iter().filter(|layer| layer.run == run).find_map(|layer| match layer.by {
            Shows::Pin(at) => Some(at),
            Shows::Put(_) => None,
        });
        take_off(store, made, CallOwned::Unpin(Unpin { track: *track, run }))?;
    }
    store.call_as(MACHINE, CallOwned::DeleteRun(RunOnly { run })).map(drop)
}

/// Takes back the entry `made` as a whole, or makes the call `otherwise` where a later one changed the same.
///
/// A withdrawal alone would leave the entry of a person as their next Undo, which would then be refused for good.
fn take_off(store: &Store, made: Option<EntryRef>, otherwise: CallOwned) -> Result<(), StoreError> {
    if let Some(of) = made
        && store.call_as(MACHINE, CallOwned::Revert(Revert { of })).is_ok()
    {
        return Ok(());
    }
    // a store that fails says so again here
    store.call_as(MACHINE, otherwise).map(drop)
}

/// What the hidden runs in the file of `store` take that no compact removed.
pub(super) fn hidden_bytes(store: &Store) -> Result<Bytes<u64>, StoreError> {
    let project = store.project();
    let mut all = 0_u64;
    for (run, state) in project.state().runs {
        if !state.hidden || state.removed || project.data_in(run) != Some(project.id()) {
            continue;
        }
        let held = store.read_run(run)?;
        for def in store.described(run)?.tracks.values() {
            let track = track_def_id(def);
            // of a pruned track nothing but its head is left
            if state.pruned.contains_key(&track) {
                continue;
            }
            let bytes = held.track_bytes(track)?;
            all = all.saturating_add(bytes.disk.unwrap_or(bytes.ram()));
        }
    }
    Ok(Bytes::new(all))
}
