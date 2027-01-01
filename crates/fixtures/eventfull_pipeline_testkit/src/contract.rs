//! Whether a program keeps the contract of a pipeline module.

use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;
use std::future::poll_fn;
use std::pin::Pin;
use std::task::{Context, Poll, ready};
use std::time::Duration;

use eventfull_feed::{
    Begin, Carrier, FeedReader, News, ReadError, ReadItems, Receiver, Runs as _, SendError, Sender, Source, go_on, wanted,
};
use eventfull_feed_api::{AttachOwned, HowOwned, Limits, RunId};
use eventfull_module_api::{Module as _, Shape, ShapeOwned};
use eventfull_pipeline_api::{
    Breach, CONTRACT, PipelineErrorOwned, PipelineInfoOwned, PipelineModule as _, Pipelines, PipelinesOwned, PlanOwned, PlannedOwned,
    RequestOwned, StatusOwned,
};
use eventfull_pipeline_client::PipelineProgram;
use eventfull_program_testkit::{Bench, check_shape};
use exact_units::{Fixed, Millis};
use shrink_wrap::prelude::*;
use tokio::time::{Instant, Sleep, sleep, timeout};
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, ItemStream, next_item};
use ww_tape::{DescribeOwned, TrackDefOwned, TrackNum};

use crate::check::Program;
use crate::tape::{Recording, output};

/// Longer than any module takes on a busy PC: only one that hangs is silent for so long.
const PATIENCE: Duration = Duration::from_secs(60);
/// The longest a live item waits for others.
const DELAY_MAX: Millis<u32> = Fixed::new(20);
/// The run that comes out: any other than those that go in.
const OUTPUT: RunId = RunId { record: [0xc4; 16], nonce: 1 };
/// A pipeline that no module has.
const NO_PIPELINE: &str = "no_such_pipeline";

/// How a program breaks the contract of a pipeline module.
#[derive(Debug)]
pub enum ModuleFault {
    /// No app accepts what it says about itself.
    Shape(Box<dyn Error + Send + Sync>),
    /// It does not answer a call.
    Call {
        /// The name of the call.
        call: &'static str,
        /// How it failed.
        error: Box<dyn Error + Send + Sync>,
    },
    /// It answers a call as it may not.
    Answer {
        /// The name of the call.
        call: &'static str,
        /// What it was asked with.
        asked: &'static str,
        /// What it answered.
        said: String,
    },
    /// The plan is none that the pipeline can have, by what it says about itself.
    Plan(Breach),
    /// `start` gives another plan than `check`.
    OtherPlan,
    /// A track comes out that was not planned.
    NotPlanned(TrackNum),
    /// A track comes out with another definition than planned.
    OtherTrack(TrackNum),
    /// A planned track does not come out.
    NoTrack(TrackNum),
    /// What comes out breaks the feed's contract, or the feed broke off.
    Feed(Box<ReadError>),
    /// A status is none that the job can have.
    Status(Breach),
    /// Nothing comes.
    Silent {
        /// What was waited for.
        missing: &'static str,
        /// For how long.
        patience: Duration,
    },
    /// Every track ended, and nothing says that nothing follows.
    Unfinished,
}

impl fmt::Display for ModuleFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Shape(error) => write!(f, "no app accepts what the module says about itself: {}", causes(&**error)),
            Self::Call { call, error } => write!(f, "the module does not answer `{call}`: {}", causes(&**error)),
            Self::Answer { call, asked, said } => write!(f, "the module answers `{call}` with {asked}: {said}"),
            Self::Plan(breach) => write!(f, "the plan does not fit what the pipeline says about itself: {breach}"),
            Self::OtherPlan => f.write_str("`start` gives another plan than `check` for the same request"),
            Self::NotPlanned(track) => write!(f, "track {} comes out and was not planned", track.get()),
            Self::OtherTrack(track) => write!(f, "track {} comes out with another definition than planned", track.get()),
            Self::NoTrack(track) => write!(f, "track {} was planned and does not come out", track.get()),
            Self::Feed(error) => f.write_str(&causes(&**error)),
            Self::Status(breach) => write!(f, "a status is not of this job: {breach}"),
            Self::Silent { missing, patience } => write!(f, "the module is silent: no {missing} for {patience:?}"),
            Self::Unfinished => f.write_str("every track ended, and the module does not say that the feed is finished"),
        }
    }
}

impl Error for ModuleFault {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Shape(error) | Self::Call { error, .. } => Some(&**error),
            Self::Plan(breach) | Self::Status(breach) => Some(breach),
            Self::Feed(error) => Some(&**error),
            _ => None,
        }
    }
}

