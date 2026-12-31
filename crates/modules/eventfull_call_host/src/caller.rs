//! A call made: the module started, called once and ended.

use std::collections::BTreeSet;
use std::pin::pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use eventfull_call_api::{CONTRACT, CallDoneOwned};
use eventfull_call_client::CallProgram;
use eventfull_module_host::{AllowList, EndReason, LongCallError, ShownReport, Starter};

use crate::{Agreed, CallFailed, taken};

/// Makes the calls of an app, one of each module at a time. Clones share that.
///
/// It keeps no program: each call starts the module and ends it, so a module keeps nothing between two calls.
#[derive(Debug, Clone)]
pub struct Caller {
    starter: Starter,
    answer_max: Duration,
    busy: Busy,
}

impl Caller {
    /// Starts modules as `starter` says.
    pub fn new(starter: Starter) -> Self {
        Self { starter, answer_max: CONTRACT.answer_max, busy: Busy::default() }
    }

    /// With another time a call may go on without a report than the contract's 10 s.
    #[must_use]
    pub fn with_answer_max(self, answer_max: Duration) -> Self {
        Self { answer_max, ..self }
    }

    /// Makes `call` once: starts its module if the person allows it in `list`, sends the call, waits for as long as the module
    /// reports, and ends the module. The list is asked now, not at the first poll.
    ///
    /// `on_report` gets a few reports a second, fit to be shown. When `cancel` is done, the module has a moment to give up the
    /// work; [std::future::pending] is a call nobody cancels. The answer comes when the module has ended.
    ///
    /// Dropped before it is done, the module is killed, and nobody knows how far the call got.
    ///
    /// # Errors
    ///
    /// See [CallFailed]. Nothing is left running, and nothing is sent again.
    ///
    /// # Panics
    ///
    /// Outside a tokio runtime with its I/O and its time on.
    pub fn call<C, R>(
        &self,
        list: &AllowList,
        call: Agreed,
        cancel: C,
        on_report: R,
    ) -> impl Future<Output = Result<CallDoneOwned, CallFailed>> + use<C, R>
    where
        C: Future<Output = ()>,
        R: FnMut(ShownReport),
    {
        let Agreed { file, called } = call;
        let turn = self.busy.turn(&file.shape.module);
        let answer_max = self.answer_max;
        let starting = turn.map(|turn| (turn, CallProgram::start(list, &file, &self.starter)));
        async move {
            let (_turn, starting) = starting.ok_or(CallFailed::Busy)?;
            let mut cancel = pin!(cancel);
            let cancelled = async {
                cancel.as_mut().await;
                None
            };
            let started = futures_lite::future::or(cancelled, async { Some(starting.await) }).await;
            let program = started.ok_or(CallFailed::Cancelled { sent: false })?;
            let program = program.map_err(|error| CallFailed::NotStarted(Box::new(error)))?;
            let program = program.with_answer_max(answer_max);
            let answer = program.call(called, cancel, on_report).await;
            let ended = program.end().await;
            match answer.map(taken) {
                // a link that broke is the end of the module, which says more than the error of the link
                Ok(Err(CallFailed::Unreadable { .. })) if !matches!(ended.reason, EndReason::Asked | EndReason::Killed) => {
                    Err(CallFailed::Lost(Box::new(ended)))
                }
                Ok(answer) => answer,
                Err(LongCallError::Cancelled) => Err(CallFailed::Cancelled { sent: true }),
                Err(LongCallError::Ended(ended)) => Err(CallFailed::Lost(ended)),
                // the program was started for this call alone
                Err(_) => Err(CallFailed::Busy),
            }
        }
    }
}

/// The ids of the modules that work on a call.
#[derive(Debug, Clone, Default)]
struct Busy(Arc<Mutex<BTreeSet<String>>>);

impl Busy {
    fn modules(&self) -> MutexGuard<'_, BTreeSet<String>> {
        // each change of the set is whole
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The right to call `module`. `None`: a call of it runs.
    fn turn(&self, module: &str) -> Option<Turn> {
        let is_free = self.modules().insert(module.to_owned());
        is_free.then(|| Turn { busy: self.clone(), module: module.to_owned() })
    }
}

/// The right to call a module, until it is dropped.
struct Turn {
    busy: Busy,
    module: String,
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.busy.modules().remove(&self.module);
    }
}
