//! A running module: a time limit on each call, and its end with everything it started.

use std::collections::VecDeque;
use std::future::poll_fn;
use std::path::PathBuf;
use std::pin::{Pin, pin};
use std::process::ExitStatus;
#[cfg(unix)]
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use std::{fmt, io, thread};

use eventfull_module_api::{Module, ReportOwned, misleads};
use exact_units::Bytes;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::watch;
use tokio::task::AbortHandle;
use tokio::time::{sleep_until, timeout};
use wire_weaver::CallContext;
use wire_weaver::call::ItemStream;

use crate::folder::{PrivateFolder, Taken, taken};
use crate::link::{AnyInput, AnyOutput, ErrorsPipe, InputPipe, Link, ModuleInput, ModuleOutput, OutputPipe, lock};
use crate::reports::Reports;
use crate::{ModuleClient, OwnEnd, ShownReport};
#[cfg(windows)]
use {
    crate::{Contained as Child, ContainedCommand as Command, ContainedJob},
    std::io::{PipeReader as ChildStdout, PipeReader as ChildStderr, PipeWriter as ChildStdin},
};

/// The bytes of standard error kept of a module, the last ones.
pub const SAID_MAX: usize = 64 << 10;

/// The bytes of standard error read at once.
const SAID_PIECE: usize = 8 << 10;

/// How long the host reads on after the end of a module. A program outside its group may hold standard error open.
const SAID_WAIT: Duration = Duration::from_secs(2);

/// How long an exit may take to show after the module closed its output. A module that closes it and stays costs this once.
const LEAVE_MAX: Duration = Duration::from_secs(2);

/// How long the answer to a call may take to be read after the module's exit was seen: it is in the pipe already.
const ANSWER_MAX: Duration = Duration::from_secs(5);

/// How long a killed module may take to be gone, its folders included. The system may hold a process that waits for a
/// broken disk for any time.
const GONE_MAX: Duration = Duration::from_secs(10);

/// How long the killed programs of a module's group are waited for.
#[cfg(unix)]
const CLEAR_MAX: Duration = Duration::from_secs(3);

/// The time between two looks at something the system gives no event for.
#[cfg(unix)]
const LOOK_AGAIN: Duration = Duration::from_millis(5);

/// The least time between two counts of the files of a module.
const COUNT_EVERY: Duration = Duration::from_millis(100);

/// How many times longer than a count the time after it is, so that many files take a fifth of one processor at most.
const COUNT_REST: u32 = 4;

/// How many counts may fail one after the other. One fails also when an honest module removes a file at that moment.
const UNCOUNTED_MAX: u32 = 10;

/// The reports taken before the host looks at the cancel, the answer and the limit again.
const REPORTS_AT_ONCE: usize = 16;

/// As good as never, for a limit past what the clock can count.
pub(crate) const FAR: Duration = Duration::from_hours(24 * 365 * 30);

/// A started module. Dropped without [end](Self::end), it is killed with the programs it started, as [end](Self::end)
/// tells. The drop does not wait: the folders of the module go a moment later.
///
/// The tokio runtime it was started on reads its pipes, so the module is killed when that runtime ends, whichever of the
/// two is dropped first.
pub struct Running {
    /// The program's name.
    name: String,
    process: Handle,
    stage: watch::Receiver<Stage>,
    link: Arc<Link>,
    said: Said,
    /// How long it may take to end by itself, or to give up a cancelled long call.
    exit_max: Duration,
    long: Mutex<Long>,
}

/// The long call of a module: there is one at a time.
enum Long {
    /// None runs.
    Free,
    /// One runs.
    Runs,
    /// The call of this name was given up, and the module did not say yet that its work is over.
    Unsettled(&'static str),
}

/// The right to make the long call. Dropped, it leaves what the next one finds.
struct LongTurn<'a> {
    long: &'a Mutex<Long>,
    /// The call whose work may still run.
    unsettled: Option<&'static str>,
}

impl Drop for LongTurn<'_> {
    fn drop(&mut self) {
        *lock(self.long) = self.unsettled.map_or(Long::Free, Long::Unsettled);
    }
}

impl fmt::Debug for Running {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut shown = f.debug_struct("Running");
        shown.field("name", &self.name);
        if let Some(id) = self.process.0.id() {
            shown.field("id", &id);
        }
        shown.finish_non_exhaustive()
    }
}

/// What came first of a call.
enum Raced<T> {
    Answer(T),
    OutOfTime,
    Exited,
}

/// How a long call that was in time came out.
enum Talked<T> {
    Answer(T),
    Cancelled,
}

impl Running {
    /// The running module and its pipes, on the tokio runtime of the caller.
    ///
    /// # Errors
    ///
    /// A pipe can't be read on the runtime. Then the module is gone.
    pub(crate) async fn of(launched: Launched, exit_max: Duration) -> io::Result<(Self, ModuleOutput, ModuleInput)> {
        let Launched { name, process, mut stage, input, output, errors, .. } = launched;
        let (input, output, errors) = match on_runtime(input, output, errors) {
            Ok(pipes) => pipes,
            Err(cause) => {
                process.0.kill();
                gone(&mut stage).await;
                return Err(cause);
            }
        };
        kill_with_runtime(&process, stage.clone());
        Ok(Self::linked(name, process, stage, Said::read(errors), exit_max, Box::pin(output), Box::pin(input)))
    }

    /// A process that the caller started, and its pipes. `end` is asked on the tokio runtime of the caller, and the process
    /// is killed when that runtime ends.
    pub(crate) fn over(
        name: String,
        end: Box<dyn OwnEnd>,
        output: AnyOutput,
        input: AnyInput,
        exit_max: Duration,
    ) -> (Self, ModuleOutput, ModuleInput) {
        let process = Arc::new(Process {
            held: Held::Own { end, told: OnceLock::new() },
            over: OnceLock::new(),
            files_max: Bytes::new(0),
        });
        let (tells, stage) = watch::channel(Stage::Runs);
        let watched = Handle(Arc::clone(&process));
        // nobody waits for it: it ends with the process or with the runtime, which kills the process
        drop(tokio::spawn(async move {
            watched.0.own_end().await;
            tells.send_replace(Stage::Gone(None));
        }));
        // its standard error is the caller's
        let said = Said::read(tokio::io::empty());
        Self::linked(name, Handle(process), stage, said, exit_max, output, input)
    }

    /// The running `process` with the link over its pipes.
    fn linked(
        name: String,
        process: Handle,
        stage: watch::Receiver<Stage>,
        said: Said,
        exit_max: Duration,
        output: AnyOutput,
        input: AnyInput,
    ) -> (Self, ModuleOutput, ModuleInput) {
        let link = Link::new(input);
        let running = Self {
            name,
            process,
            stage,
            link: Arc::clone(&link),
            said,
            exit_max,
            long: Mutex::new(Long::Free),
        };
        (running, ModuleOutput { pipe: output, link: Arc::clone(&link) }, ModuleInput(link))
    }

    /// Waits for `call`, named `name` in messages, at most `limit`.
    ///
    /// Several calls may wait at once, each with its own limit, also beside a [long one](Self::long_call).
    ///
    /// Dropped before it is done, it leaves the module running, and the module may still work on the call. A good answer
    /// is given also when the module ended right after it.
    ///
    /// An error of the client may be its last: it lets go of the link after a message it can't read, or when the module
    /// closed its side. Then the module is killed, this still gives the client's error, and the next call gives
    /// [EndReason::LinkLost].
    ///
    /// # Errors
    ///
    /// The module took longer or ended meanwhile. Then it is killed, and this gives how. Nothing can be called after:
    /// every later call gives the same end.
    pub fn call<T, E>(
        &self,
        name: &'static str,
        limit: Duration,
        call: impl Future<Output = Result<T, E>>,
    ) -> impl Future<Output = Result<Result<T, E>, Box<Ended>>> {
        // the calls of a client make futures of 16 KB, kept out of the caller's
        Box::pin(self.limited(name, limit, call))
    }

    /// [Self::call] itself.
    async fn limited<T, E>(
        &self,
        name: &'static str,
        limit: Duration,
        call: impl Future<Output = Result<T, E>>,
    ) -> Result<Result<T, E>, Box<Ended>> {
        let work = async { timeout(limit, call).await.ok() };
        let answer = self.race(work, EndReason::OutOfTime { call: name, limit }).await?;
        self.kill_without_link(answer.is_err());
        Ok(answer)
    }

    /// Waits for `call`, named `name` in messages, for as long as the module reports: `limit` counts from its last report,
    /// at first from when its reports are opened. A module that is slow to open them has that much less for the first one.
    ///
    /// The host opens the module's reports before it makes the call. Every report counts as a sign of life, the same text
    /// for hours too: then the person cancels. `on_report` gets a few of them a second, fit to be shown; a newer one
    /// replaces one that waits, and what waits when the answer comes is not shown any more. When the reports end or fail,
    /// the limit counts on from the last one.
    ///
    /// When `cancel` is done, the call is dropped, which tells the module, and the module has the contract's time to end
    /// ([Contract::exit_max](eventfull_module_api::Contract::exit_max)) to give up the work.
    /// [std::future::pending] is a call nobody cancels.
    ///
    /// Dropped before it is done, it leaves the module running. The next long call then first waits as after a cancel. Is
    /// `cancel` done during that wait, this gives [LongCallError::Cancelled] at once, `call` is never made, and the wait
    /// is left to the long call after it.
    ///
    /// An honest module sends no report of a cancelled or dropped call to the next one: the reports of that are opened only
    /// after the module said that the old work is over. The host can't tell whose a report is, so a module that lies there,
    /// or reports after it answered, can have such a report shown at the next call and give that its whole `limit` again.
    ///
    /// # Errors
    ///
    /// See [LongCallError].
    pub fn long_call<C: ModuleClient, T, E>(
        &self,
        name: &'static str,
        limit: Duration,
        client: &C,
        call: impl Future<Output = Result<T, E>>,
        cancel: impl Future<Output = ()>,
        on_report: impl FnMut(ShownReport),
    ) -> impl Future<Output = Result<Result<T, E>, LongCallError>> {
        Box::pin(self.long_limited(name, limit, client, call, cancel, on_report))
    }

