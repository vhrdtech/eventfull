//! A module that hangs until a test lets it go.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, PoisonError};

use eventfull_chart_api::{AnswerOwned, ChartModule, RequestOwned};
use eventfull_chart_module::Module;
use eventfull_chart_module::tables::{BlockOwned, JobErrorOwned, JobId};
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error};

/// The honest module. Each picture begins only when the test sends a word, or drops its end: until then the call hangs,
/// as that of a module which never answers.
pub struct Gated {
    honest: Module,
    gate: Mutex<Receiver<()>>,
    /// Told when a call hangs at the gate.
    at_gate: Sender<RequestOwned>,
}

impl Gated {
    /// The module, the end that opens its gate once per word, and the end that hears the request of each call at the gate.
    pub fn new() -> (Self, Sender<()>, Receiver<RequestOwned>) {
        let (open, gate) = channel();
        let (at_gate, arrived) = channel();
        (Self { honest: crate::honest(), gate: Mutex::new(gate), at_gate }, open, arrived)
    }
}

type Answer<T> = Result<T, CallError<JobErrorOwned>>;

impl ChartModule for Gated {
    type Module<'a> = <Module as ChartModule>::Module<'a>;

    fn module(&self) -> Self::Module<'_> {
        self.honest.module()
    }

    async fn begin(&self, cx: &CallContext, request: RequestOwned) -> Answer<JobId> {
        // a test that is over listens no more, and lets every call go
        self.at_gate.send(request.clone()).ok();
        self.gate.lock().unwrap_or_else(PoisonError::into_inner).recv().ok();
        ChartModule::begin(&self.honest, cx, request).await
    }

    async fn write(&self, cx: &CallContext, job: JobId, block: BlockOwned) -> Answer<AnswerOwned> {
        ChartModule::write(&self.honest, cx, job, block).await
    }

    async fn finish(&self, cx: &CallContext, job: JobId) -> Answer<AnswerOwned> {
        ChartModule::finish(&self.honest, cx, job).await
    }

    async fn take(&self, cx: &CallContext, job: JobId) -> Answer<AnswerOwned> {
        ChartModule::take(&self.honest, cx, job).await
    }

    async fn cancel(&self, cx: &CallContext, job: JobId) -> Result<(), Error> {
        ChartModule::cancel(&self.honest, cx, job).await
    }
}