/// `error` and all its causes in one line.
fn causes(error: &(dyn Error + 'static)) -> String {
    let mut all = error.to_string();
    let mut cause = error.source();
    while let Some(error) = cause {
        all.push_str(": ");
        all.push_str(&error.to_string());
        cause = error.source();
    }
    all
}

/// Checks that `program` keeps the contract of a pipeline module, whatever its pipeline makes of the items: with
/// `request` it runs over `recording`. Gives how the job ended.
///
/// - What it says about itself is what an app accepts, and `describe` says the same of the pipeline.
/// - It refuses a pipeline that it does not have, a request with the wrong switches, a switch without a job, and a second
///   job. A stop without a job does nothing.
/// - `check` and `start` give the same plan, and the pipeline can have it.
/// - The tracks that come out are those of the plan, their items are what a feed may carry, and the feed finishes.
/// - It tells a status, and each is one of this job.
///
/// # Panics
///
/// When it does otherwise, with a sentence that says what it did, and when the recording cannot be sent.
pub fn check_module(program: Program<'_>, request: &RequestOwned, recording: &Recording) -> HowOwned {
    let bench = Bench::new(program.module, program.relay, PipelineProgram::start);
    let shape = bench.run(async |program: &PipelineProgram| shape(program).await);
    check_shape(&shape.unwrap_or_else(|fault| panic!("{fault}")));
    let how = bench.run(async |program: &PipelineProgram| Box::pin(job_kept(program, request, recording, PATIENCE)).await);
    let said = bench.program.said();
    bench.end(PipelineProgram::end);
    how.unwrap_or_else(|fault| panic!("{fault}; its log: {said:?}"))
}

/// The same for a program that may break the contract: how it does, as a value. It is silent once nothing comes out for
/// `patience`.
///
/// # Errors
///
/// The first thing that the program does wrong.
///
/// # Panics
///
/// When the program does not start, or the recording cannot be sent.
pub fn module_fault(
    program: Program<'_>,
    request: &RequestOwned,
    recording: &Recording,
    patience: Duration,
) -> Result<HowOwned, ModuleFault> {
    let bench = Bench::new(program.module, program.relay, PipelineProgram::start);
    let how = bench.run(async |program: &PipelineProgram| Box::pin(job_kept(program, request, recording, patience)).await);
    bench.end(PipelineProgram::end);
    how
}

/// Everything up to the end of the job.
async fn job_kept(
    program: &PipelineProgram,
    request: &RequestOwned,
    recording: &Recording,
    patience: Duration,
) -> Result<HowOwned, ModuleFault> {
    let info = described(program, request).await?;
    refusals(program, request).await?;
    let plan = planned(program, request, &info).await?;
    let output = Output {
        info,
        plan,
        request,
        defined: BTreeSet::new(),
        ended: BTreeSet::new(),
        how: HowOwned::Finished,
    };
    Box::pin(fed(program, recording, output, patience)).await
}

fn failed(call: &'static str, error: impl Into<Box<dyn Error + Send + Sync>>) -> ModuleFault {
    ModuleFault::Call { call, error: error.into() }
}

/// The answer of `call`, which the module may not refuse here.
fn given<T>(call: &'static str, answer: Result<T, CallError<PipelineErrorOwned>>) -> Result<T, ModuleFault> {
    answer.map_err(|error| match error.into_api() {
        Ok(refused) => failed(call, refused),
        Err(error) => failed(call, error),
    })
}

/// Checks that the module refuses `call` when it is asked with `asked`, for a reason that is `right`.
fn refused<T: fmt::Debug>(
    call: &'static str,
    asked: &'static str,
    answer: Result<T, CallError<PipelineErrorOwned>>,
    right: impl Fn(&PipelineErrorOwned) -> bool,
) -> Result<(), ModuleFault> {
    let said = match answer.map_err(CallError::into_api) {
        Ok(answer) => format!("{answer:?}"),
        Err(Ok(reason)) if right(&reason) => return Ok(()),
        Err(Ok(reason)) => reason.to_string(),
        Err(Err(error)) => return Err(failed(call, error)),
    };
    Err(ModuleFault::Answer { call, asked, said })
}

/// What the module says about itself.
async fn shape(program: &PipelineProgram) -> Result<ShapeOwned, ModuleFault> {
    let level = program.module();
    level.shape(&CallContext::local()).await.map_err(|e| failed("shape", e))
}

/// The pipeline of `request`, as the shape and `describe` both say it.
async fn described(program: &PipelineProgram, request: &RequestOwned) -> Result<PipelineInfoOwned, ModuleFault> {
    let shape = shape(program).await?;
    let entries = entries(&shape).map_err(ModuleFault::Shape)?;
    let in_shape = entries.pipelines.into_iter().find(|info| info.id == request.pipeline);
    let cx = CallContext::local();
    let answer = program.describe(&cx, request.pipeline.clone(), request.settings.clone()).await;
    let mut listed = given("describe", answer)?.pipelines;
    let wrong = |said| ModuleFault::Answer { call: "describe", asked: "a pipeline of its own", said };
    let (Some(info), true) = (listed.pop(), listed.is_empty()) else {
        return Err(wrong("not one pipeline".to_owned()));
    };
    let Some(in_shape) = in_shape else {
        return Err(wrong(format!("{:?}, which its shape does not have", info.id)));
    };
    if in_shape != info && !in_shape.ports_by_settings {
        return Err(wrong("another description than in its shape".to_owned()));
    }
    Ok(info)
}

/// The pipelines in `shape`, read and checked as an app does it.
fn entries(shape: &ShapeOwned) -> Result<PipelinesOwned, Box<dyn Error + Send + Sync>> {
    let bytes = shape.to_ww_bytes_owned().map_err(|e| format!("it does not write: {e:?}"))?;
    Pipelines::of(&Shape::read(&bytes)?)?;
    let served = shape.serves.iter().find(|served| served.contract.crate_id == CONTRACT.id);
    let about = &served.ok_or("it serves no pipelines")?.about;
    Ok(PipelinesOwned::from_ww_bytes_owned(about).map_err(|e| format!("its pipelines do not read: {e:?}"))?)
}

/// What a module without a job refuses, and that a stop does nothing.
async fn refusals(program: &PipelineProgram, request: &RequestOwned) -> Result<(), ModuleFault> {
    let cx = CallContext::local();
    let unknown = program.describe(&cx, NO_PIPELINE.to_owned(), vec![]).await;
    refused("describe", "a pipeline that it does not have", unknown, |e| *e == PipelineErrorOwned::NoEntry)?;
    let mut wrong = request.clone();
    wrong.on.push(true);
    refused("check", "a switch too many", program.check(&cx, wrong).await, |_| true)?;
    refused("switch", "no job", program.switch(&cx, 0, true).await, |e| *e == PipelineErrorOwned::NoJob)?;
    program.stop(&cx).await.map_err(|e| failed("stop", e))
}

/// Starts the job: its plan.
async fn planned(program: &PipelineProgram, request: &RequestOwned, info: &PipelineInfoOwned) -> Result<PlanOwned, ModuleFault> {
    let cx = CallContext::local();
    let checked = given("check", program.check(&cx, request.clone()).await)?;
    checked.check(info, request).map_err(ModuleFault::Plan)?;
    let plan = given("start", program.start(&cx, request.clone()).await)?;
    plan.check(info, request).map_err(ModuleFault::Plan)?;
    if plan != checked {
        return Err(ModuleFault::OtherPlan);
    }
    let second = program.start(&cx, request.clone()).await;
    refused("start", "a second job", second, |e| *e == PipelineErrorOwned::Busy)?;
    Ok(plan)
}

/// Runs the job over the items of `recording`, and gives how it ended.
async fn fed(program: &PipelineProgram, recording: &Recording, output_of: Output<'_>, patience: Duration) -> Result<HowOwned, ModuleFault> {
    let cx = CallContext::local();
    let runs = recording.runs(&output());
    let inputs = runs.inputs().expect("the tracks of the recording");
    let attach = AttachOwned {
        number: 1,
        inputs: inputs.clone(),
        output: OUTPUT,
        go_on: Vec::new(),
        limits: Limits::DEFAULT,
        delay_max: DELAY_MAX,
    };
    let (answer, carrier) = Box::pin(program.attach(&cx, attach)).await.map_err(|e| failed("attach", e))?;
    let begin = Begin {
        go_on: go_on(&inputs, &answer).map_err(|e| failed("attach", e))?,
        limits: answer.limits,
        delay_max: DELAY_MAX.into(),
        wanted: wanted(&inputs, &answer).map_err(|e| failed("attach", e))?,
    };
    let mut sender = Sender::new(runs.source().expect("the items of the recording"));
    sender.begin(&begin).map_err(|e| failed("attach", e.to_string()))?;
    let mut receiver = Receiver::new(Limits::DEFAULT);
    let input_runs: Vec<RunId> = inputs.iter().map(|input| input.run).collect();
    receiver.begin_output(OUTPUT, &input_runs);
    let feed = Feed {
        sender: Some(sender),
        reader: FeedReader::new(carrier, receiver),
        status: Some(program.status(&cx).await.map_err(|e| failed("status", e))?),
        told: false,
        started: Instant::now(),
        timer: Box::pin(sleep(Duration::ZERO)),
        output: output_of,
    };
    feed.run(patience).await
}

/// Calls `step` until it says that nothing follows. False when it is pending for `patience` before that: the patience counts
/// from the last thing that came.
async fn told_all<E>(patience: Duration, mut step: impl FnMut(&mut Context<'_>) -> Poll<Result<bool, E>>) -> Result<bool, E> {
    loop {
        match timeout(patience, poll_fn(&mut step)).await {
            Err(_) => return Ok(false),
            Ok(goes_on) => {
                if !goes_on? {
                    return Ok(true);
                }
            }
        }
    }
}

/// Looks at how the sending of the inputs ended. Where the link broke, the reader says it: a pipeline may end before its
/// input does.
///
/// # Panics
///
/// When the recording itself cannot be sent, which is no fault of the module.
fn went_in<E: Error + 'static>(sent: Result<(), SendError<E>>) {
    if let Err(error @ (SendError::Source(_) | SendError::Supply(_))) = sent {
        panic!("the recording cannot go into the module: {}", causes(&error));
    }
}

/// The feed of a job at work, and its status.
struct Feed<'a, C, S: Source> {
    /// None once all went in, or the module takes no more
    sender: Option<Sender<S>>,
    reader: FeedReader<C>,
    /// None once the module closed it
    status: Option<ItemStream<StatusOwned>>,
    /// A status came
    told: bool,
    started: Instant,
    timer: Pin<Box<Sleep>>,
    output: Output<'a>,
}

