//! A pipeline module that is a program of its own (MOD-19).
#![forbid(unsafe_code)]

use eventfull_module_api::GroupValueOwned;
use eventfull_module_client::Level;
use eventfull_pipeline_api::{
    CONTRACT, OpenedPartOwned, PipelineErrorOwned, PipelineModule, PipelinesOwned, PlanOwned, RequestOwned, StatusOwned, Switched,
};
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error, ItemSource, ItemStream};
use wire_weaver_client::Sink;

eventfull_module_client::client! {
    contract: eventfull_pipeline_api :: PipelineModuleApi,
    terms: CONTRACT,
    trait: PipelineModule,
    local: "eventfull_pipeline_api::PipelineModule",
    client: PipelineClient,
    program: PipelineProgram,
}

type Answer<T> = Result<T, CallError<PipelineErrorOwned>>;

/// The feed is no part of it: [PipelineProgram::attach] opens the four streams it needs.
impl PipelineModule for PipelineProgram {
    type Module<'a> = Level<'a, PipelineClient>;
    type Feed<'a> = <PipelineClient as PipelineModule>::Feed<'a>;

    fn module(&self) -> Level<'_, PipelineClient> {
        self.0.level()
    }

    fn feed(&self) -> Self::Feed<'_> {
        PipelineModule::feed(self.0.client())
    }

    async fn describe(&self, cx: &CallContext, pipeline: String, settings: Vec<GroupValueOwned>) -> Answer<PipelinesOwned> {
        self.0.call("describe", PipelineModule::describe(self.0.client(), cx, pipeline, settings)).await
    }

    async fn check(&self, cx: &CallContext, request: RequestOwned) -> Answer<PlanOwned> {
        self.0.call("check", PipelineModule::check(self.0.client(), cx, request)).await
    }

    async fn start(&self, cx: &CallContext, request: RequestOwned) -> Answer<PlanOwned> {
        self.0.call("start", PipelineModule::start(self.0.client(), cx, request)).await
    }

    async fn switch(&self, cx: &CallContext, output: u16, on: bool) -> Answer<Switched> {
        self.0.call("switch", PipelineModule::switch(self.0.client(), cx, output, on)).await
    }

    async fn status(&self, cx: &CallContext) -> Result<ItemStream<StatusOwned>, Error> {
        self.0.call("status", PipelineModule::status(self.0.client(), cx)).await
    }

    /// It takes as long as the job, so it has no limit. An app has [PipelineProgram::hand_over].
    async fn opened(&self, cx: &CallContext, parts: ItemSource<OpenedPartOwned>) -> Result<(), Error> {
        self.0.run(PipelineModule::opened(self.0.client(), cx, parts)).await
    }

    async fn stop(&self, cx: &CallContext) -> Result<(), Error> {
        self.0.call("stop", PipelineModule::stop(self.0.client(), cx)).await
    }
}

impl PipelineProgram {
    /// Where the news go of what the app opened for the source of this program, once it is started and before its feed is
    /// attached. The program takes each when it has room for it.
    ///
    /// # Errors
    ///
    /// The stream cannot be opened.
    pub async fn hand_over(&self) -> Result<Sink<OpenedPartOwned>, Error> {
        self.0.call("opened", async { self.0.client().opened().await.map_err(Error::from) }).await
    }
}

eventfull_module_client::feed_client! {
    trait: PipelineModule,
    program: PipelineProgram,
}