    /// [Self::long_call] itself.
    async fn long_limited<C: ModuleClient, T, E>(
        &self,
        name: &'static str,
        limit: Duration,
        client: &C,
        call: impl Future<Output = Result<T, E>>,
        cancel: impl Future<Output = ()>,
        on_report: impl FnMut(ShownReport),
    ) -> Result<Result<T, E>, LongCallError> {
        if let Some(reason) = self.process.0.over.get() {
            return Err(LongCallError::Ended(Box::new(self.finish(reason.clone()).await)));
        }
        let mut turn = self.long_turn().ok_or(LongCallError::Busy)?;
        let mut cancel = pin!(cancel);
        if let Some(before) = turn.unsettled {
            // cancelled meanwhile, the old work is still not over: the turn keeps its name
            unless(cancel.as_mut(), self.settle(before, client)).await.ok_or(LongCallError::Cancelled)??;
        }
        // until it answered
        turn.unsettled = Some(name);
        let open = async {
            // without reports the limit still holds, and a broken link shows in the call itself
            client.level().progress(&CallContext::local()).await.ok()
        };
        let talk = talk(limit, open, call, cancel, on_report);
        let talked = self.race(talk, EndReason::OutOfTime { call: name, limit }).await?;
        match talked {
            Ok(Talked::Answer(answer)) => {
                turn.unsettled = None;
                Ok(Ok(answer))
            }
            Ok(Talked::Cancelled) => {
                self.settle(name, client).await?;
                turn.unsettled = None;
                Err(LongCallError::Cancelled)
            }
            Err(error) => {
                self.kill_without_link(true);
                Ok(Err(error))
            }
        }
    }

    /// The right to make a long call. `None`: one runs.
    fn long_turn(&self) -> Option<LongTurn<'_>> {
        let before = std::mem::replace(&mut *lock(&self.long), Long::Runs);
        let unsettled = match before {
            Long::Runs => return None,
            Long::Free => None,
            Long::Unsettled(name) => Some(name),
        };
        Some(LongTurn { long: &self.long, unsettled })
    }

    /// Waits until the module gave up the work of the dropped long call `name`. One that does not in time, or answers with
    /// an error, is ended.
    async fn settle<C: ModuleClient>(&self, name: &'static str, client: &C) -> Result<(), Box<Ended>> {
        let limit = self.exit_max;
        let ignored = EndReason::IgnoredCancel { call: name, limit };
        let settled = async { timeout(limit, client.level().settled(&CallContext::local())).await.ok() };
        if self.race(settled, ignored).await?.is_ok() {
            return Ok(());
        }
        let reason = if self.link_is_lost() {
            EndReason::LinkLost
        } else {
            EndReason::Unsettled { call: name }
        };
        Err(Box::new(self.finish(reason).await))
    }

    /// Kills the module when the client `failed` because the link is gone.
    fn kill_without_link(&self, failed: bool) {
        if failed && self.link_is_lost() {
            self.process.0.end_for(EndReason::LinkLost);
        }
    }

    /// Whether either side closed the link.
    fn link_is_lost(&self) -> bool {
        self.link.was_asked() || self.link.has_left()
    }

    /// Waits for the answer of `work`, or for the end of the module. `None` from `work` is out of time: then the module is
    /// ended for `late`. A client that let go of the link does not end the module here.
    pub(crate) async fn race<T, E>(
        &self,
        work: impl Future<Output = Option<Result<T, E>>>,
        late: EndReason,
    ) -> Result<Result<T, E>, Box<Ended>> {
        if let Some(reason) = self.process.0.over.get() {
            return Err(Box::new(self.finish(reason.clone()).await));
        }
        if self.link.was_asked() {
            // the call before heard only its error, and the client let go after it
            return Err(Box::new(self.finish(EndReason::LinkLost).await));
        }
        let mut stage = self.stage.clone();
        let raced = {
            let mut work = pin!(work);
            let mut exit = pin!(exited(&mut stage));
            let first = poll_fn(|cx| {
                if let Poll::Ready(answer) = work.as_mut().poll(cx) {
                    return Poll::Ready(answer.map_or(Raced::OutOfTime, Raced::Answer));
                }
                exit.as_mut().poll(cx).map(|()| Raced::Exited)
            })
            .await;
            match first {
                // it may have answered before it ended, and the client did not come to read that yet
                Raced::Exited => match timeout(ANSWER_MAX, work).await {
                    Ok(Some(Ok(answer))) => Raced::Answer(Ok(answer)),
                    Ok(Some(Err(_)) | None) | Err(_) => Raced::Exited,
                },
                first => first,
            }
        };
        let reason = match raced {
            Raced::Answer(answer) => {
                // the client may see the closed link before the system tells the exit: then its error says only that
                let broken = answer.is_err() && self.has_left();
                let exited = broken && timeout(LEAVE_MAX, exited(&mut stage)).await.is_ok();
                // another call, or the count of the files, may have ended the module meanwhile
                let ended = answer.is_err() && self.process.0.over.get().is_some();
                if !exited && !ended {
                    return Ok(answer);
                }
                EndReason::ByItself
            }
            Raced::OutOfTime => late,
            // the client let go first: the module only did what the closed input asks
            Raced::Exited if self.link.was_asked() => EndReason::LinkLost,
            Raced::Exited => EndReason::ByItself,
        };
        Err(Box::new(self.finish(reason).await))
    }

    /// Ends the module: closes its input, waits for as long as its contract gives, then kills what is left of it and
    /// of the programs it started. Its folders are removed after that. A contract's safe stop is a [call](Self::call)
    /// the contract's host makes before.
    ///
    /// Drop the client first: the input is closed here even when it is kept, and its calls fail from then on.
    ///
    /// A module that ended before this was called gives [EndReason::ByItself], unless its client was dropped before that:
    /// the closed input asked it to end.
    ///
    /// On Unix this reaches the module itself and its process group. A program that left the group with `setsid` or
    /// `setpgid`, or that a module started after it left the group itself, may live on, in the module's confinement:
    /// [OpenPart::Detached](crate::OpenPart::Detached). On Windows the job holds every program the module started.
    ///
    /// It takes the contract's time and a moment more, on a PC under full load or with a broken disk up to 15 seconds. A process
    /// the system can't end by then, or a folder it can't remove, stays, and [Ended::status] may be `None`.
    pub async fn end(self) -> Ended {
        if let Some(reason) = self.process.0.over.get() {
            return self.finish(reason.clone()).await;
        }
        let reason = if self.ended_unasked().await {
            EndReason::ByItself
        } else {
            self.link.close();
            if timeout(self.exit_max, exited(&mut self.stage.clone())).await.is_ok() {
                EndReason::Asked
            } else {
                EndReason::Killed
            }
        };
        self.finish(reason).await
    }

    /// Whether the module closed its side of the link while nobody asked it to end.
    fn has_left(&self) -> bool {
        self.link.has_left() && !self.link.was_asked()
    }

    /// Whether the module ended while nobody asked it to. The watching thread may not have told yet, so the system and
    /// the link are asked too.
    async fn ended_unasked(&self) -> bool {
        if self.link.was_asked() {
            return false;
        }
        let ended = !matches!(*self.stage.borrow(), Stage::Runs) || self.process.0.has_ended();
        ended || (self.has_left() && timeout(LEAVE_MAX, exited(&mut self.stage.clone())).await.is_ok())
    }

    /// What the module wrote to standard error so far, at most the last [SAID_MAX] bytes, without control characters
    /// but the line feed.
    pub fn said(&self) -> String {
        self.said.text()
    }

    /// Kills what is left and tells how it ended: for `reason`, unless it was ended for another one before. Called again, it
    /// tells the same.
    pub(crate) async fn finish(&self, reason: EndReason) -> Ended {
        let reason = self.process.0.end_for(reason);
        self.link.close();
        let status = gone(&mut self.stage.clone()).await;
        self.said.drain().await;
        let reason = if wrote_too_large_a_file(status) && matches!(reason, EndReason::ByItself | EndReason::Asked) {
            EndReason::TooMuchWritten { limit: self.process.0.files_max }
        } else {
            reason
        };
        Ended {
            reason,
            status,
            said: self.said.text(),
            told: self.process.0.told(),
        }
    }
}

/// Whether the system ended the module because one file grew past its limit.
#[cfg(unix)]
fn wrote_too_large_a_file(status: Option<ExitStatus>) -> bool {
    use std::os::unix::process::ExitStatusExt;

    status.and_then(|status| status.signal()) == Some(rustix::process::Signal::XFSZ.as_raw())
}

/// Whether the system ended the module because one file grew past its limit. Windows has no such limit.
#[cfg(windows)]
const fn wrote_too_large_a_file(_status: Option<ExitStatus>) -> bool {
    false
}

/// The time `limit` from now.
fn after(limit: Duration) -> tokio::time::Instant {
    let now = tokio::time::Instant::now();
    now.checked_add(limit).unwrap_or_else(|| now + FAR)
}