impl<C: Carrier, S: Source<Error: Error + 'static>> Feed<'_, C, S> {
    async fn run(mut self, patience: Duration) -> Result<HowOwned, ModuleFault> {
        if !told_all(patience, |cx| self.poll_take(cx)).await? {
            return Err(if self.output.is_ended() {
                ModuleFault::Unfinished
            } else {
                ModuleFault::Silent { missing: "item and no end", patience }
            });
        }
        let how = self.output.finished()?;
        if !self.told {
            let silent = ModuleFault::Silent { missing: "status", patience };
            let Some(status) = &mut self.status else { return Err(silent) };
            let Ok(Some(Ok(status))) = timeout(patience, next_item(status)).await else {
                return Err(silent);
            };
            status.check(self.output.request).map_err(ModuleFault::Status)?;
        }
        Ok(how)
    }

    /// Takes the next of what comes out. False once the module says that nothing follows.
    fn poll_take(&mut self, cx: &mut Context<'_>) -> Poll<Result<bool, ModuleFault>> {
        let Some(news) = ready!(self.poll(cx))? else {
            return Poll::Ready(Ok(false));
        };
        self.output.take(news)?;
        Poll::Ready(Ok(true))
    }

    /// The next of what comes out. None once the module says that nothing follows.
    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<Result<Option<News>, ModuleFault>> {
        loop {
            self.poll_status(cx)?;
            if let Some(sender) = &mut self.sender
                && let Poll::Ready(sent) = sender.poll_send(cx, self.started.elapsed(), self.reader.carrier_mut())
            {
                self.sender = None;
                went_in(sent);
            }
            if let Poll::Ready(news) = self.reader.poll_next(cx) {
                return Poll::Ready(news.map_err(|error| match error {
                    ReadError::Broken(_) if self.output.is_ended() => ModuleFault::Unfinished,
                    error => ModuleFault::Feed(Box::new(error)),
                }));
            }
            let Some(at) = self.sender.as_ref().and_then(Sender::wake_at) else {
                return Poll::Pending;
            };
            self.timer.as_mut().reset(self.started + at);
            ready!(self.timer.as_mut().poll(cx));
        }
    }

