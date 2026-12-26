//! One drawing fetched from a module.

use core::ops::ControlFlow;

use eventfull_chart_api::{ChartInfoOwned, ChartModuleDyn, Checked, Filler, JobCheck, Next};
use eventfull_table_api::{BlockOwned, CellsOwned, JobId, blocks};
use eventfull_table_host::RunError;
use exact_units::Ppm;
use wire_weaver::CallContext;

use crate::{Ask, Failure};

/// What a run tells how much of the work is done, where the module says it: it answers whether to go on.
pub type Pace<'a> = &'a dyn Fn(Option<Ppm<u32>>) -> ControlFlow<()>;

/// Fetches drawings of one chart of a module.
///
/// The calls are async, as the contract is. A module in the app computes inside the call, and so does the check. So block on
/// them on a thread of their own, never on the one of the pointer: a [Tile](crate::Tile) does that.
#[derive(Clone, Copy)]
pub struct Drafter<'a> {
    module: &'a dyn ChartModuleDyn,
    cx: &'a CallContext,
    info: &'a ChartInfoOwned,
    rows_max: usize,
}

impl<'a> Drafter<'a> {
    /// For the chart `info` of `module`, called with `cx`.
    pub const fn new(module: &'a dyn ChartModuleDyn, cx: &'a CallContext, info: &'a ChartInfoOwned) -> Self {
        Self { module, cx, info, rows_max: usize::MAX }
    }

    /// The same, sending at most so many rows in a block. The contract's limit of its bytes holds too.
    ///
    /// # Panics
    ///
    /// It is 0.
    #[must_use]
    pub const fn rows_max(self, rows_max: usize) -> Self {
        assert!(rows_max > 0, "a block has rows");
        Self { rows_max, ..self }
    }

    /// The drawing for `ask`, all of it checked.
    ///
    /// `pace` is asked before each call and stops the run with `Break`. Await it to its end: dropped before, it leaves the
    /// job open in the module.
    ///
    /// # Errors
    ///
    /// [RunError::Stopped] when `pace` stopped it; else what failed.
    pub async fn draw(&self, ask: &Ask, pace: Pace<'_>) -> Result<Checked, Failure> {
        ask.check(self.info)?;
        go_on(pace, None)?;
        let job = self
            .module
            .begin(self.cx, ask.request().clone())
            .await
            .map_err(RunError::from)
            .map_err(Failure::Run)?;
        let drawn = self.carry(job, ask, pace).await;
        if drawn.is_err() {
            // the run already ends with the error that matters, and a job that is gone is no error
            drop(self.module.cancel(self.cx, job).await);
        }
        drawn
    }

    /// Carries all rows in and the drawing out.
    async fn carry(&self, job: JobId, ask: &Ask, pace: Pace<'_>) -> Result<Checked, Failure> {
        let Self { module, cx, .. } = *self;
        let mut check = JobCheck::new(ask.request());
        let mut rows = self.rows(ask);
        let mut filler: Option<Filler> = None;
        let (mut next, mut share) = (Next::Block, None);
        loop {
            if let Next::Take { done } = next {
                share = done.or(share);
            }
            if matches!(next, Next::Done) {
                break;
            }
            // asked before the next call: a call may take long
            go_on(pace, share)?;
            let answer = match next {
                Next::Block => {
                    if let Some(block) = rows.next() {
                        check.write(&block).map_err(Failure::request)?;
                        module.write(cx, job, block).await
                    } else {
                        check.finish().map_err(Failure::request)?;
                        module.finish(cx, job).await
                    }
                }
                _ => {
                    check.take().map_err(Failure::request)?;
                    module.take(cx, job).await
                }
            };
            let answer = answer.map_err(RunError::from).map_err(Failure::Run)?;
            check.answer(&answer).map_err(Failure::answer)?;
            if let Some(message) = &answer.message {
                match &mut filler {
                    Some(filler) => filler.block(message)?,
                    None => filler = Some(ask.request().offer(ask.keys(), |offered| Filler::new(message, offered))?),
                }
            }
            next = answer.next;
        }
        // the check let no job end without a drawing
        let filler = filler.ok_or_else(|| Failure::answer("it ended without a drawing"))?;
        Ok(filler.finish(ask)?)
    }

    /// The rows of all tables in blocks, table after table. A block is made when it is due.
    fn rows<'r>(&self, ask: &'r Ask) -> impl Iterator<Item = BlockOwned> + use<'r> {
        let rows_max = self.rows_max;
        ask.tables().iter().zip(0_u16..).flat_map(move |(table, at)| {
            let rows = table.iter().map(|cells| cells.values.len()).max().unwrap_or(0);
            let starts = (0..rows).step_by(rows_max);
            starts.flat_map(move |from| {
                let part = |cells: &CellsOwned| cells.part(from..from.saturating_add(rows_max));
                blocks(at, table.iter().map(part).collect())
            })
        })
    }
}

/// An error once the run is to stop.
fn go_on(pace: Pace<'_>, done: Option<Ppm<u32>>) -> Result<(), Failure> {
    if pace(done).is_break() {
        Err(Failure::Run(RunError::Stopped))
    } else {
        Ok(())
    }
}