/// What `work` gives. `None`: `cancel` was done first, and `work` is dropped.
async fn unless<T>(mut cancel: Pin<&mut impl Future<Output = ()>>, work: impl Future<Output = T>) -> Option<T> {
    let mut work = pin!(work);
    poll_fn(|cx| {
        if let Poll::Ready(done) = work.as_mut().poll(cx) {
            return Poll::Ready(Some(done));
        }
        cancel.as_mut().poll(cx).map(|()| None)
    })
    .await
}

/// Opens the reports, makes the `call` and waits for its answer, at most `limit` from the last report, at first from now.
/// `None`: out of time.
async fn talk<T, E>(
    limit: Duration,
    open: impl Future<Output = Option<ItemStream<ReportOwned>>>,
    call: impl Future<Output = Result<T, E>>,
    cancel: impl Future<Output = ()>,
    on_report: impl FnMut(ShownReport),
) -> Option<Result<Talked<T>, E>> {
    let mut cancel = pin!(cancel);
    let mut late = pin!(sleep_until(after(limit)));
    let opened = {
        let mut open = pin!(open);
        poll_fn(|cx| {
            if cancel.as_mut().poll(cx).is_ready() {
                return Poll::Ready(Some(Talked::Cancelled));
            }
            if let Poll::Ready(stream) = open.as_mut().poll(cx) {
                return Poll::Ready(Some(Talked::Answer(stream)));
            }
            late.as_mut().poll(cx).map(|()| None)
        })
        .await
    };
    let stream = match opened? {
        Talked::Answer(stream) => stream,
        Talked::Cancelled => return Some(Ok(Talked::Cancelled)),
    };
    let mut listening = Listening { stream, reports: Reports::new(), on_report };
    let mut call = pin!(call);
    let mut show = pin!(sleep_until(after(FAR)));
    poll_fn(|cx| {
        if cancel.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Some(Ok(Talked::Cancelled)));
        }
        // before the answer: the last report comes just before it
        if listening.poll_reports(cx) {
            late.as_mut().reset(after(limit));
        }
        if let Poll::Ready(answer) = call.as_mut().poll(cx) {
            // another thread reads the link: a report and the answer behind it may both have come since the look above
            listening.poll_reports(cx);
            return Poll::Ready(Some(answer.map(Talked::Answer)));
        }
        while let Some(due) = listening.reports.due() {
            show.as_mut().reset(due.into());
            if show.as_mut().poll(cx).is_pending() {
                break;
            }
            listening.show_late();
        }
        late.as_mut().poll(cx).map(|()| None)
    })
    .await
}

/// The reports of a long call, and who is shown them.
struct Listening<F> {
    /// `None` once it ended or failed, or where it did not open.
    stream: Option<ItemStream<ReportOwned>>,
    reports: Reports,
    on_report: F,
}

impl<F: FnMut(ShownReport)> Listening<F> {
    /// Takes the reports that are there, [REPORTS_AT_ONCE] at most. Whether one came.
    fn poll_reports(&mut self, cx: &mut Context<'_>) -> bool {
        let mut came = false;
        for _ in 0..REPORTS_AT_ONCE {
            let Some(stream) = self.stream.as_mut() else {
                return came;
            };
            match stream.as_mut().poll_next(cx) {
                Poll::Ready(Some(Ok(report))) => {
                    came = true;
                    if let Some(shown) = self.reports.take(report, now()) {
                        (self.on_report)(shown);
                    }
                }
                Poll::Ready(Some(Err(_)) | None) => self.stream = None,
                Poll::Pending => return came,
            }
        }
        // there may be more, and nothing else would wake this again
        cx.waker().wake_by_ref();
        came
    }

    /// Shows the report that was kept until now.
    fn show_late(&mut self) {
        if let Some(shown) = self.reports.late(now()) {
            (self.on_report)(shown);
        }
    }
}

/// The time of the runtime's clock, as [Reports] takes it.
fn now() -> Instant {
    tokio::time::Instant::now().into_std()
}

/// Kills `process` once the runtime of the caller ends, if the module still runs then.
///
/// Tokio reads the pipes of a process on Windows with calls that wait in its threads, and a dropped runtime waits for
/// those threads without a limit. Only the end of the module ends such a call. A runtime drops its tasks before it waits.
fn kill_with_runtime(process: &Handle, mut stage: watch::Receiver<Stage>) {
    let process = Handle(Arc::clone(&process.0));
    // nobody waits for it: it ends with the module or with the runtime
    drop(tokio::spawn(async move {
        exited(&mut stage).await;
        drop(process);
    }));
}

/// The host's ends of a module's pipes on the tokio runtime of the caller.
#[cfg(unix)]
fn on_runtime(input: ChildStdin, output: ChildStdout, errors: ChildStderr) -> io::Result<(InputPipe, OutputPipe, ErrorsPipe)> {
    Ok((InputPipe::from_std(input)?, OutputPipe::from_std(output)?, ErrorsPipe::from_std(errors)?))
}

/// The host's ends of a module's pipes, read and written as files: a call that waits does so on a thread of the runtime.
#[cfg(windows)]
#[expect(clippy::unnecessary_wraps, reason = "the other systems register each pipe, which may fail")]
fn on_runtime(input: ChildStdin, output: ChildStdout, errors: ChildStderr) -> io::Result<(InputPipe, OutputPipe, ErrorsPipe)> {
    use std::os::windows::io::OwnedHandle;

    let file = |end: OwnedHandle| tokio::fs::File::from_std(end.into());
    Ok((file(input.into()), file(output.into()), file(errors.into())))
}

/// Waits until the module's process ended, by itself or killed.
async fn exited(stage: &mut watch::Receiver<Stage>) {
    // an error says that the watching thread is gone, which it is only after the process
    drop(stage.wait_for(|stage| !matches!(stage, Stage::Runs)).await);
}

/// Waits at most [GONE_MAX] until nothing is left of the module. Its status, if the system told it by then.
async fn gone(stage: &mut watch::Receiver<Stage>) -> Option<ExitStatus> {
    // out of time: the stage below says how far it came
    drop(timeout(GONE_MAX, stage.wait_for(|stage| matches!(stage, Stage::Gone(_)))).await);
    match *stage.borrow() {
        Stage::Runs => None,
        Stage::Exited(status) | Stage::Gone(status) => status,
    }
}

/// How far the end of a module is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    /// Its process runs.
    Runs,
    /// Its process ended, and its group was killed.
    Exited(Option<ExitStatus>),
    /// Its group and its folders are gone, as far as the system let them.
    Gone(Option<ExitStatus>),
}

/// The process of a module, killed when this drops. Needs no runtime and does not wait.
pub(crate) struct Handle(Arc<Process>);

impl Drop for Handle {
    fn drop(&mut self) {
        self.0.kill();
    }
}

/// The process of a module, shared by [Running] and the thread that watches it.
struct Process {
    held: Held,
    /// Why the host ended it, the first reason.
    over: OnceLock<EndReason>,
    /// The most its files may take.
    files_max: Bytes<u64>,
}

/// Who can end a process.
enum Held {
    /// The host started it.
    Started { id: u32, group: Arc<Mutex<Group>> },
    /// The caller started it.
    Own {
        end: Box<dyn OwnEnd>,
        /// Why it ended, once it did.
        told: OnceLock<String>,
    },
}

impl Process {
    /// Kills the module and the programs it started. After its end this does nothing.
    fn kill(&self) {
        match &self.held {
            Held::Started { group, .. } => lock(group).kill(),
            Held::Own { end, told } => {
                if told.get().is_none() {
                    end.kill();
                }
            }
        }
    }

    /// The process id, of one the host started.
    const fn id(&self) -> Option<u32> {
        match &self.held {
            Held::Started { id, .. } => Some(*id),
            Held::Own { .. } => None,
        }
    }

    /// Whether the process ended, as far as it is known at once.
    fn has_ended(&self) -> bool {
        match &self.held {
            Held::Started { group, .. } => lock(group).has_ended(),
            Held::Own { told, .. } => told.get().is_some(),
        }
    }

    /// Waits until the process that the caller started is gone. For one of the host's own it waits for ever: its thread tells.
    async fn own_end(&self) {
        poll_fn(|cx| match &self.held {
            Held::Started { .. } => Poll::Pending,
            Held::Own { end, told } => end.poll_ended(cx).map(|why| {
                told.get_or_init(|| shown_text(why.as_bytes()));
            }),
        })
        .await;
    }

    /// What the caller said of the end of its process.
    fn told(&self) -> Option<String> {
        match &self.held {
            Held::Started { .. } => None,
            Held::Own { told, .. } => told.get().cloned(),
        }
    }

    /// Kills the module for `reason`, and gives the reason that counts: the first one.
    fn end_for(&self, reason: EndReason) -> EndReason {
        let first = self.over.get_or_init(|| reason).clone();
        self.kill();
        first
    }
}

/// The process group of a module, whose id is that of its first process.
#[cfg(unix)]
struct Group {
    /// `None` once the first process was waited for: from then on the id may belong to another program.
    leader: Option<rustix::process::Pid>,
}

#[cfg(unix)]
impl Group {
    /// Starts `command` in a group of its own.
    fn spawn(mut command: Command) -> io::Result<(Child, Self)> {
        use std::os::unix::process::CommandExt;

        let child = command.process_group(0).spawn()?;
        let leader = Some(rustix::process::Pid::from_child(&child));
        Ok((child, Self { leader }))
    }

