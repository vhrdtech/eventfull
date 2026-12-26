//! A module whose recorded blocks come over the link to the app.

use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use eventfull_export_api::{
    BlockOwned, ExportErrorOwned, ExportModule, JobId, RequestOwned, StepOwned, VerdictOwned, job_of,
};
use eventfull_export_module::{Items, Module, ReadFault, items};
use eventfull_feed::{FeedReader, News, ReadItems, Receiver};
use eventfull_feed_api::{AttachOwned, AttachedOwned, FeedErrorOwned, Limits};
use eventfull_module::feed::{FeedModule, Feeds, ModuleCarrier};
use tokio::sync::watch;
use tokio::time::{sleep, timeout};
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error};

/// How long a call for bytes waits for them. The app counts such answers to see whether the module still works, and asks the
/// person's wish to stop between them.
const PATIENCE: Duration = Duration::from_secs(1);
/// The same while no blocks come. It is short: the app opens the next feed only once such a call has its answer.
const PATIENCE_WITHOUT_BLOCKS: Duration = Duration::from_millis(5);

/// A module with the feed its recorded blocks come over.
pub struct Linked {
    module: Arc<Module>,
    feeds: Feeds<Inputs>,
    /// Whether blocks come over the feed.
    flows: watch::Receiver<bool>,
}

/// Where the inputs go.
pub struct Inputs {
    module: Arc<Module>,
    flows: watch::Sender<bool>,
}

/// The items of an input, which say when they begin to come and when they are over.
struct Flowing {
    items: Items,
    flows: watch::Sender<bool>,
}

impl ReadItems for Flowing {
    type Error = ReadFault;

    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Result<Option<News>, ReadFault>> {
        let next = self.items.poll_next(cx);
        if let Poll::Ready(news) = &next {
            let flows = matches!(news, Ok(Some(_)));
            self.flows.send_if_modified(|before| std::mem::replace(before, flows) != flows);
        }
        next
    }
}

impl Drop for Flowing {
    fn drop(&mut self) {
        self.flows.send_if_modified(|before| std::mem::replace(before, false));
    }
}

impl Linked {
    pub(crate) fn new(module: Module) -> Self {
        let module = Arc::new(module);
        let (send, flows) = watch::channel(false);
        let inputs = Inputs { module: Arc::clone(&module), flows: send };
        Self { feeds: Feeds::new(inputs), module, flows }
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
        let items = Flowing { items: items(FeedReader::new(carrier, receiver)), flows: self.flows.clone() };
        let fed = self.module.feed(job, input, Box::new(items));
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
        let mut flows = self.flows.clone();
        let patience = async move {
            if timeout(PATIENCE, flows.wait_for(|flows| !flows)).await.is_ok() {
                sleep(PATIENCE_WITHOUT_BLOCKS).await;
            }
        };
        let given = self.module.give_within(job, nth, patience).await;
        given.map_err(|e| CallError::Api(e.with_sentences()))
    }

    async fn cancel(&self, cx: &CallContext, job: JobId) -> Result<(), Error> {
        ExportModule::cancel(self.module.as_ref(), cx, job).await
    }
}
