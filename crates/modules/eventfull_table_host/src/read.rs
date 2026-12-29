//! A file read by a module, one call at a time.

use std::future::poll_fn;
use std::pin::pin;
use std::task::{Context, Poll};
use std::time::Duration;

use eventfull_reader_api::{
    FileHeadOwned, FoundOwned, GuessOwned, JobCheck, NextOwned, ReaderInfoOwned, ReaderModuleDyn, RecordingSink, RequestOwned, RestOwned,
    StepOwned, WantedOwned, WantedRecordingOwned,
};
use eventfull_table_api::{BlockOwned, JobErrorOwned, JobId};
use exact_units::{Bytes, Ppm};
use wire_weaver::CallContext;
use wire_weaver::call::CallError;

use crate::FeedLink;
use crate::link::Attach;
use crate::recordings::{Desk, Recordings};
use crate::room::Room;
use crate::run::go_on;
use crate::turns::Turns;
use crate::{ByteSource, Pace, Progress, RESULT_BYTES_MAX, RowSink, RunError};

/// What the `readers` of `module` take a file for, from its name, its size and its first bytes. Readers that do not know
/// it are left out.
///
/// # Errors
///
/// What failed. [RunError::Request] where the head is not as long as it must be.
pub async fn recognise(
    module: &dyn ReaderModuleDyn,
    cx: &CallContext,
    readers: &[ReaderInfoOwned],
    file: &FileHeadOwned,
) -> Result<Vec<GuessOwned>, RunError> {
    file.check().map_err(RunError::request)?;
    let recognised = module.recognise(cx, file.clone()).await?;
    recognised.check(readers.len()).map_err(RunError::answer)?;
    Ok(recognised.guesses)
}

/// A file whose contents are not known yet.
///
/// Dropped without [stop](Self::stop), it leaves the job open in the module.
pub struct Opening<'a>(Job<'a>);

/// A file whose contents come: the parts and the recordings that were chosen.
///
/// Dropped without [stop](Self::stop) before [Event::Done] or an error, it leaves the job open in the module.
pub struct Reading<'a> {
    job: Job<'a>,
    /// Rows that came with the choice.
    first: Option<BlockOwned>,
    wanted: Vec<WantedRecordingOwned>,
}

/// What one call of [Reading::step] brought.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The next rows, checked. Their table is the part's place in what was found.
    Rows(BlockOwned),
    /// Nothing yet.
    Working,
    /// Every part is whole, and the job is gone.
    Done(RestOwned),
}

/// A job of the module.
struct Job<'a> {
    module: &'a dyn ReaderModuleDyn,
    cx: &'a CallContext,
    id: JobId,
    check: JobCheck,
    /// What the module waits for.
    next: NextOwned,
    room: Room,
    progress: Progress,
    link: Option<&'a dyn Attach>,
    /// The sink's writers work on this thread.
    stores_here: bool,
    /// When the thread is given back.
    turns: Turns,
    /// It ended, by itself or by an error.
    is_over: bool,
}