    /// Kills every process of the group, and the first one wherever it is: it may have moved to another group itself.
    fn kill(&mut self) {
        use rustix::process::{Signal, kill_process, kill_process_group};

        if let Some(leader) = self.leader {
            for killed in [kill_process_group(leader, Signal::KILL), kill_process(leader, Signal::KILL)] {
                match killed {
                    // an error says that there is nothing left to kill
                    Ok(()) | Err(_) => {}
                }
            }
        }
    }

    /// Whether the first process ended, as far as the system tells at once.
    fn has_ended(&self) -> bool {
        use rustix::process::{WaitId, WaitIdOptions, waitid};

        let options = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT | WaitIdOptions::NOHANG;
        self.leader.is_none_or(|leader| matches!(waitid(WaitId::Pid(leader), options), Ok(Some(_))))
    }

    /// Waits for the end of `child`, kills what it leaves in its group, and only then lets the system reuse its id.
    fn wait(group: &Mutex<Self>, child: &mut Child) -> Option<ExitStatus> {
        use rustix::process::{WaitId, WaitIdOptions, waitid};

        let leader = rustix::process::Pid::from_child(child);
        let waited = loop {
            match waitid(WaitId::Pid(leader), WaitIdOptions::EXITED | WaitIdOptions::NOWAIT) {
                Err(rustix::io::Errno::INTR) => {}
                waited => break waited,
            }
        };
        let status = {
            let mut group = lock(group);
            // an error: the app lets the system reap its children, so the id may be another program's already
            if waited.is_ok() {
                group.kill();
            }
            group.leader = None;
            // the process ended, so this does not wait
            child.wait().ok()
        };
        let start = std::time::Instant::now();
        // the id stays the group's for as long as one of its processes is there
        while waited.is_ok() && rustix::process::test_kill_process_group(leader).is_ok() && start.elapsed() < CLEAR_MAX {
            std::thread::sleep(LOOK_AGAIN);
        }
        status
    }
}

/// The job of a module: its processes end when the job closes.
#[cfg(windows)]
struct Group {
    /// `None` once the job is closed.
    job: Option<ContainedJob>,
}

#[cfg(windows)]
impl Group {
    /// Starts `command`, which is in its job from the start.
    fn spawn(command: Command) -> io::Result<(Child, Self)> {
        let (child, job) = command.spawn()?;
        Ok((child, Self { job: Some(job) }))
    }

    /// Closes the job, which ends every process in it.
    fn kill(&mut self) {
        drop(self.job.take());
    }

    /// Whether the job is closed. A process that ended a moment ago is only seen by the watching thread and the link.
    fn has_ended(&self) -> bool {
        self.job.is_none()
    }

    /// Waits for the end of `child` and ends what it left in its job. A closed job ends its processes with the exit code
    /// 0, which reads as a success, so a module the host killed has no status.
    fn wait(group: &Mutex<Self>, child: &mut Child) -> Option<ExitStatus> {
        let status = child.wait().ok();
        let mut group = lock(group);
        let killed = group.has_ended();
        group.kill();
        if killed { None } else { status }
    }
}

/// A module just started, before a runtime reads its pipes. Dropped, it is killed.
pub(crate) struct Launched {
    name: String,
    process: Handle,
    stage: watch::Receiver<Stage>,
    input: ChildStdin,
    output: ChildStdout,
    errors: ChildStderr,
    /// When its process was started.
    pub(crate) started: Instant,
}

/// What the watching thread does after the start: it waits for the end of the module and clears up behind it.
pub(crate) struct Watched {
    child: Child,
    group: Arc<Mutex<Group>>,
    stage: watch::Sender<Stage>,
    folders: PrivateFolder,
    /// `None`: the system itself keeps the module from writing any file.
    counting: Option<Counting>,
    /// The look at its size ends when this closes.
    #[cfg(target_os = "macos")]
    _sized: Option<SyncSender<()>>,
}

/// What a module may use, as far as the host sees to it.
pub(crate) struct Limits {
    /// Its memory, held from outside where the system has no limit for it.
    #[cfg(target_os = "macos")]
    pub(crate) memory: Option<Bytes<u64>>,
    /// What its files may take together, 0 without the permission.
    pub(crate) files: Bytes<u64>,
    /// Its working folder.
    pub(crate) work: PathBuf,
    /// Whether the system closes to the module what it was not granted, so that nothing needs a count without files.
    pub(crate) files_closed: bool,
}

/// The thread that counts what a module writes.
struct Counting {
    /// Dropped, it ends the thread.
    alive: SyncSender<()>,
    thread: thread::JoinHandle<()>,
}

impl Counting {
    /// Counts the files in `work` until the end of `process`, and ends it when they take more than it may write.
    fn start(process: &Arc<Process>, work: PathBuf) -> io::Result<Self> {
        let process = Arc::clone(process);
        let (alive, ends) = sync_channel(1);
        let thread = thread::Builder::new().name("module files".into()).spawn(move || {
            if let Some(reason) = count(&work, process.files_max, &ends) {
                process.end_for(reason);
            }
        })?;
        Ok(Self { alive, thread })
    }

    /// Waits until nothing is counted any more.
    fn stop(self) {
        drop(self.alive);
        // it says nothing, and the module is gone
        drop(self.thread.join());
    }
}

/// Ends `process` once it takes more memory than `max`, until what this gives drops.
#[cfg(target_os = "macos")]
fn hold_size(process: &Arc<Process>, max: Bytes<u64>) -> io::Result<SyncSender<()>> {
    let process = Arc::clone(process);
    let (alive, ends) = sync_channel(1);
    thread::Builder::new().name("module size".into()).spawn(move || {
        let runs = || process.id().filter(|_| !process.has_ended());
        if crate::size::grows_past(max, runs, &ends) {
            process.end_for(EndReason::TooMuchMemory { limit: max });
        }
    })?;
    Ok(alive)
}

/// Counts the files in `work` again and again, until they take more than `max` or can't be counted: gives why the module must
/// end. `None`: `ends` said that it ended.
///
/// Too many files or too deep folders end it at the first count: big files may stand behind them. Any other error may pass.
fn count(work: &std::path::Path, max: Bytes<u64>, ends: &Receiver<()>) -> Option<EndReason> {
    let mut uncounted = 0;
    loop {
        let start = Instant::now();
        let counted = taken(work, max);
        let rest = rest(start.elapsed(), counted.is_ok());
        match counted {
            Ok(Taken::Within) => uncounted = 0,
            Ok(Taken::TooMuch) => return Some(EndReason::TooMuchWritten { limit: max }),
            Err(cause) => {
                uncounted += 1;
                if cause.kind() == io::ErrorKind::QuotaExceeded || uncounted >= UNCOUNTED_MAX {
                    return Some(EndReason::Uncountable { cause: cause.kind() });
                }
            }
        }
        if ends.recv_timeout(rest) != Err(RecvTimeoutError::Timeout) {
            return None;
        }
    }
}

/// The time between a count that took `took` and the next. One that failed waited more than it worked, and is no reason to let
/// the module go on for longer.
fn rest(took: Duration, counted: bool) -> Duration {
    if counted {
        COUNT_EVERY.max(took.saturating_mul(COUNT_REST))
    } else {
        COUNT_EVERY
    }
}

/// Starts `command`, whose three standard streams are pipes, as the program `name` within `limits`. `folders` go after its
/// end.
///
/// The caller is the thread that then runs [Watched::run], and must live as long as the module: Linux ends the module
/// when the thread that started it ends.
///
/// # Errors
///
/// The process can't be started or, on Linux, not be noted for a later start of the app, or its files can't be counted. Then
/// `folders` are gone.
pub(crate) fn launch(command: Command, name: String, limits: Limits, folders: PrivateFolder) -> io::Result<(Launched, Watched)> {
    let started = Instant::now();
    let (mut child, group) = Group::spawn(command)?;
    let (id, group) = (child.id(), Arc::new(Mutex::new(group)));
    let process = Arc::new(Process {
        held: Held::Started { id, group: Arc::clone(&group) },
        over: OnceLock::new(),
        files_max: limits.files,
    });
    let handle = Handle(Arc::clone(&process));
    let pipes = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let (stage, seen) = watch::channel(Stage::Runs);
    let nothing_to_count = limits.files_closed && limits.files.get() == 0;
    let counting = if nothing_to_count {
        Ok(None)
    } else {
        Counting::start(&process, limits.work).map(Some)
    };
    #[cfg(target_os = "macos")]
    let (counting, sized) = match limits.memory.map(|max| hold_size(&process, max)).transpose() {
        Ok(sized) => (counting, sized),
        Err(cause) => (Err(cause), None),
    };
    #[cfg(target_os = "linux")]
    let counting = counting.and_then(|counting| crate::leftover::note(folders.path(), id).map(|()| counting));
    let (counting, uncounted) = match counting {
        Ok(counting) => (counting, None),
        Err(cause) => (None, Some(cause)),
    };
    let watched = Watched {
        child,
        group,
        stage,
        folders,
        counting,
        #[cfg(target_os = "macos")]
        _sized: sized,
    };
    if let Some(cause) = uncounted {
        drop(handle);
        watched.run();
        return Err(cause);
    }
    let (Some(input), Some(output), Some(errors)) = pipes else {
        drop(handle);
        watched.run();
        return Err(io::Error::other("the pipes of the process were not made"));
    };
    Ok((
        Launched {
            name,
            process: handle,
            stage: seen,
            input,
            output,
            errors,
            started,
        },
        watched,
    ))
}

impl Watched {
    /// Waits for the end of the module, then ends the programs it left and removes its folders.
    pub(crate) fn run(self) {
        let Self { mut child, group, stage, folders, counting, .. } = self;
        let status = Group::wait(&group, &mut child);
        stage.send_replace(Stage::Exited(status));
        // or it would find the folders half removed
        if let Some(counting) = counting {
            counting.stop();
        }
        // on Windows its container, whose name the folders keep, so that a later start of the app finds what is left
        drop(child);
        drop(folders);
        stage.send_replace(Stage::Gone(status));
    }
}

