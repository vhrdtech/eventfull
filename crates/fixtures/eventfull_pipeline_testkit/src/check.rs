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
/// The ways are: on this thread, in short turns with batches of several sizes, and in `program` where there is one. `inputs` says how many tracks each input gets,
/// `on` is the switch of each output. Gives what came out.
///
/// # Panics
///
/// When a job does not run, or two ways differ.
pub fn check_pipeline<G: Group>(
    module: &Module,
    pipeline: &str,
    settings: &G,
    (recording, inputs): (&Recording, &[usize]),
    on: &[bool],
    program: Option<Program<'_>>,
) -> Outcome {
    let request = job(pipeline, settings, (recording, inputs), on);
    let whole = linked(module, &request, recording).unwrap_or_else(|e| panic!("linked: {e}: {e:?}"));
    for (events, samples) in [(1, 1), (7, 100), (64, 4096)] {
        let turns = in_turns(module, &request, recording, (events, samples)).unwrap_or_else(|e| panic!("in turns: {e}: {e:?}"));
        assert_eq!(turns, whole, "batches of {events} items and {samples} samples give something else");
    }
    if let Some(program) = program {
        let remote = in_program(program, &request, recording).unwrap_or_else(|e| panic!("as a program: {e}: {e:?}"));
        assert_eq!(remote, whole, "the program gives something else");
    }
    whole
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
