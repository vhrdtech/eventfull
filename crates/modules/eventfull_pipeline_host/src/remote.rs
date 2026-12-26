//! A pipeline in a program of its own.

use std::future::poll_fn;
use std::sync::Arc;
use std::task::{Context, Poll, ready};
use std::time::Duration;

use eventfull_feed::{Begin, FeedReader, Pump, PumpError, Receiver, Runs, SendError, Sender, go_on};
use eventfull_feed_api::{AttachOwned, AttachedOwned, HowOwned, Input, Limits, RunId};
use eventfull_module_host::feed::HostCarrier;
use eventfull_pipeline_api::{PipelineErrorOwned, PipelineInfoOwned, PipelineModule, PlanOwned, RequestOwned};
use eventfull_pipeline_client::PipelineProgram;
use exact_units::Millis;
use wire_weaver::CallContext;
use wire_weaver::call::CallError;

use crate::ends::{Earlier, Ends};
use crate::job::timer::{Alarm, Timer, TokioTimer};
use crate::job::why;
use crate::{HostError, Policy, keep_looks, same_tracks};

/// How long the output is still read after the link takes no more input: the program may have said its last already.
const REST_MAX: Duration = Duration::from_secs(5);

/// A job of a pipeline in a program of its own, which runs this job only.
pub struct Remote<R: Runs> {
    runs: R,
    sender: Sender<R::Source>,
    reader: FeedReader<HostCarrier>,
    pump: Pump,
    writer: Ends<R::Writer>,
    plan: PlanOwned,
    run: RunId,
    /// The module took the end of the inputs, or takes no more
    sent: bool,
    /// The link took no more, and until when the output is read on
    lost: Option<(Duration, HostError)>,
    /// The end of the outputs is here
    received: bool,
    alarm: Alarm,
}

/// How a job is fed.
pub(crate) struct Terms {
    /// The longest a live item waits for others at each side
    pub delay_max: Duration,
    pub timer: Arc<dyn Timer>,
    /// What the runs before hold already
    pub earlier: Earlier,
}

/// What a job leaves.
pub(crate) struct Left<R: Runs> {
    pub runs: R,
    pub writer: R::Writer,
    /// How the outputs ended; finished when they did not
    pub how: HowOwned,
    /// How far the outputs came
    pub reached: Earlier,
}

/// A run that began before its job did. Dropped before the job has it, also as the person stops the start, it is closed and
/// taken back: nothing is in it.
struct Begun<R: Runs> {
    run: RunId,
    open: Option<(R, R::Writer)>,
}

impl<R: Runs> Begun<R> {
    /// Begins the run, and keeps in it how its outputs are shown.
    fn new(runs: R, outputs: (&PipelineInfoOwned, &PlanOwned)) -> Result<Self, HostError> {
        let (run, writer) = runs.begin()?;
        let mut begun = Self { run, open: Some((runs, writer)) };
        if let Some((_, writer)) = &mut begun.open {
            keep_looks(run, outputs, writer)?;
        }
        Ok(begun)
    }

    fn keep(mut self) -> (R, R::Writer) {
        self.open.take().expect("only this and the drop take it, and each is the last")
    }
}

impl<R: Runs> Drop for Begun<R> {
    fn drop(&mut self) {
        if let Some((runs, writer)) = self.open.take() {
            // why the job did not start is the error to tell
            drop(runs.end(writer, &HowOwned::Cancelled));
            drop(runs.take_back(self.run));
        }
    }
}

/// `delay` as the contract has it, to the whole millisecond below.
fn millis(delay: Duration) -> Millis<u32> {
    Millis::new(u32::try_from(delay.as_millis()).unwrap_or(u32::MAX))
}

/// The attach of a job: the module's side of the feed.
fn attach_of(inputs: Vec<Input>, output: RunId, delay_max: Duration) -> AttachOwned {
    AttachOwned {
        number: 1,
        inputs,
        output,
        go_on: Vec::new(),
        limits: Limits::DEFAULT,
        delay_max: millis(delay_max),
    }
}

/// How the app's side of the feed begins after `answer`.
fn begin_of(inputs: &[Input], answer: &AttachedOwned, delay_max: Duration) -> Result<Begin, HostError> {
    Ok(Begin {
        go_on: go_on(inputs, answer).map_err(|e| HostError::Program(Box::new(e)))?,
        limits: answer.limits,
        delay_max,
    })
}

impl<R: Runs> Remote<R> {
    /// Begins the job `request` in `program` over `runs`.
    ///
    /// # Errors
    ///
    /// The pipeline refuses the tracks or the settings, the program does not answer, or the runs cannot be used.
    ///
    /// # Panics
    ///
    /// Outside a tokio runtime with its time on.
    pub async fn begin(program: &PipelineProgram, request: &RequestOwned, runs: R) -> Result<Self, HostError> {
        let terms = Terms {
            delay_max: Policy::default().delay_max,
            timer: Arc::new(TokioTimer::start()),
            earlier: Earlier::new(),
        };
        Self::begin_with(program, request, runs, terms).await
    }