/// The standard error of a module, read all the time so that the module never waits for it.
struct Said {
    tail: Arc<Mutex<Tail>>,
    reader: AbortHandle,
    /// Closed once the reading ended.
    reading: watch::Receiver<()>,
}

impl Said {
    /// Reads `errors` on the runtime of the caller.
    fn read(errors: impl AsyncRead + Send + Unpin + 'static) -> Self {
        let tail = Arc::new(Mutex::new(Tail::default()));
        let (reads, reading) = watch::channel(());
        let kept = Arc::clone(&tail);
        let reader = tokio::spawn(async move {
            read_all(errors, kept).await;
            drop(reads);
        });
        Self { tail, reader: reader.abort_handle(), reading }
    }

    /// The kept bytes as text.
    fn text(&self) -> String {
        let tail = lock(&self.tail).clone();
        tail.into_text()
    }

    /// Waits at most [SAID_WAIT] for the end of standard error, then stops reading.
    async fn drain(&self) {
        // nothing is ever sent: this ends with the reading, also when that was stopped
        if timeout(SAID_WAIT, self.reading.clone().changed()).await.is_err() {
            self.reader.abort();
        }
    }
}

impl Drop for Said {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

/// Reads `errors` to its end into `tail`.
async fn read_all(mut errors: impl AsyncRead + Unpin, tail: Arc<Mutex<Tail>>) {
    let mut piece = vec![0; SAID_PIECE];
    // an error ends the reading like the end of the pipe: the module's exit tells the rest
    while let Ok(read @ 1..) = errors.read(&mut piece).await {
        lock(&tail).push(piece.get(..read).unwrap_or_default());
    }
}

/// The last [SAID_MAX] bytes of a stream.
#[derive(Debug, Clone, Default)]
struct Tail {
    bytes: VecDeque<u8>,
    /// Whether bytes before the kept ones were dropped.
    cut: bool,
}

impl Tail {
    /// Adds `piece` and drops what is too much at the front.
    fn push(&mut self, piece: &[u8]) {
        self.bytes.extend(piece);
        let over = self.bytes.len().saturating_sub(SAID_MAX);
        if over > 0 {
            self.bytes.drain(..over);
            self.cut = true;
        }
    }

    /// The bytes as text of at most [SAID_MAX] bytes, begun at a whole character. Characters that could change how the
    /// text around them is shown are replaced.
    fn into_text(self) -> String {
        let bytes = Vec::from(self.bytes);
        // of a character cut in two at most three bytes are left, each 0b10xx_xxxx
        let rest = if self.cut {
            bytes.iter().take(3).take_while(|byte| **byte & 0b1100_0000 == 0b1000_0000).count()
        } else {
            0
        };
        let text = String::from_utf8_lossy(bytes.get(rest..).unwrap_or_default()).replace("\r\n", "\n");
        let mut text: String = text.chars().map(harmless).collect();
        // a replacement is longer than what it stands for
        let start = text.ceil_char_boundary(text.len().saturating_sub(SAID_MAX));
        text.drain(..start);
        text
    }
}

/// The last [SAID_MAX] bytes of `text`, fit to be shown.
fn shown_text(text: &[u8]) -> String {
    let mut tail = Tail::default();
    tail.push(text);
    tail.into_text()
}

/// `c`, or what stands for it when it [misleads].
fn harmless(c: char) -> char {
    match c {
        '\n' => c,
        '\t' => ' ',
        c if misleads(c) => char::REPLACEMENT_CHARACTER,
        c => c,
    }
}

/// How a module ended.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Ended {
    /// Why.
    pub reason: EndReason,
    /// What the system says of the process. `None`: it could not be asked, did not tell in time, or is Windows and the
    /// host killed the module, which has no status of its own there.
    pub status: Option<ExitStatus>,
    /// What it wrote to standard error, as [Running::said].
    pub said: String,
    /// What the app said of the end of [its own process](crate::OwnProcess), as [OwnEnd::poll_ended] gave it. `None`: the host
    /// started the module, or the app did not say it in time.
    pub told: Option<String>,
}

/// Why a module ended.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum EndReason {
    /// The host asked, and it ended by itself in time.
    Asked,
    /// The host asked, and it had to be killed.
    Killed,
    /// A call took longer than its limit, or a [long one](Running::long_call) reported nothing for that long.
    OutOfTime {
        /// The call.
        call: &'static str,
        /// Its limit.
        limit: Duration,
    },
    /// It ended while the host still needed it: a crash, or a limit of the system.
    ByItself,
    /// The link broke while the module ran: it closed its side, sent what is no message or said that it leaves, or the
    /// client was dropped before the call. The error of the call before tells more.
    LinkLost,
    /// It still worked on a long call after that was cancelled or given up.
    IgnoredCancel {
        /// The cancelled call.
        call: &'static str,
        /// The time it had to give up.
        limit: Duration,
    },
    /// Asked whether its work on a long call that was cancelled or given up is over, it answered with an error.
    Unsettled {
        /// The cancelled call.
        call: &'static str,
    },
    /// It wrote more into its working folder than the person granted. The files are counted ten times a second, so a fast
    /// disk may hold more for a moment.
    TooMuchWritten {
        /// What it may write.
        limit: Bytes<u64>,
    },
    /// It took more memory than it may, on a system that has no limit for that (macOS). Elsewhere it gets no more, and as a rule
    /// ends [by itself](Self::ByItself).
    TooMuchMemory {
        /// What it may take.
        limit: Bytes<u64>,
    },
    /// What it wrote can't be counted: it closed a folder, or made too many files or too deep folders.
    Uncountable {
        /// What stopped the count.
        cause: io::ErrorKind,
    },
    /// It answered with another shape than the person allowed.
    OtherShape,
    /// The app's [own process](crate::OwnProcess) answered with another shape than the app has for it: the two are of different
    /// versions, or it is another program.
    OtherOwnShape,
}

impl fmt::Display for Ended {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.reason {
            EndReason::Asked => f.write_str("the module ended"),
            EndReason::Killed => f.write_str("the module did not end by itself and was killed"),
            EndReason::OutOfTime { call, limit } => {
                write!(f, "the module did not answer {call} within {} ms and was ended", limit.as_millis())
            }
            EndReason::ByItself => match (&self.told, self.status) {
                (Some(told), _) => write!(f, "the module ended by itself: {told}"),
                (None, Some(status)) => write!(f, "the module ended by itself: {status}"),
                (None, None) => f.write_str("the module ended by itself"),
            },
            EndReason::LinkLost => f.write_str("the link to the module broke, and it was ended"),
            EndReason::TooMuchWritten { limit } => write!(f, "the module wrote more than {} bytes of files and was ended", limit.get()),
            EndReason::TooMuchMemory { limit } => write!(f, "the module took more than {} bytes of memory and was ended", limit.get()),
            EndReason::IgnoredCancel { call, limit } => {
                write!(f, "the module still worked on {call} {} ms after it was cancelled and was ended", limit.as_millis())
            }
            EndReason::Unsettled { call } => write!(f, "the module did not say that its work on {call} is over, and was ended"),
            EndReason::Uncountable { cause } => write!(f, "the files of the module can't be counted, and it was ended: {cause}"),
            EndReason::OtherShape => f.write_str("the module says something else about itself than its shape file, and was ended"),
            EndReason::OtherOwnShape => f.write_str("the app's own program is of another version than the app, and was ended"),
        }
    }
}

impl std::error::Error for Ended {}

/// Why a [long call](Running::long_call) has no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum LongCallError {
    /// Another long call runs. Nothing was sent.
    Busy,
    /// It was cancelled, and the module can be called again: it gave up the work, or never got the call.
    Cancelled,
    /// The module ended, or was ended for one of its [reasons](EndReason).
    Ended(Box<Ended>),
}

impl From<Box<Ended>> for LongCallError {
    fn from(ended: Box<Ended>) -> Self {
        Self::Ended(ended)
    }
}

impl fmt::Display for LongCallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy => f.write_str("the module already works on a long call"),
            Self::Cancelled => f.write_str("the call was cancelled"),
            Self::Ended(ended) => ended.fmt(f),
        }
    }
}

