//! A started program as a module.

mod feed;

use eventfull_export_api::{BlockOwned, CONTRACT, ExportErrorOwned, ExportModule, JobId, RequestOwned, StepOwned, VerdictOwned};
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error};

eventfull_module_client::client! {
    contract: eventfull_export_api :: ExportModuleApi,
    terms: CONTRACT,
    trait: ExportModule,
    local: "eventfull_export_api::ExportModule",
    client: ExportClient,
    program: ExportProgram,
}

/// The module level of an [ExportProgram].
pub type Level<'a> = eventfull_module_client::Level<'a, ExportClient>;

type Answer<T> = Result<T, CallError<ExportErrorOwned>>;

impl ExportModule for ExportProgram {
    type Module<'a> = Level<'a>;
    type Feed<'a> = <ExportClient as ExportModule>::Feed<'a>;

    fn module(&self) -> Level<'_> {
        self.0.level()
    }

    fn feed(&self) -> Self::Feed<'_> {
        ExportModule::feed(self.0.client())
    }

    async fn check(&self, cx: &CallContext, request: RequestOwned) -> Answer<VerdictOwned> {
        self.0.call("check", ExportModule::check(self.0.client(), cx, request)).await
    }

    async fn begin(&self, cx: &CallContext, request: RequestOwned) -> Answer<JobId> {
        self.0.call("begin", ExportModule::begin(self.0.client(), cx, request)).await
    }

    async fn write(&self, cx: &CallContext, job: JobId, block: BlockOwned) -> Answer<StepOwned> {
        self.0.call("write", ExportModule::write(self.0.client(), cx, job, block)).await
    }

    async fn finish(&self, cx: &CallContext, job: JobId) -> Answer<StepOwned> {
        self.0.call("finish", ExportModule::finish(self.0.client(), cx, job)).await
    }

    async fn take(&self, cx: &CallContext, job: JobId) -> Answer<StepOwned> {
        self.0.call("take", ExportModule::take(self.0.client(), cx, job)).await
    }

    async fn give(&self, cx: &CallContext, job: JobId, nth: u32) -> Answer<StepOwned> {
        let _held = self.0.waiting_call().await;
        // spirit-level: allow(T0001) the guard says that this call waits: a feed opens only while none does
        self.0.call("give", ExportModule::give(self.0.client(), cx, job, nth)).await
    }

    async fn cancel(&self, cx: &CallContext, job: JobId) -> Result<(), Error> {
        self.0.call("cancel", ExportModule::cancel(self.0.client(), cx, job)).await
    }
}