impl Job<'_> {
    /// Makes the call that is due and gives the rows it brought. An error ends the job.
    ///
    /// `beside` is polled while the call runs.
    async fn step(&mut self, bytes: &mut dyn ByteSource, beside: Beside<'_>) -> Result<Option<BlockOwned>, RunError> {
        let stepped = self.stepped(bytes, beside).await;
        self.ended(stepped).await
    }

    async fn stepped(&mut self, bytes: &mut dyn ByteSource, beside: Beside<'_>) -> Result<Option<BlockOwned>, RunError> {
        if self.is_over {
            return Err(RunError::request("the job is over"));
        }
        self.turns.step().await;
        let answer = match &self.next {
            NextOwned::Give(ask) => {
                let given = bytes.bytes(ask.at, ask.len).map_err(RunError::Source)?;
                if given.len() != ask.len as usize {
                    return Err(RunError::Source("the file is shorter than it was".into()));
                }
                self.check.give(given.len()).map_err(RunError::request)?;
                self.turns.step().await;
                during(beside, self.module.give(self.cx, self.id, given)).await
            }
            NextOwned::Take { .. } | NextOwned::Open { .. } | NextOwned::Room { .. } => {
                self.check.take().map_err(RunError::request)?;
                during(beside, self.module.take(self.cx, self.id)).await
            }
            NextOwned::Choose(_) | NextOwned::Done(_) | NextOwned::Unknown(_) => return Ok(None),
        };
        self.answered(answer)
    }

    /// Takes in an answer of the module.
    fn answered(&mut self, answer: Result<StepOwned, CallError<JobErrorOwned>>) -> Result<Option<BlockOwned>, RunError> {
        let step = answer?;
        self.check.step(&step).map_err(RunError::answer)?;
        if let Some(block) = &step.block {
            self.room.take(block)?;
            self.progress.rows_out += block.columns.first().map_or(0, |cells| cells.values.len()) as u64;
        }
        if let NextOwned::Take { done } | NextOwned::Room { done, .. } = step.next {
            self.progress.done = done.or(self.progress.done);
        }
        self.next = step.next;
        Ok(step.block)
    }

    /// `result`; an error is also the end of the job in the module.
    async fn ended<T>(&mut self, result: Result<T, RunError>) -> Result<T, RunError> {
        match result {
            Err(error) => {
                let gone = self.stop().await;
                // a program that died breaks its feed: how it ended says more
                Err(gone.filter(|_| matches!(error, RunError::Feed(_))).unwrap_or(error))
            }
            whole => whole,
        }
    }

    /// Why the module did not hear of the end, if it did not. The job is over either way.
    async fn stop(&mut self) -> Option<RunError> {
        if self.is_over {
            return None;
        }
        self.is_over = true;
        self.turns.step().await;
        self.module.cancel(self.cx, self.id).await.err().map(RunError::Call)
    }

    fn desk<'j>(&'j mut self, pace: Pace<'j>) -> Desk<'j> {
        Desk { check: &mut self.check, progress: &mut self.progress, pace }
    }
}

