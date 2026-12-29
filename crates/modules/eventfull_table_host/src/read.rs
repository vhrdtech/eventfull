//! A file read by a module, one call at a time.

use eventfull_reader_api::{
    FileHeadOwned, FoundOwned, GuessOwned, JobCheck, NextOwned, ReaderInfoOwned, ReaderModuleDyn, RequestOwned, RestOwned, StepOwned,
    WantedOwned,
};
use eventfull_table_api::{BlockOwned, JobErrorOwned, JobId};
use exact_units::{Bytes, Ppm};
use wire_weaver::CallContext;
use wire_weaver::call::CallError;

use crate::room::Room;
use crate::run::go_on;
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

/// A file whose rows come: those of the parts that were chosen.
///
/// Dropped without [stop](Self::stop) before [Event::Done] or an error, it leaves the job open in the module.
pub struct Reading<'a> {
    job: Job<'a>,
    /// Rows that came with the choice.
    first: Option<BlockOwned>,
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
    /// It ended, by itself or by an error.
    is_over: bool,
}

impl Job<'_> {
    /// Makes the call that is due and gives the rows it brought. An error ends the job.
    async fn step(&mut self, bytes: &mut dyn ByteSource) -> Result<Option<BlockOwned>, RunError> {
        let stepped = self.stepped(bytes).await;
        self.ended(stepped).await
    }

    async fn stepped(&mut self, bytes: &mut dyn ByteSource) -> Result<Option<BlockOwned>, RunError> {
        if self.is_over {
            return Err(RunError::request("the job is over"));
        }
        let answer = match &self.next {
            NextOwned::Give(ask) => {
                let given = bytes.bytes(ask.at, ask.len).map_err(RunError::Source)?;
                if given.len() != ask.len as usize {
                    return Err(RunError::Source("the file is shorter than it was".into()));
                }
                self.check.give(given.len()).map_err(RunError::request)?;
                self.module.give(self.cx, self.id, given).await
            }
            NextOwned::Take { .. } => {
                self.check.take().map_err(RunError::request)?;
                self.module.take(self.cx, self.id).await
            }
            // the check lets no recording begin, as none is asked for
            NextOwned::Choose(_) | NextOwned::Open { .. } | NextOwned::Room { .. } | NextOwned::Done(_) | NextOwned::Unknown(_) => {
                return Ok(None);
            }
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
        if let NextOwned::Take { done } = step.next {
            self.progress.done = done.or(self.progress.done);
        }
        self.next = step.next;
        Ok(step.block)
    }

    /// `result`; an error is also the end of the job in the module.
    async fn ended<T>(&mut self, result: Result<T, RunError>) -> Result<T, RunError> {
        if result.is_err() {
            self.stop().await;
        }
        result
    }

    async fn stop(&mut self) {
        if !self.is_over {
            self.is_over = true;
            // it is over either way, and a job that is gone is no error
            drop(self.module.cancel(self.cx, self.id).await);
        }
    }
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
            is_over: false,
        }))
    }

    /// The same, taking at most so many bytes of rows.
    #[must_use]
    pub fn bytes_max(self, bytes_max: Bytes<u64>) -> Self {
        Self(Job { room: Room::new(bytes_max), ..self.0 })
    }

    /// Makes one call of the module. What the file holds, once the module knows it; none before.
    ///
    /// # Errors
    ///
    /// What failed; the job is over then.
    pub async fn step(&mut self, bytes: &mut dyn ByteSource) -> Result<Option<&FoundOwned>, RunError> {
        self.0.step(bytes).await?;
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

    /// Takes in the `parts` of what was found: their places, rising, at least one.
    ///
    /// # Errors
    ///
    /// The parts are not there, or what is found is not known yet: [RunError::Request]. Else what failed.
    pub async fn read(self, parts: &[u16]) -> Result<Reading<'a>, RunError> {
        let mut job = self.0;
        // the module says anew how much is done
        job.progress.done = None;
        let wanted = WantedOwned { parts: parts.to_vec(), recordings: Vec::new() };
        let begun = match job.check.read(&wanted).map_err(RunError::request) {
            Ok(()) => {
                let answer = job.module.read(job.cx, job.id, wanted).await;
                job.answered(answer)
            }
            Err(e) => Err(e),
        };
        let first = job.ended(begun).await?;
        Ok(Reading { job, first })
    }

    /// Ends the job: the person only looked.
    pub async fn stop(mut self) {
        self.0.stop().await;
    }
}

impl Reading<'_> {
    /// Makes one call of the module and gives what it brought.
    ///
    /// # Errors
    ///
    /// What failed; the job is over then, and the rows until then are no result.
    pub async fn step(&mut self, bytes: &mut dyn ByteSource) -> Result<Event, RunError> {
        if let Some(rows) = self.first.take() {
            return Ok(Event::Rows(rows));
        }
        if let NextOwned::Done(rest) = &mut self.job.next {
            self.job.is_over = true;
            return Ok(Event::Done(core::mem::take(rest)));
        }
        Ok(self.job.step(bytes).await?.map_or(Event::Working, Event::Rows))
    }

    /// Reads to the end: every row to `sink`. `pace` is told the progress at each step and stops with `Break`. What only the
    /// rows could show comes back.
    ///
    /// # Errors
    ///
    /// [RunError::Stopped] when `pace` stopped it; else what failed. What the sink took is no result then.
    pub async fn run(mut self, bytes: &mut dyn ByteSource, sink: &mut dyn RowSink, pace: Pace<'_>) -> Result<RestOwned, RunError> {
        loop {
            let told = go_on(pace, self.job.progress);
            self.job.ended(told).await?;
            match self.step(bytes).await? {
                Event::Rows(rows) => {
                    let taken = sink.block(rows).map_err(RunError::Sink);
                    self.job.ended(taken).await?;
                }
                Event::Working => {}
                Event::Done(rest) => return Ok(rest),
            }
        }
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
