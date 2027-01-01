//! The same job in every place.

use std::future::poll_fn;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eventfull_core::RunId;
use eventfull_feed::Runs as _;
use eventfull_feed_api::{HowOwned, Position};
use eventfull_feed_store::StoreRuns;
use eventfull_pipeline::{Control, Group, Module};
use eventfull_pipeline_api::RequestOwned;
use eventfull_pipeline_client::PipelineProgram;
use eventfull_pipeline_host::{HostError, Linked, Remote, offered};
use eventfull_program_testkit::Bench;
use eventfull_store::Store;
use futures_lite::future::block_on;

use crate::held::{Held, held};
use crate::tape::{Recording, output, stored};

/// The module as a program, for [check_pipeline]: `env!("CARGO_BIN_EXE_...")` of both.
#[derive(Debug, Clone, Copy)]
pub struct Program<'a> {
    /// The program of the module.
    pub module: &'a str,
    /// A program whose `main` is `eventfull_program_testkit::relay`.
    pub relay: &'a str,
}

/// How a job ended, and all that came out, by the labels of the tracks.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    /// How it ended.
    pub how: HowOwned,
    /// The tracks.
    pub tracks: Vec<Held>,
}

impl Outcome {
    /// The track with the label `label`.
    ///
    /// # Panics
    ///
    /// When there is none.
    pub fn track(&self, label: &str) -> &Held {
        let found = self.tracks.iter().find(|track| track.def.label == label);
        found.unwrap_or_else(|| panic!("no track {label:?} came out"))
    }
}

/// Checks that `pipeline` of `module` gives the same over `recording` in every way it can run.
///
/// The ways are: on this thread, twice; in short turns with batches of several sizes; and in `program` where there is one.
/// The same is checked of copies of the recording that miss items at seeded places, in batches of one and of a few. Where
/// the job over the whole recording finishes, so does that over a copy.
///
/// A job stopped after a turn ends as cancelled and puts out nothing that the whole job does not: so for every turn, or
/// evenly spread ones of a job of more than [STOPS_MAX].
///
/// `inputs` says how many tracks each input gets, `on` is the switch of each output. Gives what came out of the whole
/// recording.
///
/// # Panics
///
/// When a job does not run, or two ways differ. The sentence says what the pipeline does wrong, and the first difference.
pub fn check_pipeline<G: Group>(
    module: &Module,
    pipeline: &str,
    settings: &G,
    (recording, inputs): (&Recording, &[usize]),
    on: &[bool],
    program: Option<Program<'_>>,
) -> Outcome {
    let request = job(pipeline, settings, (recording, inputs), on);
    let whole = same_everywhere(module, &request, recording, &BATCHES, program).unwrap_or_else(|why| panic!("{why}"));
    for seed in GAP_SEEDS {
        let gappy = recording.with_gaps(seed);
        let request = job(pipeline, settings, (&gappy, inputs), on);
        let same = same_everywhere(module, &request, &gappy, &BATCHES[..2], program);
        let same = same.unwrap_or_else(|why| panic!("with items missing (seed {seed}): {why}"));
        assert!(
            whole.how != HowOwned::Finished || same.how == HowOwned::Finished,
            "with items missing (seed {seed}): the pipeline cannot go on after a gap, it ends as {:?}",
            same.how
        );
    }
    stopped_anywhere(module, &request, recording, &whole).unwrap_or_else(|why| panic!("{why}"));
    whole
}

/// The sizes of the batches tried, in items and in samples.
const BATCHES: [(usize, usize); 3] = [(1, 1), (7, 100), (64, 4096)];
/// What chooses the items that are missing.
const GAP_SEEDS: [u64; 2] = [1, 2];
/// The most turns after which a job is stopped, each in a run of its own.
pub const STOPS_MAX: usize = 64;

