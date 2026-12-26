//! A pipeline in a program of its own.

use std::error::Error;
use std::future::poll_fn;
use std::pin::Pin;
use std::task::{Context, Poll, ready};
use std::time::Duration;

use eventfull_feed::{Begin, FeedReader, Pump, PumpError, Receiver, Runs, Sender, go_on};
use eventfull_feed_api::{AttachOwned, HowOwned, Limits, RunId};
use eventfull_module_host::feed::HostCarrier;
use eventfull_pipeline_api::{PipelineErrorOwned, PipelineModule, PlanOwned, RequestOwned};
use eventfull_pipeline_client::PipelineProgram;
use exact_units::{Fixed, Millis};
use tokio::time::{Instant, Sleep, sleep};
use wire_weaver::CallContext;
use wire_weaver::call::CallError;

use crate::ends::Ends;
use crate::{HostError, keep_looks, same_tracks};

/// The longest a live item waits for others before it goes to the module or comes back.
const DELAY_MAX: Millis<u32> = Fixed::new(20);

/// A job of a pipeline in a program of its own, which runs this job only.
pub struct Remote<R: Runs> {
    runs: R,
    sender: Sender<R::Source>,
    reader: FeedReader<HostCarrier>,
    pump: Pump,
    writer: Ends<R::Writer>,
    plan: PlanOwned,
    run: RunId,
    /// The module took the end of the inputs
    sent: bool,
    /// The end of the outputs is here
    received: bool,
    started: Instant,
    timer: Pin<Box<Sleep>>,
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
        same_tracks(request, &runs)?;
        let cx = CallContext::local();
        let mut listed = program.describe(&cx, request.pipeline.clone(), request.settings.clone()).await.map_err(failed)?;
        let info = listed.pipelines.pop().ok_or(PipelineErrorOwned::NoEntry)?;
        let plan = program.start(&cx, request.clone()).await.map_err(failed)?;
        plan.check(&info, request).map_err(HostError::Module)?;
        let inputs = runs.inputs()?;
        let (run, mut writer) = runs.begin()?;
        keep_looks(run, (&info, &plan), &mut writer)?;
        let attach = AttachOwned {
            number: 1,
            inputs: inputs.clone(),
            output: run,
            go_on: Vec::new(),
            limits: Limits::DEFAULT,
            delay_max: DELAY_MAX,
        };
        let (answer, carrier) = Box::pin(program.attach(&cx, attach)).await.map_err(|e| HostError::Program(Box::new(e)))?;
        let mut receiver = Receiver::new(Limits::DEFAULT);
        let input_runs: Vec<RunId> = inputs.iter().map(|input| input.run).collect();
        receiver.begin_output(run, &input_runs);
        let mut sender = Sender::new(runs.source()?);
        let begin = Begin {
            go_on: go_on(&inputs, &answer).map_err(|e| HostError::Program(Box::new(e)))?,
            limits: answer.limits,
            delay_max: DELAY_MAX.into(),
        };
        sender.begin(&begin).map_err(|e| HostError::Items(Box::new(e)))?;
        Ok(Self {
            runs,
            sender,
            reader: FeedReader::new(carrier, receiver),
            pump: Pump::default(),
            writer: Ends::new(writer),
            plan,
            run,
            sent: false,
            received: false,
            started: Instant::now(),
            timer: Box::pin(sleep(Duration::ZERO)),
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
        let Self { runs, writer, .. } = self;
        let (writer, how) = writer.into_parts();
        match fed {
            Ok(()) => {
                runs.end(writer, &how)?;
                Ok(how)
            }
            Err(error) => {
                let why = HowOwned::Failed(format!("{error}: {}", error.source().map(ToString::to_string).unwrap_or_default()));
                // the first error is the one to tell
                drop(runs.end(writer, &why));
                Err(error)
            }
        }
    }

    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), HostError>> {
        loop {
            if !self.sent
                && let Poll::Ready(sent) = self.sender.poll_send(cx, self.started.elapsed(), self.reader.carrier_mut())
            {
                // a pipeline that failed or was stopped takes no more, and the end of its outputs says why
                match sent {
                    Ok(()) => self.sent = true,
                    Err(_) if self.received => self.sent = true,
                    Err(e) => return Poll::Ready(Err(HostError::Program(Box::new(e)))),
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
            let Some(at) = self.sender.wake_at() else { return Poll::Pending };
            self.timer.as_mut().reset(self.started + at);
            ready!(self.timer.as_mut().poll(cx));
        }
    }
}

/// A call that the pipeline refused, or that failed.
fn failed(error: CallError<PipelineErrorOwned>) -> HostError {
    match error.into_api() {
        Ok(refused) => HostError::Pipeline(refused.shown()),
        Err(failed) => HostError::Program(Box::new(failed)),
    }
}