// the end's own text is the message already, so it is no source
impl std::error::Error for LongCallError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folder::{COUNT_LOOKS_MAX, TRY_AGAIN};
    use futures_core::Stream;

    fn text_of(pieces: &[&[u8]]) -> String {
        let mut tail = Tail::default();
        for piece in pieces {
            tail.push(piece);
        }
        tail.into_text()
    }

    #[test]
    fn a_flood_keeps_only_the_last_bytes() {
        let mut tail = Tail::default();
        for _ in 0..100 {
            tail.push(&[b'a'; SAID_PIECE]);
            assert!(tail.bytes.len() <= SAID_MAX);
        }
        tail.push(b"the end");
        let text = tail.into_text();
        assert_eq!(text.len(), SAID_MAX);
        assert!(text.ends_with("athe end"));
    }

    #[test]
    fn a_cut_text_begins_at_a_whole_character() {
        // 4 bytes each, and one byte that moves the cut into a character
        let text = text_of(&["\u{1F980}".repeat(SAID_MAX / 4).as_bytes(), b"."]);
        assert_eq!(text.len(), SAID_MAX - 3);
        assert!(text.starts_with('\u{1F980}') && text.ends_with("\u{1F980}."));
    }

    #[test]
    fn a_text_that_was_not_cut_keeps_its_wrong_bytes_visible() {
        assert_eq!(text_of(&[b"\x80a"]), "\u{FFFD}a");
    }

    #[test]
    fn a_character_in_two_pieces_is_whole() {
        assert_eq!(text_of(&[b"\xC3", b"\xA9"]), "\u{E9}");
    }

    #[test]
    fn control_characters_are_replaced_except_the_line_feed() {
        assert_eq!(text_of(&[b"a\r\nb\tc\x1B[2J\0\n"]), "a\nb c\u{FFFD}[2J\u{FFFD}\n");
        assert_eq!(text_of(&["x\u{202E}y\u{9B}z".as_bytes()]), "x\u{FFFD}y\u{FFFD}z");
    }

    #[test]
    fn replaced_bytes_do_not_make_the_text_longer() {
        let text = text_of(&[&vec![0; SAID_MAX]]);
        assert!(text.len() <= SAID_MAX && text.chars().all(|c| c == char::REPLACEMENT_CHARACTER));
    }

    /// Longer than any test waits when all is well: only a hang reaches it.
    const HANG_MAX: Duration = Duration::from_secs(20);
    /// Set for this test program when it plays a module that leaves its group.
    #[cfg(unix)]
    const LEAVES_GROUP: &str = "EVENTFULL_TEST_LEAVES_GROUP";

    /// `command` started as a module, but without a relay: nothing keeps it from starting programs or changing its group.
    #[cfg(unix)]
    fn unconfined(command: Command, work: &std::path::Path) -> (Launched, Watched) {
        writing(command, work, Bytes::new(1 << 20))
    }

    /// [unconfined] in its private folder, where its files may take `files`.
    #[cfg(unix)]
    fn writing(mut command: Command, work: &std::path::Path, files: Bytes<u64>) -> (Launched, Watched) {
        use std::process::Stdio;

        let folders = PrivateFolder::make(work).expect("a folder");
        let own = folders.path().join("work");
        std::fs::create_dir(&own).expect("its working folder");
        command.current_dir(&own).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let limits = Limits {
            #[cfg(target_os = "macos")]
            memory: None,
            files,
            work: own,
            files_closed: false,
        };
        launch(command, "plain".into(), limits, folders).expect("it starts")
    }

    /// Runs `test` over `command` started as a module that has `exit_max` to end, on a runtime of its own.
    #[cfg(unix)]
    fn with_running<T>(command: Command, files: Bytes<u64>, exit_max: Duration, test: impl AsyncFnOnce(Running) -> T) -> T {
        let work = tempfile::tempdir().expect("a work folder");
        let (launched, watched) = writing(command, work.path(), files);
        let watching = std::thread::spawn(|| watched.run());
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a runtime");
        let told = runtime.block_on(async {
            // the client's ends are held: neither side closes the link
            let (running, _output, _input) = Running::of(launched, exit_max).await.expect("its pipes");
            timeout(HANG_MAX * 2, test(running)).await.expect("no hang")
        });
        watching.join().expect("it was waited for");
        told
    }

    /// `sh` with `script`.
    #[cfg(unix)]
    fn sh(script: &str) -> Command {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        command
    }

    /// The lines of `errors`. They end once no process has it open any more, also where nobody clears up a dead one.
    #[cfg(unix)]
    fn lines(errors: ChildStderr) -> std::sync::mpsc::Receiver<String> {
        use std::io::BufRead;

        let (line, lines) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for read in io::BufReader::new(errors).lines() {
                if line.send(read.expect("a line")).is_err() {
                    return;
                }
            }
        });
        lines
    }

    /// The private folder as an app that crashed leaves it, while its module runs on.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_module_that_outlived_its_app_is_ended_by_the_next_start() {
        let (work, later) = (tempfile::tempdir().expect("a work folder"), tempfile::tempdir().expect("another"));
        let (launched, watched) = unconfined(sh("exec sleep 60"), work.path());
        let own = watched.folders.path().to_owned();
        let left = later.path().join(own.file_name().expect("its name"));
        std::fs::create_dir(&left).expect("the folder left");
        for file in std::fs::read_dir(&own).expect("the folder").map(|entry| entry.expect("an entry")) {
            if file.file_type().expect("its kind").is_file() {
                std::fs::copy(file.path(), left.join(file.file_name())).expect("copied");
            }
        }
        assert_eq!(crate::clear_work(later.path()).expect("cleared"), 1);
        // it is over without a kill of this app
        watched.run();
        let Stage::Gone(Some(status)) = *launched.stage.borrow() else {
            panic!("it was waited for")
        };
        assert_eq!(std::os::unix::process::ExitStatusExt::signal(&status), Some(9), "{status}");
    }

    #[cfg(unix)]
    #[test]
    fn the_kill_reaches_the_child_of_a_module() {
        use std::sync::mpsc::RecvTimeoutError::Disconnected;

        let work = tempfile::tempdir().expect("a work folder");
        // the shell waits for its child, so both hold standard error open
        let (launched, watched) = unconfined(sh("sleep 60 & echo started >&2; wait"), work.path());
        let Launched { process, errors, input: _input, output: _output, .. } = launched;
        let watching = std::thread::spawn(|| watched.run());
        let lines = lines(errors);
        assert_eq!(lines.recv_timeout(HANG_MAX).as_deref(), Ok("started"));
        drop(process);
        assert_eq!(lines.recv_timeout(HANG_MAX), Err(Disconnected), "both are gone");
        watching.join().expect("it was waited for");
    }

    #[cfg(unix)]
    #[test]
    fn a_child_left_by_a_module_that_ended_is_killed() {
        use std::sync::mpsc::RecvTimeoutError::Disconnected;

        let work = tempfile::tempdir().expect("a work folder");
        let (launched, watched) = unconfined(sh("sleep 60 & echo started >&2"), work.path());
        // held to the end, so only the watching thread kills
        let Launched { process: _process, errors, input: _input, output: _output, .. } = launched;
        let watching = std::thread::spawn(|| watched.run());
        let lines = lines(errors);
        assert_eq!(lines.recv_timeout(HANG_MAX).as_deref(), Ok("started"));
        assert_eq!(lines.recv_timeout(HANG_MAX), Err(Disconnected), "the child is gone");
        watching.join().expect("it was waited for");
    }

    /// The test starts itself again as the module, which moves to the group of its parent.
    #[cfg(unix)]
    #[test]
    fn a_module_that_left_its_own_group_is_killed() {
        use std::io::Write;
        use std::sync::mpsc::RecvTimeoutError::Disconnected;

        use rustix::process::{getpgid, getppid, setpgid};

        if std::env::var_os(LEAVES_GROUP).is_some() {
            let group = getpgid(getppid()).expect("the group of the parent");
            setpgid(None, Some(group)).expect("another group");
            io::stderr().write_all(b"left\n").expect("standard error");
            std::thread::sleep(HANG_MAX * 3);
            return;
        }
        let mut command = Command::new(std::env::current_exe().expect("this program"));
        command
            .args(["--exact", "end::tests::a_module_that_left_its_own_group_is_killed", "--nocapture"])
            .env(LEAVES_GROUP, "1");
        let work = tempfile::tempdir().expect("a work folder");
        let (launched, watched) = unconfined(command, work.path());
        let Launched { process, errors, input: _input, output: _output, .. } = launched;
        let watching = std::thread::spawn(|| watched.run());
        let lines = lines(errors);
        assert_eq!(lines.recv_timeout(HANG_MAX).as_deref(), Ok("left"));
        drop(process);
        assert_eq!(lines.recv_timeout(HANG_MAX), Err(Disconnected), "it is gone");
        watching.join().expect("it was waited for");
    }

    #[cfg(unix)]
    #[test]
    fn a_crash_the_watching_thread_did_not_tell_yet_is_no_answer_to_the_end() {
        let work = tempfile::tempdir().expect("a work folder");
        let (launched, watched) = unconfined(sh("exit 3"), work.path());
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a runtime");
        let ended = runtime.block_on(async {
            // the client's ends are held: neither side closes the link
            let (running, _output, _input) = Running::of(launched, HANG_MAX).await.expect("its pipes");
            let start = std::time::Instant::now();
            while !running.process.0.has_ended() {
                assert!(start.elapsed() < HANG_MAX, "it ends");
                std::thread::sleep(LOOK_AGAIN);
            }
            let mut end = pin!(running.end());
            // the end is asked for while nobody has waited for the process
            let asked = poll_fn(|cx| Poll::Ready(end.as_mut().poll(cx).is_pending())).await;
            assert!(asked, "it waits until the folders are gone");
            let watching = std::thread::spawn(|| watched.run());
            let ended = end.await;
            watching.join().expect("it was waited for");
            ended
        });
        assert_eq!(ended.reason, EndReason::ByItself);
        assert_eq!(ended.status.and_then(|status| status.code()), Some(3));
    }

    /// How a module that exits with its closed input ended, by what `call` makes of its input.
    #[cfg(unix)]
    fn let_go<F: Future<Output = Result<(), &'static str>>>(call: impl FnOnce(ModuleInput) -> F) -> Ended {
        let work = tempfile::tempdir().expect("a work folder");
        let (launched, watched) = unconfined(sh("cat >/dev/null"), work.path());
        let watching = std::thread::spawn(|| watched.run());
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a runtime");
        let ended = runtime.block_on(async {
            let (running, _output, input) = Running::of(launched, HANG_MAX).await.expect("its pipes");
            running.call("ping", HANG_MAX, call(input)).await.expect_err("it is gone")
        });
        watching.join().expect("it was waited for");
        *ended
    }

    #[cfg(unix)]
    #[test]
    fn a_module_that_exits_before_the_call_hears_of_its_lost_link_has_lost_it() {
        let ended = let_go(async |input| {
            drop(input);
            // its error never comes, so the host always sees the exit first
            std::future::pending().await
        });
        assert_eq!(ended.reason, EndReason::LinkLost);
    }

    #[cfg(unix)]
    #[test]
    fn a_call_after_the_client_let_go_tells_the_lost_link() {
        let ended = let_go(|input| {
            drop(input);
            std::future::ready(Err("no link"))
        });
        assert_eq!(ended.reason, EndReason::LinkLost);
    }

    #[cfg(unix)]
    #[test]
    fn a_module_that_closes_its_output_and_stays_is_ended() {
        let work = tempfile::tempdir().expect("a work folder");
        let (launched, watched) = unconfined(sh("exec >&-; sleep 60"), work.path());
        let watching = std::thread::spawn(|| watched.run());
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a runtime");
        let ended = runtime.block_on(async {
            let (running, mut output, _input) = Running::of(launched, HANG_MAX).await.expect("its pipes");
            // what the client does all the time
            let read = timeout(HANG_MAX, output.read(&mut [0])).await.expect("it closes its output");
            assert_eq!(read.expect("no error"), 0);
            let answer = running.call("ping", HANG_MAX, async { Err::<(), _>("no link") }).await;
            assert_eq!(answer.expect("the client's error comes first"), Err("no link"));
            let again = running.call("ping", HANG_MAX, async { Err::<(), _>("no link") }).await;
            again.expect_err("it was ended")
        });
        assert_eq!(ended.reason, EndReason::LinkLost);
        watching.join().expect("it was waited for");
    }

    /// Shorter than [HANG_MAX], for what is meant to be too late.
    #[cfg(unix)]
    const SHORT: Duration = Duration::from_millis(100);

    /// What stands for a contract's client: its reports, and whether it says that no work runs.
    #[cfg(unix)]
    struct Fake {
        /// The texts of the reports each opening gives, one opening after the other. After them it stays silent.
        reports: Mutex<VecDeque<Vec<&'static str>>>,
        /// Whether [Module::settled] answers. `None`: with an error.
        settles: Option<bool>,
        /// How often it was asked.
        asked: std::sync::atomic::AtomicUsize,
    }

    #[cfg(unix)]
    impl Fake {
        fn new(reports: &[&[&'static str]], settles: Option<bool>) -> Self {
            Self {
                reports: Mutex::new(reports.iter().map(|texts| texts.to_vec()).collect()),
                settles,
                asked: std::sync::atomic::AtomicUsize::new(0),
            }
        }

        fn asked(&self) -> usize {
            self.asked.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    #[cfg(unix)]
    impl ModuleClient for Fake {
        type Level<'a> = &'a Self;

        fn level(&self) -> &Self {
            self
        }
    }

    /// Reports that are there at once, and then none.
    #[cfg(unix)]
    struct Texts(VecDeque<&'static str>);

    #[cfg(unix)]
    impl Stream for Texts {
        type Item = Result<ReportOwned, wire_weaver::call::Error>;

        fn poll_next(mut self: std::pin::Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            match self.0.pop_front() {
                Some(text) => Poll::Ready(Some(Ok(ReportOwned { text: text.into(), done: None }))),
                None => Poll::Pending,
            }
        }
    }

    #[cfg(unix)]
    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the contract's trait is async, and some answers are at hand"
    )]
    impl Module for Fake {
        async fn shape(&self, _cx: &CallContext) -> Result<eventfull_module_api::ShapeOwned, wire_weaver::call::Error> {
            std::future::pending().await
        }

        async fn granted(&self, _cx: &CallContext, _granted: eventfull_module_api::GrantedOwned) -> Result<(), wire_weaver::call::Error> {
            std::future::pending().await
        }

        async fn progress(&self, _cx: &CallContext) -> Result<ItemStream<ReportOwned>, wire_weaver::call::Error> {
            let texts = lock(&self.reports).pop_front();
            let texts = texts.ok_or_else(|| wire_weaver::call::Error::denied("no reports"))?;
            Ok(Box::pin(Texts(texts.into())))
        }

        async fn settled(&self, _cx: &CallContext) -> Result<(), wire_weaver::call::Error> {
            self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            match self.settles {
                Some(true) => Ok(()),
                Some(false) => std::future::pending().await,
                None => Err(wire_weaver::call::Error::denied("not told")),
            }
        }
    }

    /// A call that never answers.
    #[cfg(unix)]
    async fn silent() -> Result<u32, &'static str> {
        std::future::pending().await
    }

    /// Runs `test` over a module that does nothing.
    #[cfg(unix)]
    fn with_idle<T>(exit_max: Duration, test: impl AsyncFnOnce(Running) -> T) -> T {
        with_running(sh("exec sleep 60"), Bytes::new(1 << 20), exit_max, test)
    }

    #[cfg(unix)]
    #[test]
    fn a_second_long_call_is_refused_and_a_call_beside_is_not() {
        with_idle(HANG_MAX, async |running| {
            let client = Fake::new(&[&[]], Some(true));
            let mut first = pin!(running.long_call("first", HANG_MAX, &client, silent(), std::future::pending(), drop));
            let waits = poll_fn(|cx| Poll::Ready(first.as_mut().poll(cx).is_pending())).await;
            assert!(waits, "it has no answer yet");
            let second = running.long_call("second", HANG_MAX, &client, silent(), std::future::pending(), drop);
            assert_eq!(second.await, Err(LongCallError::Busy));
            let beside = running.call("ping", HANG_MAX, async { Ok::<_, &str>(7) }).await;
            assert_eq!(beside, Ok(Ok(7)));
        });
    }

    #[cfg(unix)]
    #[test]
    fn work_that_ignores_its_cancel_ends_the_module() {
        let ignored = EndReason::IgnoredCancel { call: "export", limit: SHORT };
        for (settles, reason) in [(Some(false), ignored), (None, EndReason::Unsettled { call: "export" })] {
            let ended = with_idle(SHORT, async |running| {
                let client = Fake::new(&[&[]], settles);
                running.long_call("export", HANG_MAX, &client, silent(), async {}, drop).await
            });
            let Err(LongCallError::Ended(ended)) = ended else {
                panic!("{ended:?}")
            };
            assert_eq!(ended.reason, reason, "{settles:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_long_call_is_cancelled_while_the_one_before_is_not_settled() {
        // so long that only the cancel ends the wait
        with_idle(HANG_MAX * 3, async |running| {
            let deaf = Fake::new(&[&[]], Some(false));
            {
                let mut first = pin!(running.long_call("first", HANG_MAX, &deaf, silent(), std::future::pending(), drop));
                let waits = poll_fn(|cx| Poll::Ready(first.as_mut().poll(cx).is_pending())).await;
                assert!(waits, "it has no answer yet");
            }
            let called = std::cell::Cell::new(false);
            let call = async {
                called.set(true);
                Ok::<_, &str>(7)
            };
            let second = running.long_call("second", HANG_MAX, &deaf, call, async {}, drop);
            assert_eq!(timeout(HANG_MAX, second).await.expect("no wait"), Err(LongCallError::Cancelled));
            assert!(!called.get(), "it was never made");
            assert_eq!(deaf.asked(), 1);
            // the work of the first is still to be settled
            let honest = Fake::new(&[&[]], Some(true));
            let third = running.long_call("third", HANG_MAX, &honest, async { Ok::<_, &str>(8) }, std::future::pending(), drop);
            assert_eq!(third.await, Ok(Ok(8)));
            assert_eq!(honest.asked(), 1);
        });
    }

    #[cfg(unix)]
    #[test]
    fn a_dropped_long_call_is_settled_before_the_next() {
        with_idle(HANG_MAX, async |running| {
            let client = Fake::new(&[&["the first"], &["the second"]], Some(true));
            {
                let mut first = pin!(running.long_call("first", HANG_MAX, &client, silent(), std::future::pending(), drop));
                let waits = poll_fn(|cx| Poll::Ready(first.as_mut().poll(cx).is_pending())).await;
                assert!(waits, "it has no answer yet");
            }
            assert_eq!(client.asked(), 0, "the drop waits for nothing");
            let mut shown = Vec::new();
            let answer = async { Ok::<_, &str>(7) };
            let second = running.long_call("second", HANG_MAX, &client, answer, std::future::pending(), |report| shown.push(report.text));
            assert_eq!(second.await, Ok(Ok(7)));
            assert_eq!(client.asked(), 1);
            assert_eq!(shown, ["the second"]);
            // one that answered leaves nothing to settle
            let third = running.long_call("third", HANG_MAX, &client, async { Ok::<_, &str>(8) }, std::future::pending(), drop);
            assert_eq!(third.await, Ok(Ok(8)), "also without reports");
            assert_eq!(client.asked(), 1);
        });
    }

    /// Runs `test` on a runtime with time and nothing else.
    fn timed<T>(test: impl Future<Output = T>) -> T {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build().expect("a runtime");
        runtime.block_on(async { timeout(HANG_MAX, test).await.expect("no hang") })
    }

    /// Reports `count` times, each `pause` after the one before, then does what `last` says.
    struct Paced {
        pause: std::pin::Pin<Box<tokio::time::Sleep>>,
        every: Duration,
        count: u32,
        last: Last,
    }

    /// What comes after the last report.
    #[derive(Debug)]
    enum Last {
        Silence,
        End,
        Failure(wire_weaver::call::Error),
    }

    impl Paced {
        fn new(count: u32, every: Duration, last: Last) -> Self {
            Self { pause: Box::pin(tokio::time::sleep(every)), every, count, last }
        }
    }

    impl Stream for Paced {
        type Item = Result<ReportOwned, wire_weaver::call::Error>;

        fn poll_next(mut self: std::pin::Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            if self.count == 0 {
                return match std::mem::replace(&mut self.last, Last::Silence) {
                    Last::Silence => Poll::Pending,
                    Last::End => Poll::Ready(None),
                    Last::Failure(error) => Poll::Ready(Some(Err(error))),
                };
            }
            std::task::ready!(self.pause.as_mut().poll(cx));
            self.count -= 1;
            let next = after(self.every);
            self.pause.as_mut().reset(next);
            Poll::Ready(Some(Ok(ReportOwned { text: "Still at it".into(), done: None })))
        }
    }

    /// A late poll finds the report due before it finds the limit, so a busy PC does not change the outcome.
    #[test]
    fn each_report_gives_a_long_call_its_whole_limit_again() {
        const EVERY: Duration = Duration::from_millis(50);
        timed(async {
            let start = tokio::time::Instant::now();
            let open = async { Some(Box::pin(Paced::new(12, EVERY, Last::Silence)) as ItemStream<ReportOwned>) };
            let call = async {
                tokio::time::sleep(EVERY * 12).await;
                Ok::<_, &str>(7)
            };
            let talked = talk(EVERY * 4, open, call, std::future::pending(), drop).await;
            assert!(matches!(talked, Some(Ok(Talked::Answer(7)))));
            assert!(start.elapsed() > EVERY * 8, "far past the limit without reports");
        });
    }

    #[test]
    fn a_long_call_whose_reports_stop_is_out_of_time() {
        let failed = || wire_weaver::call::Error::denied("no more");
        for last in [Last::Silence, Last::End, Last::Failure(failed())] {
            timed(async {
                let named = format!("{last:?}");
                let open = async { Some(Box::pin(Paced::new(2, Duration::from_millis(1), last)) as ItemStream<ReportOwned>) };
                let call = std::future::pending::<Result<u32, &str>>();
                let talked = talk(Duration::from_millis(100), open, call, std::future::pending(), drop).await;
                assert!(talked.is_none(), "{named}");
            });
        }
    }

    /// Of two times that are both over the limit is looked at first, so a busy PC does not change the outcome.
    #[test]
    fn a_module_slow_to_open_its_reports_gets_the_limit_once() {
        const LIMIT: Duration = Duration::from_millis(200);
        timed(async {
            let begun = std::cell::Cell::new(None);
            let open = async {
                begun.set(Some(tokio::time::Instant::now()));
                tokio::time::sleep(LIMIT * 3 / 4).await;
                Some(Box::pin(Paced::new(0, LIMIT, Last::Silence)) as ItemStream<ReportOwned>)
            };
            let call = std::future::pending::<Result<u32, &str>>();
            let mut talk = pin!(talk(LIMIT, open, call, std::future::pending(), drop));
            let mut too_late = pin!(async {
                let begun = begun.get().expect("the reports are opened first");
                // the limit once more from the opening would be over later than this
                tokio::time::sleep_until(begun + LIMIT * 3 / 2).await;
            });
            let in_time = poll_fn(|cx| {
                if let Poll::Ready(talked) = talk.as_mut().poll(cx) {
                    assert!(talked.is_none(), "it is out of time");
                    return Poll::Ready(true);
                }
                too_late.as_mut().poll(cx).map(|()| false)
            });
            assert!(in_time.await);
        });
    }

    #[test]
    fn a_long_call_without_reports_still_gets_its_answer() {
        timed(async {
            let answer = async { Ok::<_, &str>(7) };
            let talked = talk(HANG_MAX, async { None }, answer, std::future::pending(), drop).await;
            assert!(matches!(talked, Some(Ok(Talked::Answer(7)))));
        });
    }

    /// A report and the answer both come after the host looked for reports and before it looks for the answer.
    #[test]
    fn a_report_that_comes_together_with_the_answer_is_shown() {
        /// The report that came, if one did.
        struct Came(Arc<Mutex<Option<ReportOwned>>>);

        impl Stream for Came {
            type Item = Result<ReportOwned, wire_weaver::call::Error>;

            fn poll_next(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Option<Self::Item>> {
                lock(&self.0).take().map_or(Poll::Pending, |report| Poll::Ready(Some(Ok(report))))
            }
        }

        timed(async {
            let came = Arc::new(Mutex::new(None));
            let stream = Came(Arc::clone(&came));
            let open = async { Some(Box::pin(stream) as ItemStream<ReportOwned>) };
            let call = async {
                *lock(&came) = Some(ReportOwned { text: "Page 1 of 1".into(), done: None });
                Ok::<_, &str>(7)
            };
            let mut shown = Vec::new();
            let talked = talk(HANG_MAX, open, call, std::future::pending(), |report| shown.push(report.text)).await;
            assert!(matches!(talked, Some(Ok(Talked::Answer(7)))));
            assert_eq!(shown, ["Page 1 of 1"]);
        });
    }

    #[test]
    fn a_report_that_came_too_soon_is_shown_later() {
        timed(async {
            let shown = std::cell::Cell::new(0_u32);
            let open = async { Some(Box::pin(Paced::new(2, Duration::from_millis(1), Last::Silence)) as ItemStream<ReportOwned>) };
            // it answers only once the second report was shown, which nothing but its time brings up
            let call = poll_fn(|cx| {
                if shown.get() == 2 {
                    return Poll::Ready(Ok::<_, &str>(()));
                }
                cx.waker().wake_by_ref();
                Poll::Pending
            });
            let talked = talk(HANG_MAX, open, call, std::future::pending(), |_| shown.set(shown.get() + 1)).await;
            assert!(matches!(talked, Some(Ok(Talked::Answer(())))));
        });
    }

    #[cfg(unix)]
    #[test]
    fn a_flood_of_reports_does_not_keep_the_cancel_away() {
        /// Reports without an end.
        struct Flood;

        impl Stream for Flood {
            type Item = Result<ReportOwned, wire_weaver::call::Error>;

            fn poll_next(self: std::pin::Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
                Poll::Ready(Some(Ok(ReportOwned { text: "again".into(), done: None })))
            }
        }

        timed(async {
            let mut polls = 0;
            let cancel = poll_fn(|cx| {
                polls += 1;
                cx.waker().wake_by_ref();
                if polls > 3 { Poll::Ready(()) } else { Poll::Pending }
            });
            let open = async { Some(Box::pin(Flood) as ItemStream<ReportOwned>) };
            let talked = talk(HANG_MAX, open, silent(), cancel, drop).await;
            assert!(matches!(talked, Some(Ok(Talked::Cancelled))));
        });
    }

    #[cfg(unix)]
    #[test]
    fn a_module_is_ended_for_its_files_while_nobody_calls() {
        let max = Bytes::new(64 << 10);
        // each file is small, and only together they are too much
        let script = "n=0; while [ $n -lt 40 ]; do echo x > file$n; n=$((n+1)); done; exec sleep 60";
        let ended = with_running(sh(script), max, HANG_MAX, async |running| {
            exited(&mut running.stage.clone()).await;
            running.end().await
        });
        assert_eq!(ended.reason, EndReason::TooMuchWritten { limit: max });
    }

    /// Nothing holds the other end of the channel, so a second count never comes.
    #[test]
    fn only_an_error_that_may_pass_is_counted_again() {
        let max = Bytes::new(u64::MAX);
        let work = tempfile::tempdir().expect("a work folder");
        let once = |folder: &std::path::Path| {
            let (alive, ends) = sync_channel(1);
            drop(alive);
            count(folder, max, &ends)
        };
        assert_eq!(once(&work.path().join("gone")), None, "it may pass");
        let deep = (0..64).fold(work.path().to_owned(), |path, _| path.join("d"));
        std::fs::create_dir_all(deep).expect("folders");
        assert_eq!(once(work.path()), Some(EndReason::Uncountable { cause: io::ErrorKind::QuotaExceeded }));
    }

    #[test]
    fn a_module_that_forbids_access_to_its_files_is_ended_in_two_seconds() {
        let looks = u32::try_from(COUNT_LOOKS_MAX).expect("a few");
        // on Windows, where a count waits for what is being deleted
        let took = TRY_AGAIN * looks;
        assert!((took + rest(took, false)) * UNCOUNTED_MAX <= Duration::from_secs(2));
        assert_eq!(rest(took, true), took * COUNT_REST, "a slow count that worked");
        assert_eq!(rest(Duration::ZERO, true), COUNT_EVERY);
    }

    #[cfg(unix)]
    #[test]
    fn a_module_that_hides_files_too_deep_for_the_count_is_ended() {
        let script = "p=d; n=0; while [ $n -lt 40 ]; do p=$p/d; n=$((n+1)); done; mkdir -p $p; exec sleep 60";
        let ended = with_running(sh(script), Bytes::new(1 << 20), HANG_MAX, async |running| {
            exited(&mut running.stage.clone()).await;
            running.end().await
        });
        assert_eq!(ended.reason, EndReason::Uncountable { cause: io::ErrorKind::QuotaExceeded });
    }

    #[cfg(unix)]
    #[test]
    fn a_file_past_the_limit_of_the_system_is_too_much_written() {
        let max = Bytes::new(1 << 20);
        let ended = with_running(sh("ulimit -c 0; kill -XFSZ $$; exec sleep 60"), max, HANG_MAX, async |running| {
            exited(&mut running.stage.clone()).await;
            running.end().await
        });
        assert_eq!(ended.reason, EndReason::TooMuchWritten { limit: max });
    }
}
