//! A started program as a module.

use core::time::Duration;

use eventfull_export_api::{BlockOwned, CONTRACT, ExportErrorOwned, ExportModule, JobId, RequestOwned, StepOwned, VerdictOwned};
use eventfull_module_api::{GrantedOwned, Module, ReportOwned, ShapeOwned};
use eventfull_module_host::{
    AllowList, EndReason, Ended, ModuleClient, ModuleFile, OpenPart, Running, StartError, Started, Starter, start,
};
use tokio::runtime::Handle;
use tokio_util::context::TokioContext;
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error, ErrorKind, ItemStream};

use crate::{ExportClient, link};

/// An export module that runs as a program of its own.
///
/// Any executor may poll its calls, also one that blocks a thread: the link itself runs on the tokio runtime it was started on.
/// That one must run on, so it has threads of its own, or another thread drives it.
///
/// A call that takes longer than [its limit](Self::with_answer_max) ends the program. This and every later call then give an
/// error whose [cause](Error::cause) is an [Ended]: why, and what the program wrote to standard error.
///
/// Dropped without [end](Self::end), the program is killed.
#[derive(Debug)]
pub struct ExportProgram {
    // dropped first: the link closes before the program is ended
    client: Link,
    running: Running,
    open: Vec<OpenPart>,
    answer_max: Duration,
    runtime: Handle,
}

/// The client, which has no text of its own.
struct Link(ExportClient);

impl core::fmt::Debug for Link {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Link")
    }
}

impl ExportProgram {
    /// Starts the module `file` if the person allows it in `list`, as [start] says. The list is asked now, not at the first poll.
    ///
    /// # Errors
    ///
    /// See [StartError]. Nothing is left running.
    ///
    /// # Panics
    ///
    /// Outside a tokio runtime with its I/O and its time on.
    pub fn start(list: &AllowList, file: &ModuleFile, starter: &Starter) -> impl Future<Output = Result<Self, StartError>> + use<> {
        let started = start(list, file, &CONTRACT, starter, link);
        async move {
            let Started { client, running, open } = started.await?;
            Ok(Self {
                client: Link(client),
                running,
                open,
                answer_max: CONTRACT.answer_max,
                runtime: Handle::current(),
            })
        }
    }

    /// With another limit for each call than the contract's.
    #[must_use]
    pub const fn with_answer_max(mut self, answer_max: Duration) -> Self {
        self.answer_max = answer_max;
        self
    }

    /// What this system leaves open to the program.
    pub fn open(&self) -> &[OpenPart] {
        &self.open
    }

    /// What the program wrote to standard error so far, as [Running::said].
    pub fn said(&self) -> String {
        self.running.said()
    }

    /// Ends the program, as [Running::end] says. Exports it still writes are gone.
    pub async fn end(self) -> Ended {
        let Self { client, running, .. } = self;
        drop(client);
        running.end().await
    }

    /// Waits for `call`, named `name`, within the limit.
    async fn call<T, E: From<Error>>(&self, name: &'static str, call: impl Future<Output = Result<T, E>>) -> Result<T, E> {
        let limited = async { self.running.call(name, self.answer_max, call).await };
        match TokioContext::new(limited, self.runtime.clone()).await {
            Ok(answer) => answer,
            Err(ended) => Err(E::from(lost(*ended))),
        }
    }
}

/// The error of a call that `ended` left without an answer.
fn lost(ended: Ended) -> Error {
    let kind = if matches!(ended.reason, EndReason::OutOfTime { .. }) {
        ErrorKind::DeadlineExceeded
    } else {
        ErrorKind::Unavailable
    };
    Error::new(kind, ended)
}

type Answer<T> = Result<T, CallError<ExportErrorOwned>>;

impl ExportModule for ExportProgram {
    type Module<'a> = Level<'a>;

    fn module(&self) -> Level<'_> {
        Level(self)
    }

    async fn check(&self, cx: &CallContext, request: RequestOwned) -> Answer<VerdictOwned> {
        self.call("check", ExportModule::check(&self.client.0, cx, request)).await
    }

    async fn begin(&self, cx: &CallContext, request: RequestOwned) -> Answer<JobId> {
        self.call("begin", ExportModule::begin(&self.client.0, cx, request)).await
    }

    async fn write(&self, cx: &CallContext, job: JobId, block: BlockOwned) -> Answer<StepOwned> {
        self.call("write", ExportModule::write(&self.client.0, cx, job, block)).await
    }

    async fn finish(&self, cx: &CallContext, job: JobId) -> Answer<StepOwned> {
        self.call("finish", ExportModule::finish(&self.client.0, cx, job)).await
    }

    async fn take(&self, cx: &CallContext, job: JobId) -> Answer<StepOwned> {
        self.call("take", ExportModule::take(&self.client.0, cx, job)).await
    }

    async fn cancel(&self, cx: &CallContext, job: JobId) -> Result<(), Error> {
        self.call("cancel", ExportModule::cancel(&self.client.0, cx, job)).await
    }
}

/// The module level of an [ExportProgram], its calls with the same limit.
#[derive(Debug, Clone, Copy)]
pub struct Level<'a>(&'a ExportProgram);

impl Module for Level<'_> {
    async fn shape(&self, cx: &CallContext) -> Result<ShapeOwned, Error> {
        self.0.call("shape", Module::shape(&self.0.client.0.level(), cx)).await
    }

    async fn granted(&self, cx: &CallContext, granted: GrantedOwned) -> Result<(), Error> {
        self.0.call("granted", Module::granted(&self.0.client.0.level(), cx, granted)).await
    }

    async fn progress(&self, cx: &CallContext) -> Result<ItemStream<ReportOwned>, Error> {
        self.0.call("progress", Module::progress(&self.0.client.0.level(), cx)).await
    }

    async fn settled(&self, cx: &CallContext) -> Result<(), Error> {
        self.0.call("settled", Module::settled(&self.0.client.0.level(), cx)).await
    }
}