    /// The same on `terms`. No run is left after an error.
    pub(crate) async fn begin_with(program: &PipelineProgram, request: &RequestOwned, runs: R, terms: Terms) -> Result<Self, HostError> {
        same_tracks(request, &runs)?;
        let cx = CallContext::local();
        let mut listed = program.describe(&cx, request.pipeline.clone(), request.settings.clone()).await.map_err(failed)?;
        let info = listed.pipelines.pop().ok_or(PipelineErrorOwned::NoEntry)?;
        let plan = program.start(&cx, request.clone()).await.map_err(failed)?;
        plan.check(&info, request).map_err(HostError::Module)?;
        let inputs = runs.inputs()?;
        let source = runs.source()?;
        let begun = Begun::new(runs, (&info, &plan))?;
        let run = begun.run;
        let attach = attach_of(inputs.clone(), run, terms.delay_max);
        let attached = Box::pin(program.attach(&cx, attach)).await;
        let (answer, carrier) = attached.map_err(|e| HostError::Program(Box::new(e)))?;
        let mut sender = Sender::new(source);
        let begin = begin_of(&inputs, &answer, terms.delay_max)?;
        sender.begin(&begin).map_err(|e| HostError::Items(Box::new(e)))?;
        let (runs, writer) = begun.keep();
        let mut receiver = Receiver::new(Limits::DEFAULT);
        let input_runs: Vec<RunId> = inputs.iter().map(|input| input.run).collect();
        receiver.begin_output(run, &input_runs);
        Ok(Self {
            runs,
            sender,
            reader: FeedReader::new(carrier, receiver),
            pump: Pump::default(),
            writer: Ends::new(writer, terms.earlier),
            plan,
            run,
            sent: false,
            lost: None,
            received: false,
            alarm: Alarm::new(terms.timer),
        })
    }

    /// The tracks that come out.
    pub fn plan(&self) -> &PlanOwned {
        &self.plan
    }

    /// The run that comes out.
    pub fn run_id(&self) -> RunId {
        self.run
    }

    /// Runs the job to its end. The program answers status, switch and stop meanwhile.
    ///
    /// # Errors
    ///
    /// The feed broke, or the runs failed. What came until then is kept, in a run cut short.
    pub async fn run(mut self) -> Result<HowOwned, HostError> {
        let fed = poll_fn(|cx| self.poll(cx)).await;
        let Left { runs, writer, how, .. } = self.into_left();
        match fed {
            Ok(()) => {
                runs.end(writer, &how)?;
                Ok(how)
            }
            Err(error) => {
                // the first error is the one to tell
                drop(runs.end(writer, &why(&error)));
                Err(error)
            }
        }
    }

    /// The runs and the writer, whose run is still open.
    pub(crate) fn into_left(self) -> Left<R> {
        let (writer, how, reached) = self.writer.into_parts();
        Left { runs: self.runs, writer, how, reached }
    }

    /// Feeds the program, and writes what comes back; ready once every output has ended.
    ///
    /// A link that breaks is told only once all that came over it before is written.
    pub(crate) fn poll(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), HostError>> {
        loop {
            let now = self.alarm.now();
            if !self.sent
                && let Poll::Ready(sent) = self.sender.poll_send(cx, now, self.reader.carrier_mut())
            {
                self.sent = true;
                match sent {
                    Ok(()) => {}
                    // a pipeline that failed or was stopped takes no more, and the end of its outputs says why
                    Err(e @ (SendError::Broken(_) | SendError::Stopped)) => {
                        self.lost = Some((now.saturating_add(REST_MAX), HostError::Program(Box::new(e))));
                    }
                    // the app's own items
                    Err(e @ (SendError::Source(_) | SendError::Supply(_))) => return Poll::Ready(Err(HostError::Items(Box::new(e)))),
                }
            }
            if !self.received
                && let Poll::Ready(received) = self.pump.poll(cx, &mut self.reader, &mut self.writer)
            {
                received.map_err(|e| match e {
                    PumpError::Read(e) => HostError::Program(Box::new(e)),
                    PumpError::Write(e) => HostError::Items(Box::new(e)),
                })?;
                self.received = true;
            }
            // the pipeline may end before its input does
            if self.received {
                return Poll::Ready(Ok(()));
            }
            let until = self.lost.as_ref().map(|(until, _)| *until);
            if until.is_some_and(|until| now >= until)
                && let Some((_, error)) = self.lost.take()
            {
                return Poll::Ready(Err(error));
            }
            let at = if self.sent { until } else { self.sender.wake_at() };
            ready!(self.alarm.poll_at(cx, at));
        }
    }
}

/// A call that the pipeline refused, or that failed.
pub(crate) fn failed(error: CallError<PipelineErrorOwned>) -> HostError {
    match error.into_api() {
        Ok(refused) => HostError::Pipeline(refused.shown()),
        Err(failed) => HostError::Program(Box::new(failed)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_sides_of_the_feed_get_the_delay_of_the_policy() {
        let output = RunId { record: [1; 16], nonce: 1 };
        let delay_max = Duration::from_micros(7_900);
        let answer = AttachedOwned { go_on: Vec::new(), limits: Limits::DEFAULT };
        assert_eq!(attach_of(Vec::new(), output, delay_max).delay_max, Millis::new(7), "the module waits no longer");
        assert_eq!(begin_of(&[], &answer, delay_max).expect("it begins").delay_max, delay_max);
    }
}