/// What the job puts out, the same in every way it runs; else what the pipeline does wrong.
fn same_everywhere(
    module: &Module,
    request: &RequestOwned,
    recording: &Recording,
    batches: &[(usize, usize)],
    program: Option<Program<'_>>,
) -> Result<Outcome, String> {
    let whole = linked(module, request, recording).map_err(|e| format!("linked: {e}: {e:?}"))?;
    let again = linked(module, request, recording).map_err(|e| format!("linked again: {e}: {e:?}"))?;
    if let Some(at) = difference(&again, &whole) {
        return Err(format!(
            "two runs over the same items differ, so the pipeline uses a random number, the time of day or the order of a hash map: {at}"
        ));
    }
    for (events, samples) in batches {
        let turns = in_turns(module, request, recording, (*events, *samples)).map_err(|e| format!("in turns: {e}: {e:?}"))?;
        if let Some(at) = difference(&turns, &whole) {
            return Err(format!(
                "the result depends on how many items a batch has, here at most {events} items or {samples} samples: {at}"
            ));
        }
    }
    if let Some(program) = program {
        let remote = in_program(program, request, recording).map_err(|e| format!("as a program: {e}: {e:?}"))?;
        if let Some(at) = difference(&remote, &whole) {
            return Err(format!("the program gives something else than the same pipeline in the app: {at}"));
        }
    }
    Ok(whole)
}

/// Stops the job after each turn, or says what is wrong with what came out.
fn stopped_anywhere(module: &Module, request: &RequestOwned, recording: &Recording, whole: &Outcome) -> Result<(), String> {
    let batch = BATCHES[2];
    let mut turns = 0;
    in_turns_with(module, request, recording, batch, |turn, _| turns = turn).map_err(|e| format!("in turns: {e}: {e:?}"))?;
    // the job is over after the last turn: nothing is left to stop
    for stop in (1..turns).step_by(turns.div_ceil(STOPS_MAX).max(1)) {
        let stopped = in_turns_with(module, request, recording, batch, |turn, control| {
            if turn == stop {
                control.stop();
            }
        });
        let stopped = stopped.map_err(|e| format!("stopped after turn {stop}: {e}: {e:?}"))?;
        if stopped.how != HowOwned::Cancelled {
            return Err(format!("stopped after turn {stop} of {turns}, the job ends as {:?}", stopped.how));
        }
        if let Some(at) = stray(&stopped, whole) {
            return Err(format!("stopped after turn {stop} of {turns}, the job puts out what the whole one does not: {at}"));
        }
    }
    Ok(())
}

/// The first place where `one` is not `other`.
fn difference(one: &Outcome, other: &Outcome) -> Option<String> {
    if one == other {
        return None;
    }
    if one.how != other.how {
        return Some(format!("it ends as {:?} and as {:?}", one.how, other.how));
    }
    if one.tracks.len() != other.tracks.len() {
        return Some(format!("{} and {} tracks come out", one.tracks.len(), other.tracks.len()));
    }
    let (a, b) = one.tracks.iter().zip(&other.tracks).find(|(a, b)| a != b)?;
    let label = &a.def.label;
    Some(if a.def != b.def {
        format!("track {label:?} is defined as {:?} and as {:?}", a.def, b.def)
    } else if let Some(at) = first_other(&a.items, &b.items) {
        format!("item {at} of track {label:?} is {:?} and {:?}", a.items.get(at), b.items.get(at))
    } else if let Some(signal) = a.signals.keys().chain(b.signals.keys()).copied().find(|n| a.signals.get(n) != b.signals.get(n)) {
        let levels = |of: &Held| of.signals.get(&signal).cloned().unwrap_or_default();
        let (a, b) = (levels(a), levels(b));
        let at = first_other(&a, &b).unwrap_or(0);
        format!("signal {signal} of track {label:?} is {:?} and {:?}", a.get(at), b.get(at))
    } else if a.known_to != b.known_to {
        format!("track {label:?} is known up to {:?} and {:?}", a.known_to, b.known_to)
    } else if a.gaps != b.gaps {
        format!("track {label:?} says it lacks {:?} and {:?}", a.gaps, b.gaps)
    } else {
        let at = first_other(&a.samples, &b.samples)?;
        format!(
            "number {at} of the samples of track {label:?} is {:?} and {:?}",
            a.samples.get(at),
            b.samples.get(at)
        )
    })
}

