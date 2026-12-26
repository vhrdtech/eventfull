//! A pipeline module that is a program of its own (MOD-19).
#![forbid(unsafe_code)]

use eventfull_feed_api::{AttachOwned, AttachedOwned};
use eventfull_module_api::GroupValueOwned;
use eventfull_module_client::Level;
use eventfull_module_host::feed::{AttachError, HostCarrier, Links, attach};
use eventfull_pipeline_api::{
    CONTRACT, PipelineErrorOwned, PipelineModule, PipelinesOwned, PlanOwned, RequestOwned, StatusOwned, Switched,
};
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error, ItemStream};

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

    async fn stop(&self, cx: &CallContext) -> Result<(), Error> {
        self.0.call("stop", PipelineModule::stop(self.0.client(), cx)).await
    }
}

impl PipelineProgram {
    /// Attaches the feed of the job that was started: the module's answer, and this end of the link.
    ///
    /// # Errors
    ///
    /// The module refuses, its answer breaks the contract, or the link fails.
    pub async fn attach(&self, cx: &CallContext, request: AttachOwned) -> Result<(AttachedOwned, HostCarrier), AttachError> {
        let level = PipelineModule::feed(self.0.client());
        let attached = async {
            let links = Links {
                input: level.input().await.map_err(Error::from)?,
                output: level.output(),
                output_taken: level.output_taken().await.map_err(Error::from)?,
                input_taken: level.input_taken(),
            };
            attach(&level, cx, request, links).await
        };
        self.0.call("attach", Box::pin(attached)).await
    }
}
