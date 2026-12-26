//! A module whose recorded blocks come over the link to the app.

use std::sync::Arc;
use std::time::Duration;

use eventfull_export_api::{
    BlockOwned, ExportErrorOwned, ExportModule, JobId, RequestOwned, StepOwned, VerdictOwned, job_of,
};
use eventfull_export_module::{Module, items};
use eventfull_feed::{FeedReader, Receiver};
use eventfull_feed_api::{AttachOwned, AttachedOwned, FeedErrorOwned, Limits};
use eventfull_module::feed::{FeedModule, Feeds, ModuleCarrier};
use tokio::time::sleep;
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error};

/// How long a call for bytes waits for them. The app counts such answers to see whether the module still works, and asks the
/// person's wish to stop between them.
const PATIENCE: Duration = Duration::from_secs(1);

/// A module with the feed its recorded blocks come over.
pub struct Linked {
    module: Arc<Module>,
    feeds: Feeds<Inputs>,
}

/// Where the inputs go.
pub struct Inputs(Arc<Module>);

impl Linked {
    pub(crate) fn new(module: Module) -> Self {
        let module = Arc::new(module);
        Self { feeds: Feeds::new(Inputs(Arc::clone(&module))), module }
    }
}

impl FeedModule for Inputs {
    #[expect(clippy::unused_async_trait_impl, reason = "the trait is async, and the export is at hand")]
    async fn attach(&self, request: AttachOwned, carrier: ModuleCarrier) -> Result<AttachedOwned, FeedErrorOwned> {
        let (Some((job, input)), [_]) = (job_of(&request.output), request.inputs.as_slice()) else {
            return Err(FeedErrorOwned::Bad("an attach brings one input of an export".into()));
        };
        let limits = Limits::DEFAULT;
        let mut receiver = Receiver::new(limits);
        let go_on = receiver.begin_inputs(&request.inputs);
        let fed = self.0.feed(job, input, items(FeedReader::new(carrier, receiver)));
        fed.map_err(|e| FeedErrorOwned::Refused(e.to_string()))?;
        Ok(AttachedOwned { go_on, limits })
    }
}

type Answer<T> = Result<T, CallError<ExportErrorOwned>>;

impl ExportModule for Linked {
    type Module<'a> = <Module as ExportModule>::Module<'a>;
    type Feed<'a> = &'a Feeds<Inputs>;

    fn module(&self) -> Self::Module<'_> {
        ExportModule::module(self.module.as_ref())
    }

    fn feed(&self) -> &Feeds<Inputs> {
        &self.feeds
    }

    async fn check(&self, cx: &CallContext, request: RequestOwned) -> Answer<VerdictOwned> {
        ExportModule::check(self.module.as_ref(), cx, request).await
    }

    async fn begin(&self, cx: &CallContext, request: RequestOwned) -> Answer<JobId> {
        ExportModule::begin(self.module.as_ref(), cx, request).await
    }

    async fn write(&self, cx: &CallContext, job: JobId, block: BlockOwned) -> Answer<StepOwned> {
        ExportModule::write(self.module.as_ref(), cx, job, block).await
    }

    async fn finish(&self, cx: &CallContext, job: JobId) -> Answer<StepOwned> {
        ExportModule::finish(self.module.as_ref(), cx, job).await
    }

    async fn take(&self, cx: &CallContext, job: JobId) -> Answer<StepOwned> {
        ExportModule::take(self.module.as_ref(), cx, job).await
    }

    async fn give(&self, _: &CallContext, job: JobId, nth: u32) -> Answer<StepOwned> {
        // the time runs from the first look at it, which is when it is this call's turn
        let patience = async { sleep(PATIENCE).await };
        let given = self.module.give_within(job, nth, patience).await;
        given.map_err(|e| CallError::Api(e.with_sentences()))
    }

    async fn cancel(&self, cx: &CallContext, job: JobId) -> Result<(), Error> {
        ExportModule::cancel(self.module.as_ref(), cx, job).await
    }
}
