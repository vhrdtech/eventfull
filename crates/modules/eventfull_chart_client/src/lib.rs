//! The app's side of a chart module that is a program of its own (DATA-13).
//!
//! [ChartProgram::start] starts what the person allowed. It then is a module of the contract, as one built into the app
//! is. What a program answers is untrusted: `eventfull_chart_host` checks it, as it checks every module's answers.
#![forbid(unsafe_code)]

use eventfull_chart_api::{AnswerOwned, CONTRACT, ChartModule, RequestOwned};
use eventfull_module_client::Level;
use eventfull_table_api::{BlockOwned, JobErrorOwned, JobId};
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error};

eventfull_module_client::client! {
    contract: eventfull_chart_api :: ChartModuleApi,
    terms: CONTRACT,
    trait: ChartModule,
    local: "eventfull_chart_api::ChartModule",
    client: ChartClient,
    program: ChartProgram,
}

type Answer<T> = Result<T, CallError<JobErrorOwned>>;

impl ChartModule for ChartProgram {
    type Module<'a> = Level<'a, ChartClient>;

    fn module(&self) -> Level<'_, ChartClient> {
        self.0.level()
    }

    async fn begin(&self, cx: &CallContext, request: RequestOwned) -> Answer<JobId> {
        self.0.call("begin", ChartModule::begin(self.0.client(), cx, request)).await
    }

    async fn write(&self, cx: &CallContext, job: JobId, block: BlockOwned) -> Answer<AnswerOwned> {
        self.0.call("write", ChartModule::write(self.0.client(), cx, job, block)).await
    }

    async fn finish(&self, cx: &CallContext, job: JobId) -> Answer<AnswerOwned> {
        self.0.call("finish", ChartModule::finish(self.0.client(), cx, job)).await
    }

    async fn take(&self, cx: &CallContext, job: JobId) -> Answer<AnswerOwned> {
        self.0.call("take", ChartModule::take(self.0.client(), cx, job)).await
    }

    async fn cancel(&self, cx: &CallContext, job: JobId) -> Result<(), Error> {
        self.0.call("cancel", ChartModule::cancel(self.0.client(), cx, job)).await
    }
}
