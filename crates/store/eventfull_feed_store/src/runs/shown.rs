//! Which outputs are shown: some take the place of others, and one that nobody needs is hidden.
//!
//! Every entry is one of the machine, so no Undo of a person steps on it. Where a person showed the run that goes, that
//! step is taken back as a whole, and their next Undo is of the step before it.

use std::convert::Infallible;

use eventfull_core::{
    Actor, ActorId, CallOwned, ClockSpan, EntryRef, FactRef, Layer, Pin, ProjectId, ProjectState, PutOwned, Revert, RunId, RunOnly,
    RunState, Shows, TrackId, Unpin, WithdrawOwned,
};
use eventfull_feed::RunsError;
use eventfull_store::describe::track_def_id;
use eventfull_store::{CallMadeError, Store, StoreError};
use exact_units::Bytes;

use super::runs;

/// Who makes the entries: the store's own actor, which is no person.
const MACHINE: Actor = Actor { id: ActorId(u64::from_be_bytes(*b"evfstore")), session: 0 };

/// Shows the runs `new`, the parts of one output with the oldest first, where a run of `old` is shown, then hides `old`.
pub(super) fn replace(store: &Store, old: &[RunId], new: &[RunId]) -> Result<(), RunsError> {
    if old.iter().any(|run| new.contains(run)) {
        return Err(runs("a run does not take its own place"));
    }
    let Some(last) = new.last() else {
        return Err(runs("there is no new output"));
    };
    let state = store.project().state();
    for run in new {
        let part = known(&state, *run)?;
        // a part before the last one was cut short where the next goes on
        if !part.is_closed() || part.hidden || (run == last && part.ended_aborted()) {
            return Err(runs("the new output is not whole, so the old one stays"));
        }
    }
    let mut going = Vec::with_capacity(old.len());
    for run in old {
        if !known(&state, *run)?.hidden && !going.contains(run) {
            may_go(store, &state, *run)?;
            going.push(*run);
        }
    }
    change(store, |changes| {
        changes.show_instead(&state, &going, new)?;
        going.iter().try_for_each(|run| changes.hide(&state, *run))
    })
}

/// Hides `run`, ended first where nobody ended it.
pub(super) fn take_back(store: &Store, run: RunId) -> Result<(), RunsError> {
    let state = store.project().state();
    if known(&state, run)?.hidden {
        return Ok(());
    }
    may_go(store, &state, run)?;
    change(store, |changes| changes.hide(&state, run))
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

/// Makes all the calls of `make`, or none: after a refusal those made before are taken back, the newest first.
fn change(store: &Store, make: impl FnOnce(&mut Changes<'_>) -> Result<(), StoreError>) -> Result<(), RunsError> {
    let mut changes = Changes { store, made: Vec::new() };
    let Err(error) = make(&mut changes) else {
        return Ok(());
    };
    let mut made = changes.made.into_iter().rev();
    match made.try_for_each(|of| store.call_as(MACHINE, CallOwned::Revert(Revert { of })).map(drop)) {
        Ok(()) => Err(runs(error)),
        Err(stuck) => Err(runs(format!("{error}; what was changed before cannot be taken back: {stuck}"))),
    }
}

/// A run over a track, as a put or a pin shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shown {
    run: RunId,
    range: Option<ClockSpan>,
    /// The project that holds the run, where it is another
    from: Option<ProjectId>,
}

impl Shown {
    fn of(layer: &Layer) -> Self {
        Self { run: layer.run, range: layer.range, from: layer.source.from }
    }
}

/// A part of the new output that has the track, and the span of its items there.
type Part = (RunId, Option<ClockSpan>);

/// The entries of one change.
struct Changes<'a> {
    store: &'a Store,
    /// Those to take back when a later one is refused
    made: Vec<EntryRef>,
}