    /// Checks one status that came.
    fn poll_status(&mut self, cx: &mut Context<'_>) -> Result<(), ModuleFault> {
        let Some(stream) = &mut self.status else { return Ok(()) };
        match stream.as_mut().poll_next(cx) {
            Poll::Pending => {}
            Poll::Ready(Some(Ok(status))) => {
                status.check(self.output.request).map_err(ModuleFault::Status)?;
                self.told = true;
                // there may be more, and the feed is looked at in between
                cx.waker().wake_by_ref();
            }
            Poll::Ready(Some(Err(_)) | None) => self.status = None,
        }
        Ok(())
    }
}

/// Whether nothing is missing but the word that nothing follows: the tracks of the plan are all `defined`, and what is
/// defined has `ended`.
fn all_ended(mut planned: impl Iterator<Item = TrackNum>, defined: &BTreeSet<TrackNum>, ended: &BTreeSet<TrackNum>) -> bool {
    !defined.is_empty() && planned.all(|number| defined.contains(&number)) && defined == ended
}

/// What comes out, against the plan.
struct Output<'a> {
    info: PipelineInfoOwned,
    plan: PlanOwned,
    request: &'a RequestOwned,
    defined: BTreeSet<TrackNum>,
    ended: BTreeSet<TrackNum>,
    how: HowOwned,
}

