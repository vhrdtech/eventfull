//! A step run over the app's rows.

use eventfull_step_api::{FindingsOwned, JobCheck, NextOwned, PlanOwned, RequestOwned, StepInfoOwned, StepModuleDyn};
use eventfull_table_api::{BlockOwned, CellsOwned, JobId, blocks};
use exact_units::Bytes;
use wire_weaver::CallContext;

use crate::room::Room;
use crate::{OwnError, Pace, Progress, RESULT_BYTES_MAX, RowSink, RunError};

/// The rows of a table that goes into a step.
pub trait RowSource {
    /// The next rows, a list of cells per column as the request named them; any number of rows. None after the last one.
    ///
    /// # Errors
    ///
    /// They were not read.
    fn next(&mut self) -> Result<Option<Vec<CellsOwned>>, OwnError>;
}

/// Rows at hand: they come in one piece.
impl RowSource for Option<Vec<CellsOwned>> {
    fn next(&mut self) -> Result<Option<Vec<CellsOwned>>, OwnError> {
        Ok(self.take())
    }
}

impl<F: FnMut() -> Result<Option<Vec<CellsOwned>>, OwnError>> RowSource for F {
    fn next(&mut self) -> Result<Option<Vec<CellsOwned>>, OwnError> {
        self()
    }
}

/// Runs one step of a module.
#[derive(Clone, Copy)]
pub struct Stepper<'a> {
    module: &'a dyn StepModuleDyn,
    cx: &'a CallContext,
    info: &'a StepInfoOwned,
    bytes_max: Bytes<u64>,
}

impl<'a> Stepper<'a> {
    /// The step `info` of `module`, called with `cx`.
    pub const fn new(module: &'a dyn StepModuleDyn, cx: &'a CallContext, info: &'a StepInfoOwned) -> Self {
        Self { module, cx, info, bytes_max: RESULT_BYTES_MAX }
    }

    /// The same, taking at most so many bytes of a result.
    #[must_use]
    pub const fn bytes_max(self, bytes_max: Bytes<u64>) -> Self {
        Self { bytes_max, ..self }
    }

    /// What the step would make of `request`: the tables that come out, and what the person should know before. No row is
    /// read.
    ///
    /// # Errors
    ///
    /// [RunError::Module] with why it can't work on this; else what failed.
    pub async fn check(&self, request: &RequestOwned) -> Result<PlanOwned, RunError> {
        request.check(self.info).map_err(RunError::request)?;
        let plan = self.module.check(self.cx, request.clone()).await?;
        plan.check(request).map_err(RunError::answer)?;
        Ok(plan)
    }

    /// Runs the step on `request`, for which [check](Self::check) gave `plan`. `sources` has the rows of each table of the
    /// request, in its order. The rows that come out go to `sink`, which knows their tables from the plan. The findings are
    /// what it found beside them.
    ///
    /// `pace` is told the progress at each call and stops the run with `Break`. Await it to its end: dropped before, it leaves
    /// the job open in the module. After an error, what the sink took is no result.
    ///
    /// # Errors
    ///
    /// [RunError::Stopped] when `pace` stopped it; else what failed.
    pub async fn run(
        &self,
        request: &RequestOwned,
        plan: &PlanOwned,
        sources: &mut [Box<dyn RowSource + '_>],
        sink: &mut dyn RowSink,
        pace: Pace<'_>,
    ) -> Result<FindingsOwned, RunError> {
        request.check(self.info).map_err(RunError::request)?;
        if sources.len() != request.tables.len() {
            return Err(RunError::request("there are not as many sources as tables"));
        }
        let check = JobCheck::new(request.clone(), plan.clone()).map_err(RunError::request)?;
        go_on(pace, Progress::default())?;
        let job = self.module.begin(self.cx, request.clone()).await?;
        let run = Run {
            stepper: self,
            job,
            check,
            room: Room::new(self.bytes_max),
            progress: Progress::default(),
            pace,
        };
        let found = run.carry(sources, sink).await;
        if found.is_err() {
            // the run already ends with the error that matters, and a job that is gone is no error
            drop(self.module.cancel(self.cx, job).await);
        }
        found
    }
}

/// A run the module has begun.
struct Run<'a> {
    stepper: &'a Stepper<'a>,
    job: JobId,
    check: JobCheck,
    room: Room,
    progress: Progress,
    pace: Pace<'a>,
}

impl Run<'_> {
    /// Carries all rows in and all rows out.
    async fn carry(mut self, sources: &mut [Box<dyn RowSource + '_>], sink: &mut dyn RowSink) -> Result<FindingsOwned, RunError> {
        let Stepper { module, cx, .. } = *self.stepper;
        let mut rows = Rows { sources, at: 0, waiting: Vec::new() };
        let mut next = NextOwned::Block;
        loop {
            // told before the next call: a call may take long
            if let NextOwned::Take { done } = next {
                self.progress.done = done.or(self.progress.done);
            }
            go_on(self.pace, self.progress)?;
            let answer = match next {
                NextOwned::Block => {
                    if let Some(block) = rows.next()? {
                        self.check.write(&block).map_err(RunError::request)?;
                        let more = block.columns.first().map_or(0, |cells| cells.values.len());
                        self.progress.rows_in += more as u64;
                        module.write(cx, self.job, block).await
                    } else {
                        self.check.finish().map_err(RunError::request)?;
                        module.finish(cx, self.job).await
                    }
                }
                NextOwned::Take { .. } => {
                    self.check.take().map_err(RunError::request)?;
                    module.take(cx, self.job).await
                }
                NextOwned::Done(findings) => return Ok(findings),
                NextOwned::Unknown(_) => return Err(RunError::answer("it answers what this version does not know")),
            };
            let step = answer?;
            self.check.step(&step).map_err(RunError::answer)?;
            if let Some(block) = step.block {
                self.room.take(&block)?;
                self.progress.rows_out += block.columns.first().map_or(0, |cells| cells.values.len()) as u64;
                sink.block(block).map_err(RunError::Sink)?;
            }
            next = step.next;
        }
    }
}

/// The rows of all tables, cut to blocks.
struct Rows<'a, 'b> {
    sources: &'a mut [Box<dyn RowSource + 'b>],
    at: u16,
    /// Blocks still to send, the next one last.
    waiting: Vec<BlockOwned>,
}

impl Rows<'_, '_> {
    fn next(&mut self) -> Result<Option<BlockOwned>, RunError> {
        while self.waiting.is_empty() {
            let Some(source) = self.sources.get_mut(usize::from(self.at)) else {
                return Ok(None);
            };
            match source.next().map_err(RunError::Source)? {
                Some(columns) => {
                    self.waiting = blocks(self.at, columns);
                    self.waiting.reverse();
                }
                None => self.at += 1,
            }
        }
        Ok(self.waiting.pop())
    }
}

/// Tells `progress`; an error once the run is to stop.
pub(crate) fn go_on(pace: Pace<'_>, progress: Progress) -> Result<(), RunError> {
    if pace(progress).is_break() {
        Err(RunError::Stopped)
    } else {
        Ok(())
    }
}
