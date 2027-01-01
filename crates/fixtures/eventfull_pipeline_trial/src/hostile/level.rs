//! The calls of the contract, answered with a lie where the pipeline is one that lies there.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use eventfull_feed_api::{Position, RunId};
use eventfull_module::feed::Feeds;
use eventfull_module_api::GroupValueOwned;
use eventfull_module_kit::Level;
use eventfull_pipeline::{Error, Group as _, Item as _, Module};
use eventfull_pipeline_api::{OpenedPartOwned, OpensOwned, PipelineModule, PipelinesOwned, PlanOwned, RequestOwned, StatusOwned, Switched};
use futures_lite::stream::{StreamExt as _, iter, pending};
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error as LinkError, ItemSource, ItemStream};
use ww_tape::{ItemNum, ItemsOwned, TrackNum};

use super::feed::HostileFeed;
use super::{Lie, OpenedByLieOwned, UNASKED};
use crate::Number;

/// A track that no request offers.
const UNKNOWN: TrackNum = TrackNum::new(99);

type Answer<T> = Result<T, CallError<Error>>;

/// The one job of the program.
#[derive(Default)]
pub struct Slot(Mutex<State>);

#[derive(Default)]
enum State {
    /// None was started.
    #[default]
    Idle,
    /// It waits for its feed.
    Ready(Box<Order>),
    /// Its feed began.
    Begun(Lie),
}

/// What a job is to send, and how it lies.
pub struct Order {
    /// The lie.
    pub lie: Lie,
    /// What was asked for.
    pub request: RequestOwned,
    /// What was planned, before the lie.
    pub plan: PlanOwned,
}

impl Slot {
    fn lock(&self) -> MutexGuard<'_, State> {
        // the state is replaced as a whole, so it is one or the other also after a panic
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn start(&self, order: impl FnOnce() -> Result<Order, Error>) -> Result<(), Error> {
        let mut state = self.lock();
        if !matches!(*state, State::Idle) {
            return Err(Error::Busy);
        }
        *state = State::Ready(Box::new(order()?));
        Ok(())
    }

    /// The job for its feed, once.
    pub fn begin(&self) -> Option<Order> {
        let mut state = self.lock();
        match std::mem::take(&mut *state) {
            State::Ready(order) => {
                *state = State::Begun(order.lie);
                Some(*order)
            }
            other => {
                *state = other;
                None
            }
        }
    }

    /// How the job lies, if there is one.
    fn lie(&self) -> Option<Lie> {
        match &*self.lock() {
            State::Idle => None,
            State::Ready(order) => Some(order.lie),
            State::Begun(lie) => Some(*lie),
        }
    }
}

/// The module that breaks the contract.
pub struct Service {
    module: Module,
    slot: Arc<Slot>,
    feeds: Feeds<HostileFeed>,
}

impl Service {
    pub fn new(module: Module) -> Self {
        let slot = Arc::new(Slot::default());
        Self { module, feeds: Feeds::new(HostileFeed(Arc::clone(&slot))), slot }
    }
}

fn answer<T>(result: Result<T, Error>) -> Answer<T> {
    result.map_err(|error| CallError::Api(error.shown()))
}

/// `plan` as the start of a pipeline that does `lie` gives it.
fn told(lie: Lie, plan: &PlanOwned) -> PlanOwned {
    let mut plan = plan.clone();
    match lie {
        Lie::PlanUnlikeInfo => {
            if let Some(first) = plan.tracks.first_mut() {
                first.def.items = ItemsOwned::ShrinkWrap(Number::ty().reference());
            }
        }
        Lie::AnotherPlan => plan.notes.push("This is another plan.".to_owned()),
        Lie::ClockTwice => plan.clocks.extend(plan.clocks.first().cloned()),
        _ => {}
    }
    plan
}

#[expect(clippy::unused_async_trait_impl, reason = "the contract is async; these calls answer at once")]
impl PipelineModule for Service {
    type Module<'a> = Level<'a, Module>;
    type Feed<'a> = &'a Feeds<HostileFeed>;

    fn module(&self) -> Level<'_, Module> {
        Level(&self.module)
    }

    fn feed(&self) -> &Feeds<HostileFeed> {
        &self.feeds
    }

    async fn describe(&self, _: &CallContext, pipeline: String, settings: Vec<GroupValueOwned>) -> Answer<PipelinesOwned> {
        answer(self.module.describe(&pipeline, &settings).map(|mut described| {
            for info in &mut described.pipelines {
                if let Some(source) = &mut info.source
                    && Lie::of(&info.id) == Some(Lie::OpensUnasked)
                {
                    source.opens.push(OpensOwned {
                        opener: UNASKED.to_owned(),
                        group: OpenedByLieOwned::ID.to_owned(),
                        field: "what".to_owned(),
                    });
                }
            }
            described
        }))
    }

    async fn check(&self, _: &CallContext, request: RequestOwned) -> Answer<PlanOwned> {
        answer(self.module.check(&request))
    }

    async fn start(&self, _: &CallContext, request: RequestOwned) -> Answer<PlanOwned> {
        let mut said = None;
        let started = self.slot.start(|| {
            let plan = self.module.check(&request)?;
            let lie = Lie::of(&request.pipeline).ok_or(Error::NoEntry)?;
            said = Some(told(lie, &plan));
            Ok(Order { lie, request, plan })
        });
        answer(started.and_then(|()| said.ok_or(Error::Busy)))
    }

    async fn switch(&self, _: &CallContext, output: u16, _on: bool) -> Answer<Switched> {
        // no output can be off
        answer(Err(self.slot.lie().map_or(Error::NoJob, |_| Error::Output(output))))
    }

    /// One status, and no change.
    async fn status(&self, _: &CallContext) -> Result<ItemStream<StatusOwned>, LinkError> {
        let mut status = StatusOwned::idle();
        if self.slot.lie() == Some(Lie::StatusOfUnknown) {
            let run = RunId { record: [0; 16], nonce: 0 };
            status.done.push(Position { track: UNKNOWN, run, next_item: ItemNum::new(1), known_to: None });
        }
        Ok(Box::pin(iter([Ok(status)]).chain(pending())))
    }

    /// It takes none of them, so the app is never told that there is room.
    async fn opened(&self, _: &CallContext, parts: ItemSource<OpenedPartOwned>) -> Result<(), LinkError> {
        let _kept = parts;
        std::future::pending().await
    }

    async fn stop(&self, _: &CallContext) -> Result<(), LinkError> {
        Ok(())
    }
}