/// What works while a call runs.
type Beside<'b> = &'b mut dyn FnMut(&mut Context<'_>);

/// `call`, with `beside` polled each time before it.
async fn during<T>(beside: Beside<'_>, call: impl Future<Output = T>) -> T {
    let mut call = pin!(call);
    poll_fn(|cx| -> Poll<T> {
        beside(cx);
        call.as_mut().poll(cx)
    })
    .await
}

impl<'a> Opening<'a> {
    /// Begins to read a file as `request` says, with the reader `info` of `module`, called with `cx`.
    ///
    /// # Errors
    ///
    /// [RunError::Module] with why the reader does not take it; else what failed.
    pub async fn new(
        module: &'a dyn ReaderModuleDyn,
        cx: &'a CallContext,
        info: &ReaderInfoOwned,
        request: RequestOwned,
    ) -> Result<Self, RunError> {
        request.check(info).map_err(RunError::request)?;
        let check = JobCheck::new(request.file.size);
        let id = module.begin(cx, request).await?;
        Ok(Self(Job {
            module,
            cx,
            id,
            check,
            next: NextOwned::Take { done: None },
            room: Room::new(RESULT_BYTES_MAX),
            progress: Progress::default(),
            link: None,
            stores_here: false,
            turns: Turns::default(),
            is_over: false,
        }))
    }

    /// The same, taking at most so many bytes of rows.
    #[must_use]
    pub fn bytes_max(self, bytes_max: Bytes<u64>) -> Self {
        Self(Job { room: Room::new(bytes_max), ..self.0 })
    }

    /// The same, able to read recordings: their feeds come over `link`, the one of this module for all its jobs.
    #[must_use]
    pub fn feed_link(self, link: &'a FeedLink<'_>) -> Self {
        Self(Job { link: Some(link), ..self.0 })
    }

    /// The same, with the writers of the recordings on the thread that polls the job, between two calls of the module.
    ///
    /// Without it each recording is written on a thread of its own, so that the disk and the module work at once. A browser
    /// has no other thread and always works this way. It is the same code either way.
    #[must_use]
    pub fn store_here(self) -> Self {
        Self(Job { stores_here: true, ..self.0 })
    }

    /// The same in turns of about `time` by the clock `now`, for a thread that has other work, such as that of a page: once a
    /// turn is over the job is pending, with its task woken, and the next poll begins another one.
    ///
    /// - [`TURN`](crate::TURN) is a good `time` where the thread draws. `now` is the time since any moment, `Instant::elapsed` for example.
    /// - A turn ends between two steps, and has at least one: a call of the module, a piece of a recording written, a call of a
    ///   sink. So it may be longer than `time` by one of them. The module is asked for no more than 1 MiB of the file at once.
    /// - The job begins with a rest, as nobody knows how long the caller was at work before.
    /// - What comes out is the same for every `time`.
    /// - [Pending](Poll::Pending) gives the thread back to whoever polls. An executor of a browser polls a woken task again
    ///   before the page or the next message has its turn. Poll the job once for each message there.
    /// - It says nothing of the thread that a recording is written on: see [store_here](Self::store_here).
    #[must_use]
    pub fn in_turns(self, now: impl Fn() -> Duration + Send + Sync + 'static, time: Duration) -> Self {
        Self(Job { turns: Turns::new(now, time), ..self.0 })
    }

    /// Makes one call of the module. What the file holds, once the module knows it; none before.
    ///
    /// # Errors
    ///
    /// What failed; the job is over then.
    pub async fn step(&mut self, bytes: &mut dyn ByteSource) -> Result<Option<&FoundOwned>, RunError> {
        self.0.step(bytes, &mut |_| {}).await?;
        Ok(match &self.0.next {
            NextOwned::Choose(found) => Some(found),
            _ => None,
        })
    }

    /// [Steps](Self::step) until the module knows what the file holds. `pace` is asked at each step and stops with `Break`.
    ///
    /// # Errors
    ///
    /// [RunError::Stopped] when `pace` stopped it; else what failed. The job is over then.
    pub async fn found(&mut self, bytes: &mut dyn ByteSource, pace: Pace<'_>) -> Result<FoundOwned, RunError> {
        loop {
            let told = go_on(pace, self.0.progress);
            self.0.ended(told).await?;
            if let Some(found) = self.step(bytes).await? {
                return Ok(found.clone());
            }
        }
    }

    /// How much of the work up to here is done, where the module says so.
    pub const fn done(&self) -> Option<Ppm<u32>> {
        self.0.progress.done
    }

    /// Takes in what is `wanted` of what was found: places of parts and of recordings, each rising, at least one.
    ///
    /// # Errors
    ///
    /// It is not there, or what is found is not known yet: [RunError::Request]. [RunError::NoFeedLink] for recordings without
    /// a [feed_link](Self::feed_link). [RunError::Module] with `Busy` where the module reads recordings for another job:
    /// this one is over, and begins anew later. Else what failed.
    pub async fn read(self, wanted: WantedOwned) -> Result<Reading<'a>, RunError> {
        let mut job = self.0;
        // the module says anew how much is done
        job.progress.done = None;
        let recordings = wanted.recordings.clone();
        let may_ask = if job.link.is_none() && !recordings.is_empty() {
            Err(RunError::NoFeedLink)
        } else {
            job.check.read(&wanted).map_err(RunError::request)
        };
        let begun = match may_ask {
            Ok(()) => {
                job.turns.step().await;
                let answer = job.module.read(job.cx, job.id, wanted).await;
                job.answered(answer)
            }
            Err(e) => Err(e),
        };
        let first = job.ended(begun).await?;
        Ok(Reading { job, first, wanted: recordings })
    }

    /// Ends the job: the person only looked.
    pub async fn stop(mut self) {
        self.0.stop().await;
    }
}

