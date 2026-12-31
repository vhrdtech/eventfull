//! The calls of the contract.

use std::sync::Arc;
use std::time::Duration;

use eventfull_module::feed::Feeds;
use eventfull_module_api::GroupValueOwned;
use eventfull_module_kit::Level;
use eventfull_pipeline::{Error, Module, Port};
use eventfull_pipeline_api::{
    OpenedPartOwned, PipelineModule, PipelinesOwned, PlanOwned, RequestOwned, STATUS_EVERY_MAX, STATUS_EVERY_MIN, StatusOwned, Switched,
};
use futures_lite::stream::unfold;
use tokio::time::{Instant, sleep, sleep_until};
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error as LinkError, ItemSource, ItemStream, next_item};

use crate::job::{JobFeed, Work};

type Answer<T> = Result<T, CallError<Error>>;

/// The pipelines of a module, and the one job of the program.
pub struct Service {
    module: Module,
    work: Arc<Work>,
    feeds: Feeds<JobFeed>,
}

impl Service {
    pub fn new(module: Module) -> Self {
        let work = Arc::new(Work::default());
        Self { module, feeds: Feeds::new(JobFeed(Arc::clone(&work))), work }
    }
}

fn answer<T>(result: Result<T, Error>) -> Answer<T> {
    result.map_err(|error| CallError::Api(error.shown()))
}

#[expect(clippy::unused_async_trait_impl, reason = "the contract is async; these calls answer at once")]
impl PipelineModule for Service {
    type Module<'a> = Level<'a, Module>;
    type Feed<'a> = &'a Feeds<JobFeed>;

    fn module(&self) -> Level<'_, Module> {
        Level(&self.module)
    }

    fn feed(&self) -> &Feeds<JobFeed> {
        &self.feeds
    }

    async fn describe(&self, _: &CallContext, pipeline: String, settings: Vec<GroupValueOwned>) -> Answer<PipelinesOwned> {
        answer(self.module.describe(&pipeline, &settings))
    }

    async fn check(&self, _: &CallContext, request: RequestOwned) -> Answer<PlanOwned> {
        answer(self.module.check(&request))
    }

    async fn start(&self, _: &CallContext, request: RequestOwned) -> Answer<PlanOwned> {
        let mut plan = None;
        let started = self.work.start(|| {
            let job = self.module.start(&request)?;
            plan = Some(job.plan().clone());
            Ok(job)
        });
        answer(started.and_then(|()| plan.ok_or(Error::Busy)))
    }

    async fn switch(&self, _: &CallContext, output: u16, on: bool) -> Answer<Switched> {
        let control = self.work.control().ok_or(Error::NoJob);
        answer(control.and_then(|control| control.switch(Port(output), on)))
    }

    async fn status(&self, _: &CallContext) -> Result<ItemStream<StatusOwned>, LinkError> {
        let told = Told { work: Arc::clone(&self.work), last: None };
        Ok(Box::pin(unfold(told, |mut told| async {
            let status = told.next().await?;
            Some((Ok(status), told))
        })))
    }

    async fn opened(&self, _: &CallContext, mut parts: ItemSource<OpenedPartOwned>) -> Result<(), LinkError> {
        let way = self
            .work
            .way_in()
            .ok_or_else(|| LinkError::unavailable("no source waits for what the app opened"))?;
        loop {
            // the next one is taken once there is a place for it, so the app hears by its credit how far the job is
            let Ok(place) = way.reserve().await else { return Ok(()) };
            let Some(part) = next_item(&mut parts).await else { return Ok(()) };
            place.send(part);
        }
    }

    async fn stop(&self, _: &CallContext) -> Result<(), LinkError> {
        self.work.stop();
        Ok(())
    }
}

/// How often to look whether the output of a job that is over has arrived.
const ARRIVE_EVERY: Duration = Duration::from_millis(5);

/// What the app was told of the job.
struct Told {
    work: Arc<Work>,
    last: Option<(Instant, StatusOwned)>,
}

impl Told {
    /// The next status that says something new. None once no job can come.
    async fn next(&mut self) -> Option<StatusOwned> {
        let mut changes = self.work.changes();
        while self.work.control().is_none() {
            changes.changed().await.ok()?;
        }
        if let Some((at, _)) = &self.last {
            sleep_until(*at + STATUS_EVERY_MIN).await;
        } else {
            self.arrive().await;
        }
        loop {
            let status = self.work.status()?;
            let new = self.last.as_ref().is_none_or(|(at, last)| {
                // how long a batch takes and the share of time change always: on their own they are told each second
                // the end of a batch is told at once: until then the app counts how long it takes
                let ended = last.working.is_some() && status.working.is_none();
                let quiet = !ended && StatusOwned { working: last.working, busy: last.busy, ..status.clone() } == *last;
                !quiet || at.elapsed() >= STATUS_EVERY_MAX && (status.working.is_some() || status.busy != last.busy)
            });
            if new {
                self.last = Some((Instant::now(), status.clone()));
                return Some(status);
            }
            sleep(STATUS_EVERY_MIN).await;
        }
    }

    /// The first status after the end of a job says all of it: the app may ask while its last count is on the way.
    async fn arrive(&self) {
        let until = Instant::now() + STATUS_EVERY_MAX;
        while self.work.is_on_its_way() && Instant::now() < until {
            sleep(ARRIVE_EVERY).await;
        }
    }
}
