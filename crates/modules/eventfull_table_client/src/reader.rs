//! A program of readers as a module.

use eventfull_module_client::Level;
use eventfull_reader_api::{CONTRACT, FileHeadOwned, ReaderModule, RecognisedOwned, RequestOwned, StepOwned, WantedOwned};
use eventfull_table_api::{JobErrorOwned, JobId};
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
    program: ReaderProgram,
}