impl Reading<'_> {
    /// Makes one call of the module and gives what it brought. For tables only: [run](Self::run) takes recordings.
    ///
    /// # Errors
    ///
    /// [RunError::Request] once a recording is due. Else what failed; the job is over then, and the rows until then are no result.
    pub async fn step(&mut self, bytes: &mut dyn ByteSource) -> Result<Event, RunError> {
        if let NextOwned::Open { .. } = self.job.next {
            return self.job.ended(Err(RunError::request("recordings come by `Reading::run`"))).await;
        }
        self.step_beside(bytes, &mut |_| {}).await
    }

    async fn step_beside(&mut self, bytes: &mut dyn ByteSource, beside: Beside<'_>) -> Result<Event, RunError> {
        if let Some(rows) = self.first.take() {
            return Ok(Event::Rows(rows));
        }
        if let NextOwned::Done(rest) = &mut self.job.next {
            self.job.is_over = true;
            return Ok(Event::Done(core::mem::take(rest)));
        }
        Ok(self.job.step(bytes, beside).await?.map_or(Event::Working, Event::Rows))
    }

    /// Reads to the end: every row to `rows`, then every recording to `tracks`. What only the reading could show comes back.
    ///
    /// - `pace` is told the progress at each step and stops with `Break`. Where the [FeedLink] has a timer, it is asked also while
    ///   a frame or the disk is waited for. Without one it is asked again only once the disk goes on.
    /// - For each recording the sink begins a run and gets it back. [close](RecordingSink::close) is called once, last,
    ///   however the job ends, also without recordings.
    /// - The host waits [FRAME_WAIT_MAX](eventfull_reader_api::FRAME_WAIT_MAX) at most for a frame that the module promised.
    ///   That time runs only while nothing is left to take: a slow sink counts against no module.
    ///
    /// To end it early, stop it by `pace`. Where the future is dropped, the sink is told nothing, and the job stays open in
    /// the module.
    ///
    /// # Errors
    ///
    /// [RunError::Stopped] when `pace` stopped it, [RunError::Refused] when the sink refused a recording; else what failed.
    /// What the sinks took is no result then.
    pub async fn run<S: RecordingSink>(
        mut self,
        bytes: &mut dyn ByteSource,
        rows: &mut dyn RowSink,
        tracks: &mut S,
        pace: Pace<'_>,
    ) -> Result<RestOwned, RunError> {
        let wanted = core::mem::take(&mut self.wanted);
        let mut recordings = Recordings::new(tracks, self.job.link, wanted, (self.job.stores_here, self.job.turns.clone()));
        let ended = loop {
            match self.turn(bytes, rows, &mut recordings, pace).await {
                Ok(None) => {}
                Ok(Some(rest)) => break Ok(rest),
                Err(e) => break Err(e),
            }
        };
        recordings.close(ended).await
    }

    /// What is due before the next call of the module, and that call. The end, once it is there. An error ends the job.
    async fn turn<S: RecordingSink>(
        &mut self,
        bytes: &mut dyn ByteSource,
        rows: &mut dyn RowSink,
        recordings: &mut Recordings<'_, '_, S>,
        pace: Pace<'_>,
    ) -> Result<Option<RestOwned>, RunError> {
        let told = go_on(pace, self.job.progress);
        self.job.ended(told).await?;
        let taken = match self.job.next {
            NextOwned::Open { recording } => recordings.open(recording, self.job.desk(pace)).await,
            NextOwned::Room { until, .. } => recordings.take(until, self.job.desk(pace)).await,
            _ => Ok(()),
        };
        self.job.ended(taken).await?;
        match self.step_beside(bytes, &mut |cx| recordings.poll_beside(cx)).await? {
            Event::Rows(block) => {
                self.job.turns.step().await;
                let taken = rows.block(block).map_err(RunError::Sink);
                self.job.ended(taken).await?;
            }
            Event::Working => {}
            Event::Done(rest) => return Ok(Some(rest)),
        }
        Ok(None)
    }

    /// How far it is.
    pub const fn progress(&self) -> Progress {
        self.job.progress
    }

    /// Ends the job before all is read. What was taken so far is no result.
    pub async fn stop(mut self) {
        self.job.stop().await;
    }
}