impl Output<'_> {
    /// Whether every track that was planned came, and all that came have ended.
    fn is_ended(&self) -> bool {
        all_ended(self.plan.tracks.iter().map(|planned| planned.def.number), &self.defined, &self.ended)
    }

    fn take(&mut self, news: News) -> Result<(), ModuleFault> {
        match news {
            News::Define(definition) => {
                if let DescribeOwned::Track(def) = *definition {
                    self.define(&def)?;
                }
            }
            News::End(end) => {
                self.ended.insert(end.track);
                if self.how == HowOwned::Finished {
                    self.how = end.how;
                }
            }
            // the receiver checked them
            _ => {}
        }
        Ok(())
    }

    fn define(&mut self, def: &TrackDefOwned) -> Result<(), ModuleFault> {
        let number = def.number;
        match self.plan.tracks.iter().find(|planned| planned.def.number == number) {
            Some(planned) if planned.def == *def => {}
            Some(_) => return Err(ModuleFault::OtherTrack(number)),
            None if self.plan.more => {
                let outputs = (0..).zip(&self.info.outputs).map(|(output, _)| output);
                let fits = |output| PlannedOwned { output, def: def.clone() }.check(&self.info, self.request).is_ok();
                if !outputs.into_iter().any(fits) {
                    return Err(ModuleFault::NotPlanned(number));
                }
            }
            None => return Err(ModuleFault::NotPlanned(number)),
        }
        self.defined.insert(number);
        Ok(())
    }

    /// How the job ended, once nothing follows.
    fn finished(&self) -> Result<HowOwned, ModuleFault> {
        let mut planned = self.plan.tracks.iter().map(|planned| planned.def.number);
        match planned.find(|number| !self.defined.contains(number)) {
            Some(number) => Err(ModuleFault::NoTrack(number)),
            None => Ok(self.how.clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;

    use tokio::runtime::Builder;

    use super::*;

    #[test]
    fn a_module_is_silent_only_when_nothing_comes_for_the_whole_patience() {
        let patience = Duration::from_secs(60);
        // `count` things, each `apart` after the one before, by a clock that waits for nobody
        let told = |apart: Duration, count: usize| {
            let runtime = Builder::new_current_thread().enable_time().start_paused(true).build().expect("a runtime");
            runtime.block_on(async {
                let (mut timer, mut left) = (Box::pin(sleep(apart)), count);
                let step = |cx: &mut Context<'_>| {
                    ready!(timer.as_mut().poll(cx));
                    timer = Box::pin(sleep(apart));
                    left -= 1;
                    Poll::Ready(Ok::<_, Infallible>(left > 0))
                };
                told_all(patience, step).await.expect("no step fails")
            })
        };
        assert!(told(Duration::from_secs(59), 5), "slow, and longer than the patience in all");
        assert!(!told(Duration::from_secs(61), 5), "nothing comes in time");
    }

    #[test]
    fn a_feed_is_only_unfinished_once_every_planned_track_ended() {
        let tracks = |numbers: &[u32]| numbers.iter().copied().map(TrackNum::new).collect::<BTreeSet<_>>();
        let ended = |defined: &[u32], ended: &[u32]| all_ended(tracks(&[1, 2]).into_iter(), &tracks(defined), &tracks(ended));
        assert!(ended(&[1, 2], &[1, 2]));
        assert!(!ended(&[1], &[1]), "the second did not come yet");
        assert!(!ended(&[1, 2], &[1]));
        assert!(!ended(&[1, 2, 3], &[1, 2]), "one more came and goes on");
        assert!(!ended(&[], &[]));
    }

    #[test]
    #[should_panic(expected = "the recording cannot go into the module: the source of the feed failed")]
    fn a_recording_that_does_not_read_is_no_silence_of_the_module() {
        went_in(Err(SendError::Source(fmt::Error)));
    }

    #[test]
    fn a_module_that_takes_no_more_input_is_right() {
        went_in::<fmt::Error>(Err(SendError::Stopped));
        went_in::<fmt::Error>(Ok(()));
    }
}
