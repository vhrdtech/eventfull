//! A started program.

use core::time::Duration;

use eventfull_module_api::{Contract, GrantedOwned, Module, PermissionKindOwned, ReportOwned, ShapeOwned};
use eventfull_module_host::{
    AllowList, EndReason, Ended, LongCallError, ModuleClient, ModuleFile, OpenPart, OwnProcess, Running, ShownReport, StartError, Started,
    Starter, over, start,
};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::runtime::Handle;
use tokio::sync::{Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard};
use tokio_util::context::TokioContext;
use wire_weaver::CallContext;
use wire_weaver::call::{Error, ErrorKind, ItemStream};
use wire_weaver_client::WwClient;

use crate::link;

/// A module that runs as a program of its own, called through its contract's client `C`.
///
/// Any executor may poll its calls, also one that blocks a thread: the link itself runs on the tokio runtime it was started on.
/// That one must run on, so it has threads of its own, or another thread drives it.
///
/// A call that takes longer than [its limit](Self::with_answer_max) ends the program. This and every later call then give an
/// error whose [cause](Error::cause) is an [Ended]: why, and what the program wrote to standard error.
///
/// Dropped without [end](Self::end), the program is killed.
pub struct Program<C> {
    // dropped first: the link closes before the program is ended
    client: C,
    running: Running,
    open: Vec<OpenPart>,
    granted: Option<Vec<PermissionKindOwned>>,
    answer_max: Duration,
    runtime: Handle,
    /// The number of the last attach of a feed, held by the feed that runs.
    attaches: Mutex<u32>,
    /// Held for reading by calls that wait in the module, for writing while the streams of a feed open.
    waiting_calls: RwLock<()>,
}

/// A client has no text of its own.
impl<C> core::fmt::Debug for Program<C> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Program").field("running", &self.running).finish_non_exhaustive()
    }
}

impl<C: ModuleClient + WwClient> Program<C> {
    /// Starts the module `file` for `contract` if the person allows it in `list`, as [start] says. The list is asked now, not
    /// at the first poll.
    ///
    /// # Errors
    ///
    /// See [StartError]. Nothing is left running.
    ///
    /// # Panics
    ///
    /// Outside a tokio runtime with its I/O and its time on.
    pub fn start(
        list: &AllowList,
        file: &ModuleFile,
        contract: &Contract,
        starter: &Starter,
    ) -> impl Future<Output = Result<Self, StartError>> + use<C> {
        let started = start(list, file, contract, starter, link::<C>);
        let answer_max = contract.answer_max;
        async move { Ok(Self::of(started.await?, answer_max)) }
    }

    /// The program over `own`, a process of the app's own binary that the app started and confined itself, as [over] says.
    ///
    /// It asks no allow list and confines nothing. A module of others comes only by [start](Self::start).
    ///
    /// # Errors
    ///
    /// See [over]. The process is gone.
    ///
    /// # Panics
    ///
    /// Outside a tokio runtime with its time on.
    pub async fn over<R, W>(own: OwnProcess<R, W>, contract: &Contract, shape: &ShapeOwned) -> Result<Self, StartError>
    where
        R: AsyncRead + Send + 'static,
        W: AsyncWrite + Send + 'static,
    {
        Ok(Self::of(over(own, contract, shape, link::<C>).await?, contract.answer_max))
    }

    /// The program `started`, whose calls have `answer_max` each.
    fn of(started: Started<C>, answer_max: Duration) -> Self {
        let Started { client, running, open, granted } = started;
        Self {
            client,
            running,
            open,
            granted,
            answer_max,
            runtime: Handle::current(),
            attaches: Mutex::new(0),
            waiting_calls: RwLock::new(()),
        }
    }
}

impl<C> Program<C> {
    /// With another limit for each call than the contract's.
    #[must_use]
    pub fn with_answer_max(self, answer_max: Duration) -> Self {
        Self { answer_max, ..self }
    }

    /// The contract's client, for a call through [Self::call].
    pub const fn client(&self) -> &C {
        &self.client
    }