impl Changes<'_> {
    fn call(&mut self, call: CallOwned) -> Result<(), StoreError> {
        self.made.push(self.store.call_as(MACHINE, call)?);
        Ok(())
    }

    /// Shows `new` over each track where a run of `old` is shown, at its place among the layers: what lies above it, such
    /// as a correction by a person, is shown again above the new output. Where another run hides `old`, nothing changes.
    fn show_instead(&mut self, state: &ProjectState, old: &[RunId], new: &[RunId]) -> Result<(), StoreError> {
        let shown = state
            .puts
            .iter()
            .filter(|(at, _)| old.contains(&at.run))
            .flat_map(|(_, put)| put.tracks.iter().copied());
        let pinned = state.pins.keys().filter(|(_, run)| old.contains(run)).map(|(track, _)| *track);
        let mut tracks: Vec<TrackId> = shown.chain(pinned).collect();
        tracks.sort_unstable();
        tracks.dedup();
        // tracks with the same layers share their puts
        let mut puts: Vec<(Vec<Shown>, Vec<TrackId>)> = Vec::new();
        let mut pins = Vec::new();
        for track in tracks {
            let parts = self.parts(state, new, track)?;
            if parts.is_empty() {
                continue;
            }
            let mut layers = self.store.stack(track);
            layers.retain(|layer| layer.is_own() && layer.hidden_by.is_none());
            let (put, pinned): (Vec<Layer>, Vec<Layer>) = layers.into_iter().partition(|layer| layer.put().is_some());
            let again = instead(&put, old, new, &parts);
            match puts.iter_mut().find(|(layers, _)| *layers == again) {
                Some((_, tracks)) => tracks.push(track),
                None => puts.push((again, vec![track])),
            }
            pins.push((track, instead(&pinned, old, new, &parts)));
        }
        for (layers, tracks) in puts {
            for layer in layers {
                self.put(layer, &tracks)?;
            }
        }
        for (track, layers) in pins {
            self.pin(track, &layers, new)?;
        }
        Ok(())
    }

    /// The runs of `new` that have `track`. Of several only those with items there, each with the span it takes.
    fn parts(&self, state: &ProjectState, new: &[RunId], track: TrackId) -> Result<Vec<Part>, StoreError> {
        let has = |run: &&RunId| state.runs.get(run).is_some_and(|r| r.tracks.contains(&track));
        let having: Vec<RunId> = new.iter().filter(has).copied().collect();
        let [first, _, ..] = having[..] else {
            return Ok(having.into_iter().map(|run| (run, None)).collect());
        };
        let timeline = self.store.timeline()?;
        let mut parts = Vec::with_capacity(having.len());
        for run in having {
            if let Some(span) = timeline.run_extent(run, track)? {
                parts.push((run, Some(span)));
            }
        }
        Ok(if parts.is_empty() { vec![(first, None)] } else { parts })
    }

    /// Puts `layer` over what is on top of `tracks` at that moment: nothing comes between.
    fn put(&mut self, layer: Shown, tracks: &[TrackId]) -> Result<(), StoreError> {
        let made = self.store.call_made_as(MACHINE, |model, _| {
            let mut over: Vec<FactRef> = tracks.iter().flat_map(|track| model.put_tops(*track)).collect();
            over.sort_unstable();
            over.dedup();
            Ok::<_, Infallible>(CallOwned::Put(PutOwned {
                run: layer.run,
                tracks: tracks.to_vec(),
                range: layer.range,
                over,
                from: layer.from,
                withheld: false,
            }))
        });
        self.made.push(made.map_err(|error| match error {
            CallMadeError::Maker(never) => match never {},
            CallMadeError::Store(error) => error,
        })?);
        Ok(())
    }

    /// Pins `layers` over `track` in their order. A run has one pin on a track, so one that is there makes room first.
    fn pin(&mut self, track: TrackId, layers: &[Shown], new: &[RunId]) -> Result<(), StoreError> {
        for (at, layer) in layers.iter().enumerate() {
            if new.contains(&layer.run) && layers.iter().take(at).any(|before| before.run == layer.run) {
                continue;
            }
            // a new part over several ranges of the old one is pinned over all of them together
            let ranges = layers.iter().filter(|other| other.run == layer.run).map(|other| other.range);
            let range = ranges.reduce(hull).flatten();
            self.take_pin(track, layer.run)?;
            self.call(CallOwned::Pin(Pin { track, run: layer.run, range }))?;
        }
        Ok(())
    }

    /// Hides `run`, which `state` has: ended, shown nowhere, then hidden.
    fn hide(&mut self, state: &ProjectState, run: RunId) -> Result<(), StoreError> {
        if state.runs.get(&run).is_some_and(|r| !r.is_closed()) {
            // what an open of the project writes about a run that nobody ended: it is so, whatever comes after
            self.store.call_as(MACHINE, CallOwned::Recovered(RunOnly { run }))?;
            self.store.call_as(MACHINE, CallOwned::Closed(RunOnly { run }))?;
        }
        for at in state.puts.keys().filter(|at| at.run == run) {
            self.take_put(*at)?;
        }
        for (track, _) in state.pins.keys().filter(|(_, pinned)| *pinned == run) {
            self.take_pin(*track, run)?;
        }
        self.call(CallOwned::DeleteRun(RunOnly { run }))
    }

    /// Takes put `at` back as a whole, or what is left of it where a later entry changed it.
    ///
    /// A withdrawal alone would leave the put of a person as their next Undo, which would then be refused for good.
    fn take_put(&mut self, at: FactRef) -> Result<(), StoreError> {
        // a store that fails says so again with the withdrawal
        drop(self.call(CallOwned::Revert(Revert { of: EntryRef::Fact(at) })));
        let left = self.store.project().state().puts.get(&at).cloned();
        match left {
            Some(put) => self.call(CallOwned::Withdraw(WithdrawOwned { put: at, tracks: put.tracks.into_iter().collect() })),
            None => Ok(()),
        }
    }

    /// Takes the pin of `run` over `track` back, and each earlier one that comes back with it.
    fn take_pin(&mut self, track: TrackId, run: RunId) -> Result<(), StoreError> {
        loop {
            let made = self.store.stack(track).into_iter().find_map(|layer| match layer.by {
                Shows::Pin(at) if layer.run == run && layer.is_own() => Some(at),
                _ => None,
            });
            let Some(of) = made else { return Ok(()) };
            // each turn takes one more pin out of force, so there is a last one
            let is_pin = matches!(self.store.project().call_of(of), Some(CallOwned::Pin(_)));
            if !is_pin || self.call(CallOwned::Revert(Revert { of })).is_err() {
                return self.call(CallOwned::Unpin(Unpin { track, run }));
            }
        }
    }
}

