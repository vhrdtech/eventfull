//! A module whose recorded blocks come over the link to the app.

use std::future::poll_fn;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use eventfull_export_api::{BlockOwned, ExportErrorOwned, ExportModule, JobId, RequestOwned, StepOwned, VerdictOwned, job_of};
use eventfull_export_module::{Items, Module, ReadFault, items};
use eventfull_feed::{FeedReader, News, ReadItems, Receiver};
use eventfull_feed_api::{AttachOwned, AttachedOwned, FeedErrorOwned, Limits, WantedOwned};
use eventfull_module::feed::{FeedModule, Feeds, ModuleCarrier};
use tokio::sync::watch;
use tokio::time::{sleep, timeout};
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error};

/// How long a call for bytes waits for them. The app counts such answers to see whether the module still works, and asks the
/// person's wish to stop between them.
const PATIENCE: Duration = Duration::from_secs(1);
/// The same while no blocks of its export come. It is short: the app opens the next feed only once such a call has its answer.
const PATIENCE_WITHOUT_BLOCKS: Duration = Duration::from_millis(5);

/// A module with the feed its recorded blocks come over.
pub struct Linked {
    module: Arc<Module>,
    feeds: Feeds<Inputs>,
    /// The export whose blocks come over the feed.
    flows: watch::Receiver<Option<JobId>>,
}

/// Where the inputs go.
pub struct Inputs {
    module: Arc<Module>,
    flows: watch::Sender<Option<JobId>>,
}

/// The items of an input, which say when they begin to come and when they are over.
///
/// They say it for their export alone. It reads the end of an input only within one of its calls, and none may run while the
/// feed of another export opens: calls of that one would wait for it in vain.
struct Flowing {
    /// None after the end of its one track.
    items: Option<Items>,
    job: JobId,
    flows: watch::Sender<Option<JobId>>,
}

impl Flowing {
    fn is_over(&self) {
        self.flows.send_if_modified(|flows| flows.take_if(|job| *job == self.job).is_some());
    }
}

impl ReadItems for Flowing {
    type Error = ReadFault;

    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Result<Option<News>, ReadFault>> {
        let Some(items) = &mut self.items else {
            return Poll::Ready(Ok(None));
        };
        let next = items.poll_next(cx);
        match &next {
            Poll::Ready(Ok(Some(News::End(_)))) => {
                self.is_over();
                // The carrier keeps the end of the feed until the app has its last count, up to a second: calls that wait
                // delay that count. Nothing but this end follows the one track, so the export goes on without it.
                if let Some(rest) = self.items.take() {
                    tokio::spawn(read_out(rest));
                }
            }
            Poll::Ready(Ok(Some(_))) => {
                self.flows.send_if_modified(|flows| flows.replace(self.job) != Some(self.job));
            }
            Poll::Ready(Ok(None) | Err(_)) => self.is_over(),
            Poll::Pending => {}
        }
        next
    }
}

/// Reads what follows the end of an input's track, so that the app hears that the feed is complete.
async fn read_out(mut items: Items) {
    while let Ok(Some(_)) = poll_fn(|cx| items.poll_next(cx)).await {}
}

impl Drop for Flowing {
    fn drop(&mut self) {
        self.is_over();
    }
}

impl Linked {
    pub(crate) fn new(module: Module) -> Self {
        let module = Arc::new(module);
        let (send, flows) = watch::channel(None);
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
        // the signals picked of a bank; none of them is named for anything else
        let wanted = self.module.wanted(job, input).zip(request.inputs.first());
        let wanted = wanted.map(|(signals, of)| WantedOwned { track: of.track, signals }).into_iter().collect();
        let mut receiver = Receiver::new(limits);
        let go_on = receiver.begin_inputs(&request.inputs);
        let items = Flowing {
            items: Some(items(FeedReader::new(carrier, receiver))),
            job,
            flows: self.flows.clone(),
        };
        let fed = self.module.feed(job, input, Box::new(items));
        fed.map_err(|e| FeedErrorOwned::Refused(e.to_string()))?;
        Ok(AttachedOwned { go_on, limits, wanted })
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
            if timeout(PATIENCE, flows.wait_for(|flows| *flows != Some(job))).await.is_ok() {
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
