//! A program of readers as a module.

use eventfull_module_api::ShapeOwned;
use eventfull_module_client::{Level, Program};
use eventfull_module_host::{OwnProcess, StartError};
use eventfull_reader_api::{CONTRACT, FileHeadOwned, ReaderModule, RecognisedOwned, RequestOwned, StepOwned, WantedOwned};
use eventfull_table_api::{JobErrorOwned, JobId};
use tokio::io::{AsyncRead, AsyncWrite};
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error};

eventfull_module_client::client! {
    contract: eventfull_reader_api :: ReaderModuleApi,
    terms: CONTRACT,
    trait: ReaderModule,
    local: "eventfull_reader_api::ReaderModule",
    client: ReaderClient,
    program: ReaderProgram,
}

type Answer<T> = Result<T, CallError<JobErrorOwned>>;

impl ReaderProgram {
    /// The readers of `own`, a process of the app's own binary that the app started and confined itself.
    ///
    /// Only for the app's own binary. No allow list is asked and nothing is confined here, so a program of others started
    /// this way would run without the person's yes: that one comes only by [start](Self::start).
    ///
    /// | Checked here | Left to the caller |
    /// |---|---|
    /// | The contract and its wire version, when the link opens | Which program it is |
    /// | The size of every message | What it may reach: files, network, other programs |
    /// | Its shape, equal to `shape`: that of the same readers in the app | Its limit of memory |
    /// | The time for the start, [START_MAX](eventfull_module_host::Starter::START_MAX), and for each call: past it the process is killed | Its exact end, and what it wrote to standard error |
    ///
    /// The program is told that it was granted nothing. What it answers is as untrusted as the answers of any module. All else is as
    /// after [start](Self::start), [attach](Self::attach) too. Dropped, or this future dropped, the process is killed.
    ///
    /// # Errors
    ///
    /// See [over](eventfull_module_host::over). The process was killed and its end waited for.
    ///
    /// # Panics
    ///
    /// Outside a tokio runtime with its time on.
    pub async fn over<R, W>(own: OwnProcess<R, W>, shape: &ShapeOwned) -> Result<Self, StartError>
    where
        R: AsyncRead + Send + 'static,
        W: AsyncWrite + Send + 'static,
    {
        Program::over(own, &CONTRACT, shape).await.map(Self)
    }
}

/// The feed is no part of it: [ReaderProgram::attach] opens the four streams it needs.
impl ReaderModule for ReaderProgram {
    type Module<'a> = Level<'a, ReaderClient>;
    type Feed<'a> = <ReaderClient as ReaderModule>::Feed<'a>;

    fn module(&self) -> Level<'_, ReaderClient> {
        self.0.level()
    }

    fn feed(&self) -> Self::Feed<'_> {
        ReaderModule::feed(self.0.client())
    }

    async fn recognise(&self, cx: &CallContext, head: FileHeadOwned) -> Answer<RecognisedOwned> {
        self.0.call("recognise", ReaderModule::recognise(self.0.client(), cx, head)).await
    }

    async fn begin(&self, cx: &CallContext, request: RequestOwned) -> Answer<JobId> {
        self.0.call("begin", ReaderModule::begin(self.0.client(), cx, request)).await
    }

    async fn take(&self, cx: &CallContext, job: JobId) -> Answer<StepOwned> {
        self.0.call("take", ReaderModule::take(self.0.client(), cx, job)).await
    }

    async fn give(&self, cx: &CallContext, job: JobId, bytes: Vec<u8>) -> Answer<StepOwned> {
        self.0.call("give", ReaderModule::give(self.0.client(), cx, job, bytes)).await
    }

    async fn read(&self, cx: &CallContext, job: JobId, wanted: WantedOwned) -> Answer<StepOwned> {
        self.0.call("read", ReaderModule::read(self.0.client(), cx, job, wanted)).await
    }

    async fn cancel(&self, cx: &CallContext, job: JobId) -> Result<(), Error> {
        self.0.call("cancel", ReaderModule::cancel(self.0.client(), cx, job)).await
    }
}

eventfull_module_client::feed_client! {
    trait: ReaderModule,
    client: ReaderClient,
    program: ReaderProgram,
}