/// What is to be shown instead of `layers`, oldest first, from the lowest one of a run of `old` on; nothing where there is
/// none. `parts` of `new` come in its place.
fn instead(layers: &[Layer], old: &[RunId], new: &[RunId], parts: &[Part]) -> Vec<Shown> {
    let is_old = |layer: &&Layer| old.contains(&layer.run);
    let from = layers.iter().skip_while(|layer| !is_old(layer));
    let mut ranges: Vec<Option<ClockSpan>> = Vec::new();
    for layer in from.clone().filter(is_old) {
        if !ranges.contains(&layer.range) {
            ranges.push(layer.range);
        }
    }
    if ranges.contains(&None) {
        ranges = vec![None];
    }
    let fresh = ranges.into_iter().flat_map(|range| over(range, parts));
    let above = from.filter(|layer| !is_old(layer) && !new.contains(&layer.run)).map(Shown::of);
    fresh.chain(above).collect()
}

/// `parts` over `range`. Each but the first is put over its own span, as one without a range would hide those before it.
fn over(range: Option<ClockSpan>, parts: &[Part]) -> Vec<Shown> {
    let part = |run, range| Shown { run, range, from: None };
    let Some((&(first, _), more)) = parts.split_first() else {
        return Vec::new();
    };
    let Some(range) = range else {
        let more = more.iter().map(|(run, span)| part(*run, *span));
        return std::iter::once(part(first, None)).chain(more).collect();
    };
    if more.is_empty() {
        return vec![part(first, Some(range))];
    }
    let mut shown: Vec<Shown> = parts.iter().filter_map(|(run, span)| Some(part(*run, Some(within(range, (*span)?)?)))).collect();
    if shown.is_empty() {
        // none has items there, and the old one goes
        shown.push(part(first, Some(range)));
    }
    shown
}

/// What of `span` lies in `range`; all of it where they count different clocks, so nothing is left out.
fn within(range: ClockSpan, span: ClockSpan) -> Option<ClockSpan> {
    if range.clock != span.clock {
        return Some(span);
    }
    let both = range.span.intersect(span.span).filter(|both| !both.is_instant())?;
    Some(ClockSpan { span: both, ..span })
}

/// Both ranges together; None, everything, where one is or where they count different clocks.
fn hull(a: Option<ClockSpan>, b: Option<ClockSpan>) -> Option<ClockSpan> {
    let (a, b) = a.zip(b).filter(|(a, b)| a.clock == b.clock)?;
    Some(ClockSpan { span: a.span.hull(b.span), ..a })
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
