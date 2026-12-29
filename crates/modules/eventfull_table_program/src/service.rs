//! The readers of a program, with the feed for their recordings.

use std::future::ready;
use std::sync::Arc;

use eventfull_feed_api::{AttachOwned, AttachedOwned, FeedErrorOwned};
use eventfull_module::feed::{FeedModule, Feeds, ModuleCarrier};
use eventfull_module_kit::{Answer, Level};
use eventfull_reader_api::{FileHeadOwned, ReaderModule, RecognisedOwned, RequestOwned, StepOwned, WantedOwned};
use eventfull_reader_module::Module;
use eventfull_table_api::JobId;
use wire_weaver::CallContext;
use wire_weaver::call::Error;

/// A module of readers behind a link: the kit's own, but for the feed, which gets its carrier from the link.
pub struct Service {
    module: Arc<Module>,
    feeds: Feeds<RecordingFeed>,
}

/// Gives the carrier of an attach to the job that waits for it.
pub struct RecordingFeed(Arc<Module>);

impl Service {
    pub fn new(module: Module) -> Self {
        let module = Arc::new(module);
        Self { feeds: Feeds::new(RecordingFeed(Arc::clone(&module))), module }
    }
}

/// A detach breaks the carrier, which ends the job: nothing else is to be done for it.
impl FeedModule for RecordingFeed {
    fn attach(&self, request: AttachOwned, carrier: ModuleCarrier) -> impl Future<Output = Result<AttachedOwned, FeedErrorOwned>> + Send {
        ready(self.0.attach(&request, Box::new(carrier)))
    }
}

impl ReaderModule for Service {
    type Module<'a> = Level<'a, Module>;
    type Feed<'a> = &'a Feeds<RecordingFeed>;

    fn module(&self) -> Level<'_, Module> {
        ReaderModule::module(&*self.module)
    }

    fn feed(&self) -> &Feeds<RecordingFeed> {
        &self.feeds
    }

    async fn recognise(&self, cx: &CallContext, head: FileHeadOwned) -> Answer<RecognisedOwned> {
        self.module.recognise(cx, head).await
    }

    async fn begin(&self, cx: &CallContext, request: RequestOwned) -> Answer<JobId> {
        self.module.begin(cx, request).await
    }

    async fn take(&self, cx: &CallContext, job: JobId) -> Answer<StepOwned> {
        self.module.take(cx, job).await
    }

    async fn give(&self, cx: &CallContext, job: JobId, bytes: Vec<u8>) -> Answer<StepOwned> {
        self.module.give(cx, job, bytes).await
    }

    async fn read(&self, cx: &CallContext, job: JobId, wanted: WantedOwned) -> Answer<StepOwned> {
        self.module.read(cx, job, wanted).await
    }

    async fn cancel(&self, cx: &CallContext, job: JobId) -> Result<(), Error> {
        self.module.cancel(cx, job).await
    }
}
