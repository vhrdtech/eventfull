//! A program of steps as a module.

use eventfull_module_client::Level;
use eventfull_step_api::{CONTRACT, PlanOwned, RequestOwned, StepModule, StepOwned};
use eventfull_table_api::{BlockOwned, JobErrorOwned, JobId};
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error};

eventfull_module_client::client! {
    contract: eventfull_step_api :: StepModuleApi,
    terms: CONTRACT,
    trait: StepModule,
    local: "eventfull_step_api::StepModule",
    client: StepClient,
    program: StepProgram,
}

type Answer<T> = Result<T, CallError<JobErrorOwned>>;

impl StepModule for StepProgram {
    type Module<'a> = Level<'a, StepClient>;

    fn module(&self) -> Level<'_, StepClient> {
        self.0.level()
    }

    async fn check(&self, cx: &CallContext, request: RequestOwned) -> Answer<PlanOwned> {
        self.0.call("check", StepModule::check(self.0.client(), cx, request)).await
    }

    async fn begin(&self, cx: &CallContext, request: RequestOwned) -> Answer<JobId> {
        self.0.call("begin", StepModule::begin(self.0.client(), cx, request)).await
    }

    async fn write(&self, cx: &CallContext, job: JobId, block: BlockOwned) -> Answer<StepOwned> {
        self.0.call("write", StepModule::write(self.0.client(), cx, job, block)).await
    }

    async fn finish(&self, cx: &CallContext, job: JobId) -> Answer<StepOwned> {
        self.0.call("finish", StepModule::finish(self.0.client(), cx, job)).await
    }

    async fn take(&self, cx: &CallContext, job: JobId) -> Answer<StepOwned> {
        self.0.call("take", StepModule::take(self.0.client(), cx, job)).await
    }

    async fn cancel(&self, cx: &CallContext, job: JobId) -> Result<(), Error> {
        self.0.call("cancel", StepModule::cancel(self.0.client(), cx, job)).await
    }
}
