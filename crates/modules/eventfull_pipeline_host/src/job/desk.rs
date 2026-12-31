//! What a person does with a job, and sees of it.

use std::collections::VecDeque;
use std::pin::pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};

use eventfull_feed_api::HowOwned;
use eventfull_pipeline::Control;
use eventfull_pipeline_api::{PipelineErrorOwned, StatusOwned};
use tokio::sync::{oneshot, watch};

use crate::{HostError, State, View};

/// The most switches that wait for a program to start.
const SWITCHES_MAX: usize = 64;

/// A switch of an output, and where its answer goes.
pub struct Switch {
    pub output: u16,
    pub on: bool,
    pub answer: oneshot::Sender<Result<(), HostError>>,
}

#[derive(Default)]
struct Orders {
    stopped: bool,
    /// Nobody reads them any more
    over: bool,
    switches: VecDeque<Switch>,
    /// The task of the job
    job: Option<Waker>,
    /// A linked job at work: a stop reaches also the batch that blocks the task
    linked: Option<Control>,
}

/// The job's side.
pub struct Desk {
    orders: Arc<Mutex<Orders>>,
    view: watch::Sender<View>,
}

/// Stops and switches a job, and shows how it goes. Each clone is a handle on the same job, of use on any thread.
#[derive(Clone)]
pub struct JobHandle {
    orders: Arc<Mutex<Orders>>,
    view: watch::Receiver<View>,
}

/// Nothing panics between two changes that belong together, so the orders are whole.
fn lock(orders: &Mutex<Orders>) -> MutexGuard<'_, Orders> {
    orders.lock().unwrap_or_else(PoisonError::into_inner)
}

impl JobHandle {
    /// How the job goes, over all its starts.
    pub fn view(&self) -> View {
        self.view.borrow().clone()
    }

    /// Waits until the view is as `is_so` says, or the job is over: the view then.
    pub async fn wait_for(&self, mut is_so: impl FnMut(&View) -> bool) -> View {
        let mut views = self.view.clone();
        let found = views.wait_for(|view| matches!(view.state, State::Over(_)) || is_so(view)).await;
        // an error says that the job is gone, and the last view stays
        found.map_or_else(|_| self.view(), |view| view.clone())
    }

    /// Ends the job, also between two starts of its program. What was put out is kept.
    pub fn stop(&self) {
        let mut orders = lock(&self.orders);
        orders.stopped = true;
        if let Some(control) = &orders.linked {
            control.stop();
        }
        let job = orders.job.take();
        drop(orders);
        job.into_iter().for_each(Waker::wake);
    }

    /// Switches an optional output, for this start of the program and each later one. While a program starts, it waits.
    ///
    /// # Errors
    ///
    /// There is no such output or it can't be off, the job is over, or too many switches wait.
    pub async fn switch(&self, output: u16, on: bool) -> Result<(), HostError> {
        let answered = self.order(output, on)?;
        answered.await.unwrap_or_else(|_| Err(PipelineErrorOwned::NoJob.into()))
    }

    /// Hands the order to the job, which answers it.
    fn order(&self, output: u16, on: bool) -> Result<oneshot::Receiver<Result<(), HostError>>, HostError> {
        let (answer, answered) = oneshot::channel();
        let mut orders = lock(&self.orders);
        if orders.over {
            return Err(PipelineErrorOwned::NoJob.into());
        }
        if orders.switches.len() >= SWITCHES_MAX {
            return Err(PipelineErrorOwned::Busy.into());
        }
        orders.switches.push_back(Switch { output, on, answer });
        let job = orders.job.take();
        drop(orders);
        job.into_iter().for_each(Waker::wake);
        Ok(answered)
    }
}

impl Desk {
    pub fn new() -> (Self, JobHandle) {
        let (view, seen) = watch::channel(View {
            state: State::Starts,
            status: StatusOwned::idle(),
            behind: None,
            done: None,
            restarts: 0,
            last_fault: None,
            runs: Vec::new(),
            is_source: false,
            opened: Vec::new(),
        });
        let orders = Arc::new(Mutex::new(Orders::default()));
        let handle = JobHandle { orders: Arc::clone(&orders), view: seen };
        (Self { orders, view }, handle)
    }

    /// Changes the view.
    pub fn tell(&self, change: impl FnOnce(&mut View)) {
        self.view.send_modify(change);
    }

    /// Whether the person stopped the job.
    pub fn is_stopped(&self) -> bool {
        lock(&self.orders).stopped
    }

    /// The next switch. The task of `cx` is woken for the next order, a stop too.
    pub fn next_switch(&self, cx: &Context<'_>) -> Option<Switch> {
        let mut orders = lock(&self.orders);
        orders.job = Some(cx.waker().clone());
        orders.switches.pop_front()
    }

    /// The task of `cx` is woken for the next order.
    pub fn wake(&self, cx: &Context<'_>) {
        lock(&self.orders).job = Some(cx.waker().clone());
    }

    /// `control` is that of a linked job at work.
    pub fn works_linked(&self, control: &Control) {
        let mut orders = lock(&self.orders);
        if orders.stopped {
            control.stop();
        }
        orders.linked = Some(control.clone());
    }

    /// What `work` gives; None when the person stops the job before.
    pub async fn unless_stopped<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        let mut work = pin!(work);
        std::future::poll_fn(|cx| {
            // before the look, so no stop is missed
            self.wake(cx);
            if self.is_stopped() {
                return Poll::Ready(None);
            }
            work.as_mut().poll(cx).map(Some)
        })
        .await
    }
}

impl Drop for Desk {
    /// Who waits for a switch hears that there is no job.
    fn drop(&mut self) {
        let mut orders = lock(&self.orders);
        orders.over = true;
        orders.linked = None;
        let waiting = std::mem::take(&mut orders.switches);
        drop(orders);
        drop(waiting);
        self.view.send_if_modified(|view| {
            let is_open = !matches!(view.state, State::Over(_));
            if is_open {
                view.state = State::Over(HowOwned::Cancelled);
            }
            is_open
        });
    }
}