/// The first index at which two lists differ, one that is longer included.
fn first_other<T: PartialEq>(one: &[T], other: &[T]) -> Option<usize> {
    let same = one.iter().zip(other).take_while(|(a, b)| a == b).count();
    (same < one.len().max(other.len())).then_some(same)
}

/// The first thing in `part` that is not in `whole`, or not in this order.
fn stray(part: &Outcome, whole: &Outcome) -> Option<String> {
    part.tracks.iter().find_map(|track| {
        let label = &track.def.label;
        let Some(of) = whole.tracks.iter().find(|of| of.def == track.def) else {
            return Some(format!("track {label:?}"));
        };
        let item = first_stray(&track.items, &of.items).map(|item| format!("{item:?} of track {label:?}"));
        let level = || {
            let mut signals = track.signals.iter();
            signals.find_map(|(signal, levels)| {
                let stray = first_stray(levels, of.signals.get(signal).map_or(&[], Vec::as_slice))?;
                Some(format!("{stray:?} of signal {signal} of track {label:?}"))
            })
        };
        let item = item.or_else(level);
        item.or_else(|| first_stray(&track.samples, &of.samples).map(|sample| format!("{sample:?} of track {label:?}")))
    })
}

/// The first of `part` that is not in `whole` after those before it.
fn first_stray<'a, T: PartialEq>(part: &'a [T], whole: &[T]) -> Option<&'a T> {
    let mut rest = whole.iter();
    part.iter().find(|item| !rest.any(|of| of == *item))
}

/// The request of `pipeline` over `recording`: `inputs` says how many tracks each input gets, `on` is the switch of each
/// output.
///
/// # Panics
///
/// When the settings are no bytes, or `inputs` are not the tracks of the recording.
pub fn job<G: Group>(pipeline: &str, settings: &G, (recording, inputs): (&Recording, &[usize]), on: &[bool]) -> RequestOwned {
    let settings = if G::ID.is_empty() {
        vec![]
    } else {
        vec![eventfull_module_kit::value(settings).expect("the settings as bytes")]
    };
    RequestOwned {
        pipeline: pipeline.to_owned(),
        settings,
        tracks: offered(&recording.runs(&output()), inputs).unwrap_or_else(|e| panic!("the tracks of the recording: {e}: {e:?}")),
        on: on.to_vec(),
        wait_max: None,
    }
}

/// A job that is over: how it ended, and the store and the run that hold what came out.
struct Done {
    how: HowOwned,
    store: Arc<Store>,
    run: RunId,
    took: Duration,
}

impl Done {
    fn outcome(self) -> Outcome {
        Outcome { how: self.how, tracks: held(&self.store, self.run) }
    }
}

/// Runs the job linked, on this thread, to its end.
///
/// # Errors
///
/// It did not run.
pub fn linked(module: &Module, request: &RequestOwned, recording: &Recording) -> Result<Outcome, HostError> {
    Ok(run_linked(module, request, recording)?.outcome())
}

/// Runs the job linked over the items after `done`, as after a restart that goes on.
///
/// # Errors
///
/// It did not run, or `done` is not of the recording.
pub fn linked_after(module: &Module, request: &RequestOwned, recording: &Recording, done: &[Position]) -> Result<Outcome, HostError> {
    let store = output();
    let runs = recording.runs(&store).after(done)?;
    Ok(run_over(module, request, runs, store)?.outcome())
}

/// The same for a measurement: only how long the job took.
///
/// # Errors
///
/// It did not run.
pub fn time_linked(module: &Module, request: &RequestOwned, recording: &Recording) -> Result<Duration, HostError> {
    Ok(run_linked(module, request, recording)?.took)
}

