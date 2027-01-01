//! A job as a judge of its inputs (CORE-277): what its outputs mark as an error keeps the data around it, and no keep rule lets
//! go of data that the job has not worked off.
//!
//! - The judge's mark follows the marks of the outputs, never the job's word alone: a job says how far it came before what it
//!   made of that is written. An output's item is looked at before its mark is taken, so a stretch is named first.
//! - It stays also before the item a new start would go on at.
//! - The judges stay over the starts of one job, with their marks.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use eventfull_core::{ItemRef, RunId, TrackId};
use eventfull_feed_api::{HowOwned, Position};
use eventfull_store::{AroundItem, AroundJudge, RouteRefused, Store, StoreError};
use eventfull_time::{ClockKey, Tick, TickSpan};
use ww_tape::TrackNum;

use crate::notes::Notes;
use crate::source::StoreTrack;

/// The judges of one job, shared by all its starts.
#[derive(Debug, Default)]
pub(super) struct Judging {
    /// What the readers of the inputs note
    notes: Notes,
    at_work: Mutex<AtWork>,
}

#[derive(Debug, Default)]
struct AtWork {
    has_begun: bool,
    inputs: Vec<InputJudge>,
    /// The output that is written now
    run: Option<RunId>,
    /// Up to when each of its tracks is complete, None until it says so; one that ended is gone
    outputs: BTreeMap<TrackId, Option<Tick>>,
}

#[derive(Debug)]
struct InputJudge {
    number: TrackNum,
    judge: AroundJudge,
    /// Up to when the job had worked it off as it told last
    told: Option<Tick>,
}

/// Up to when every output is complete, on the clock of an input.
enum Complete {
    To(Tick),
    /// One has not said it yet
    NotSaid,
    /// None is on a clock that a map joins to the input's
    NoOutput,
}

impl Judging {
    pub(super) fn notes(&self) -> Notes {
        self.notes.clone()
    }

    /// An output begins: at the first, a judge `name` for each of `tracks`, the live inputs, that a keep rule can let go of.
    pub(super) fn begin(&self, store: &Arc<Store>, tracks: &[StoreTrack], name: &str) -> Result<(), StoreError> {
        let mut work = self.at_work();
        work.run = None;
        work.outputs.clear();
        if work.has_begun {
            for input in &mut work.inputs {
                input.told = None;
                input.judge.resume();
            }
            return Ok(());
        }
        let mut inputs = Vec::new();
        for track in tracks.iter().filter(|t| store.keep_now((t.run, t.id)).is_some()) {
            match store.around_judge((track.run, track.id), name) {
                Ok(judge) => inputs.push(InputJudge { number: track.number, judge, told: None }),
                Err(refused) => {
                    // the job does not begin, so nothing waits for it
                    inputs.into_iter().try_for_each(|input| input.judge.finished())?;
                    return Err(refused);
                }
            }
        }
        work.inputs = inputs;
        work.has_begun = true;
        Ok(())
    }

    /// Output run `run` has `track`, on clock `clock`.
    pub(super) fn defined(&self, (run, track): (RunId, TrackId), clock: ClockKey) -> Result<(), StoreError> {
        let mut work = self.at_work();
        work.run = Some(run);
        work.outputs.entry(track).or_default();
        for input in &mut work.inputs {
            input.judge.on_clock((run, track), clock);
            input.judge.makes((run, track))?;
        }
        Ok(())
    }

    /// `item` of an output was written.
    pub(super) fn item(&self, item: ItemRef, span: TickSpan, flags: u32) -> Result<(), StoreError> {
        let mut work = self.at_work();
        work.inputs.iter_mut().try_for_each(|input| input.judge.item(AroundItem { item, span, flags }))
    }

    /// Every item of output `track` that starts before `until` was written.
    pub(super) fn complete(&self, track: TrackId, until: Tick) {
        if let Some(mark) = self.at_work().outputs.get_mut(&track) {
            *mark = (*mark).max(Some(until));
        }
    }

    /// `items` came too late for output `of`.
    pub(super) fn late(&self, of: (RunId, TrackId), items: u64) {
        self.at_work().inputs.iter_mut().for_each(|input| input.judge.late(of, items));
    }

    /// Nothing comes any more in output `track`.
    pub(super) fn ended(&self, track: TrackId) {
        self.at_work().outputs.remove(&track);
    }

    /// The job has worked its inputs off up to `done`.
    pub(super) fn worked(&self, done: &[Position]) -> Result<(), StoreError> {
        let mut work = self.at_work();
        let AtWork { inputs, run, outputs, .. } = &mut *work;
        for input in inputs {
            let Some(at) = done.iter().find(|at| at.track == input.number) else {
                continue;
            };
            let Some(now) = at.known_to.or_else(|| self.notes.until(at.track, at.next_item)) else {
                continue;
            };
            let before = input.told.replace(now);
            let to = match complete(&mut input.judge, *run, outputs)? {
                Complete::To(tick) => Some(tick.min(now)),
                Complete::NotSaid => None,
                // what it told the last time is written by now, if anything came out
                Complete::NoOutput => before.map(|before| before.min(now)),
            };
            if let Some(to) = to {
                input.judge.passed(to)?;
            }
        }
        Ok(())
    }

    /// The job is over and is not started again. One that failed leaves its judges as hung: what it did not work off waits for the
    /// next job of its name.
    pub(super) fn over(&self, how: &HowOwned) -> Result<(), StoreError> {
        let inputs = std::mem::take(&mut *self.at_work()).inputs;
        let is_done = matches!(how, HowOwned::Finished | HowOwned::Cancelled);
        let mut all = Ok(());
        for InputJudge { mut judge, .. } in inputs {
            let one = if is_done { judge.finished() } else { judge.name_all() };
            all = all.and(one);
        }
        all
    }

    /// What is held is whole after each change, also where a panic held it.
    fn at_work(&self) -> MutexGuard<'_, AtWork> {
        self.at_work.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Up to when all of `outputs` of `run` are complete, on the clock that `judge` keeps data on.
fn complete(judge: &mut AroundJudge, run: Option<RunId>, outputs: &BTreeMap<TrackId, Option<Tick>>) -> Result<Complete, StoreError> {
    let mut to: Option<Tick> = None;
    for (track, mark) in run.into_iter().flat_map(|run| outputs.iter().map(move |(track, mark)| ((run, *track), *mark))) {
        match judge.place(track, mark.unwrap_or(Tick(0))) {
            Err(StoreError::NoRoute(RouteRefused::NoPath { .. })) => {}
            // the map does not reach there, or the output said nothing yet
            Err(StoreError::NoRoute(_)) => return Ok(Complete::NotSaid),
            Err(e) => return Err(e),
            Ok(_) if mark.is_none() => return Ok(Complete::NotSaid),
            Ok(at) => to = Some(to.map_or(at, |to| to.min(at))),
        }
    }
    Ok(to.map_or(Complete::NoOutput, Complete::To))
}