    /// The calls every module answers, with the same limit.
    pub const fn level(&self) -> Level<'_, C> {
        Level(self)
    }

    /// What this system leaves open to the program. Empty for a process of the [app's own](Self::over): the app knows what it left open.
    pub fn open(&self) -> &[OpenPart] {
        &self.open
    }

    /// Whether the app may open what `opener` names for the program: the person granted it before the start, or the process is
    /// of the [app's own](Self::over).
    pub fn may_open(&self, opener: &str) -> bool {
        let is_it = |kind: &PermissionKindOwned| matches!(kind, PermissionKindOwned::Opener(granted) if granted == opener);
        self.granted.as_ref().is_none_or(|granted| granted.iter().any(is_it))
    }

    /// What the program wrote to standard error so far, as [Running::said].
    pub fn said(&self) -> String {
        self.running.said()
    }

    /// Ends the program, as [Running::end] says. Jobs it still works on are gone.
    pub async fn end(self) -> Ended {
        let Self { client, running, .. } = self;
        drop(client);
        running.end().await
    }

    /// Waits until no other feed over this program runs, and gives the number of its last attach, 0 before the first. Raise
    /// it for each attach, and hold it until the feed is over: attaches to one program never overlap.
    pub async fn feed_turn(&self) -> MutexGuard<'_, u32> {
        self.attaches.lock().await
    }

    /// Hold this around a call that waits in the module for something to happen, such as for the bytes of a file. It waits
    /// while a feed [opens its streams](Self::opening_streams).
    pub async fn waiting_call(&self) -> RwLockReadGuard<'_, ()> {
        self.waiting_calls.read().await
    }

    /// Hold this while the streams of a feed open: a module opens a stream only when none of its calls runs, so calls that
    /// wait there one after the other would keep it from that for ever. It waits for the [ones](Self::waiting_call) under
    /// way, and no new one begins.
    pub async fn opening_streams(&self) -> RwLockWriteGuard<'_, ()> {
        self.waiting_calls.write().await
    }

    /// Runs `work` where the program's streams and timers find their runtime. It has no limit: what may hang in it goes
    /// through [call](Self::call).
    pub async fn run<T>(&self, work: impl Future<Output = T>) -> T {
        TokioContext::new(work, self.runtime.clone()).await
    }

    /// Waits for `call`, named `name` in messages, within the limit.
    ///
    /// # Errors
    ///
    /// That of the call, or how the program ended meanwhile.
    pub async fn call<T, E: From<Error>>(&self, name: &'static str, call: impl Future<Output = Result<T, E>>) -> Result<T, E> {
        let limited = async { self.running.call(name, self.answer_max, call).await };
        match TokioContext::new(limited, self.runtime.clone()).await {
            Ok(answer) => answer,
            Err(ended) => Err(E::from(lost(*ended))),
        }
    }
}

impl<C: ModuleClient> Program<C> {
    /// Waits for `call`, named `name` in messages, for as long as the module reports, as [Running::long_call] says. The limit
    /// from one report to the next is that of [with_answer_max](Self::with_answer_max).
    ///
    /// # Errors
    ///
    /// See [LongCallError]. The inner error is that of the call.
    pub async fn long_call<T, E>(
        &self,
        name: &'static str,
        call: impl Future<Output = Result<T, E>>,
        cancel: impl Future<Output = ()>,
        on_report: impl FnMut(ShownReport),
    ) -> Result<Result<T, E>, LongCallError> {
        let long = self.running.long_call(name, self.answer_max, &self.client, call, cancel, on_report);
        TokioContext::new(long, self.runtime.clone()).await
    }
}

/// The error of a call that `ended` left without an answer.
fn lost(ended: Ended) -> Error {
    let kind = if matches!(ended.reason, EndReason::OutOfTime { .. }) {
        ErrorKind::DeadlineExceeded
    } else {
        ErrorKind::Unavailable
    };
    Error::new(kind, ended)
}

/// The module level of a [Program], its calls with the same limit.
pub struct Level<'a, C>(&'a Program<C>);

impl<C: ModuleClient + Send + Sync> Module for Level<'_, C> {
    async fn shape(&self, cx: &CallContext) -> Result<ShapeOwned, Error> {
        self.0.call("shape", Module::shape(&self.0.client().level(), cx)).await
    }

    async fn granted(&self, cx: &CallContext, granted: GrantedOwned) -> Result<(), Error> {
        self.0.call("granted", Module::granted(&self.0.client().level(), cx, granted)).await
    }

    async fn progress(&self, cx: &CallContext) -> Result<ItemStream<ReportOwned>, Error> {
        self.0.call("progress", Module::progress(&self.0.client().level(), cx)).await
    }

    async fn settled(&self, cx: &CallContext) -> Result<(), Error> {
        self.0.call("settled", Module::settled(&self.0.client().level(), cx)).await
    }
}