fn run_linked(module: &Module, request: &RequestOwned, recording: &Recording) -> Result<Done, HostError> {
    let store = output();
    run_over(module, request, recording.runs(&store), store)
}

fn run_over(module: &Module, request: &RequestOwned, runs: StoreRuns, store: Arc<Store>) -> Result<Done, HostError> {
    let started = Instant::now();
    let job = Linked::begin(module, request, runs, move || started.elapsed())?;
    let run = stored(job.run_id());
    let how = job.run()?;
    Ok(Done { how, store, run, took: started.elapsed() })
}

/// Runs the job linked, one batch of at most as many items or samples as `batch` says at each turn, and calls `between`
/// after each turn with the number of turns so far.
///
/// # Errors
///
/// It did not run.
pub fn in_turns_with(
    module: &Module,
    request: &RequestOwned,
    recording: &Recording,
    batch: (usize, usize),
    mut between: impl FnMut(usize, &Control),
) -> Result<Outcome, HostError> {
    let store = output();
    let job = Linked::begin(module, request, recording.runs(&store), || Duration::ZERO)?;
    let mut job = job.with_batch_max(batch.0, batch.1);
    let (run, control) = (stored(job.run_id()), job.control().clone());
    let mut turns = 0;
    let how = block_on(poll_fn(|cx| {
        let polled = job.poll_for(cx, Duration::ZERO);
        turns += 1;
        between(turns, &control);
        polled
    }))?;
    Ok(Outcome { how, tracks: held(&store, run) })
}

/// Runs the job linked, one batch of at most so many items or samples at each turn.
///
/// # Errors
///
/// It did not run.
pub fn in_turns(module: &Module, request: &RequestOwned, recording: &Recording, batch: (usize, usize)) -> Result<Outcome, HostError> {
    in_turns_with(module, request, recording, batch, |_, _| {})
}

/// Runs the job in the program, confined as an app does it.
///
/// # Errors
///
/// It did not run.
pub fn in_program(program: Program<'_>, request: &RequestOwned, recording: &Recording) -> Result<Outcome, HostError> {
    let bench = Bench::new(program.module, program.relay, PipelineProgram::start);
    let done = run_in(&bench, request, recording);
    bench.end(PipelineProgram::end);
    Ok(done?.outcome())
}

/// Runs the job in a program that was started, for a measurement: only how long the job took.
///
/// # Errors
///
/// It did not run.
pub fn time_in(bench: &Bench<PipelineProgram>, request: &RequestOwned, recording: &Recording) -> Result<Duration, HostError> {
    Ok(run_in(bench, request, recording)?.took)
}

fn run_in(bench: &Bench<PipelineProgram>, request: &RequestOwned, recording: &Recording) -> Result<Done, HostError> {
    let store = output();
    let started = Instant::now();
    let (run, how) = bench.run(async |program: &PipelineProgram| {
        let job = Box::pin(Remote::begin(program, request, recording.runs(&store))).await?;
        let run = stored(job.run_id());
        Ok::<_, HostError>((run, job.run().await?))
    })?;
    Ok(Done { how, store, run, took: started.elapsed() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_in_order_has_nothing_stray() {
        assert_eq!(first_stray(&[1, 3], &[1, 2, 3]), None);
        assert_eq!(first_stray::<u8>(&[], &[]), None);
    }

    #[test]
    fn what_the_whole_lacks_is_stray_and_so_is_another_order_or_one_more() {
        assert_eq!(first_stray(&[1, 4], &[1, 2, 3]), Some(&4));
        assert_eq!(first_stray(&[3, 1], &[1, 2, 3]), Some(&1));
        assert_eq!(first_stray(&[2, 2], &[1, 2, 3]), Some(&2));
    }

    #[test]
    fn lists_differ_where_one_is_over() {
        assert_eq!(first_other(&[1, 2], &[1, 2]), None);
        assert_eq!(first_other(&[1, 2], &[1]), Some(1));
        assert_eq!(first_other(&[1, 2], &[2, 2]), Some(0));
    }
}
