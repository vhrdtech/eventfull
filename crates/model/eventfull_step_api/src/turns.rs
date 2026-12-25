//! Whose turn it is in a job, and whether what comes is what was said.

use eventfull_table_api::{BlockCheck, BlockOwned, Breach, Expected, IdleCheck, require};

use crate::{NextOwned, PlanOwned, RequestOwned, Rows, StepOwned};

/// A job as it runs, checked call by call: the host's calls and the module's answers.
///
/// A host asks it before each call and with each answer, a module's kit the other way round. Both see the same faults.
#[derive(Debug, Clone)]
pub struct JobCheck {
    request: RequestOwned,
    plan: PlanOwned,
    inputs: BlockCheck,
    outputs: BlockCheck,
    idle: IdleCheck,
    turn: Turn,
    finished: bool,
}

/// What is due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Turn {
    /// A call with a block, or the end of them.
    Block,
    /// A call of `take`.
    Take,
    /// The module's answer.
    Answer,
    /// Nothing: the job is over.
    Over,
}

impl JobCheck {
    /// The job of `request` with the module's `plan`, both checked before.
    ///
    /// # Errors
    ///
    /// The plan has the rows of a table that is not there.
    pub fn new(request: RequestOwned, plan: PlanOwned) -> Result<Self, Breach> {
        let inputs = request.tables.iter().zip(0_u16..);
        let inputs = inputs.map(|(table, at)| Expected::new(at, table.columns.iter().map(|c| &c.column), Some(table.rows)));
        let inputs = BlockCheck::new(inputs.collect());
        let mut outputs = Vec::new();
        for (table, at) in plan.tables.iter().zip(0_u16..) {
            let said = match table.rows {
                Rows::Of { table } => {
                    let of = request.tables.get(usize::from(table));
                    Some(of.ok_or(Breach::NoPlace(eventfull_table_api::What::Row))?.rows)
                }
                Rows::Own { rows } => rows,
                Rows::Unknown(_) => return Err(Breach::Newer(eventfull_table_api::What::Row)),
            };
            outputs.push(Expected::new(at, table.columns.iter().map(|c| &c.column), said));
        }
        Ok(Self {
            inputs,
            outputs: BlockCheck::new(outputs),
            request,
            plan,
            idle: IdleCheck::default(),
            turn: Turn::Block,
            finished: false,
        })
    }

    /// The host calls `write` with `block`.
    ///
    /// # Errors
    ///
    /// It is not due, or the block is not what the request said.
    pub fn write(&mut self, block: &BlockOwned) -> Result<(), Breach> {
        self.call(Turn::Block)?;
        self.inputs.block(block).map(drop)
    }

    /// The host calls `finish`.
    ///
    /// # Errors
    ///
    /// It is not due, or rows are missing.
    pub fn finish(&mut self) -> Result<(), Breach> {
        self.call(Turn::Block)?;
        self.finished = true;
        self.inputs.end()
    }

    /// The host calls `take`.
    ///
    /// # Errors
    ///
    /// It is not due.
    pub fn take(&mut self) -> Result<(), Breach> {
        self.call(Turn::Take)
    }

    /// The module answers with `step`.
    ///
    /// # Errors
    ///
    /// It is not due, or is not what the module's plan said.
    pub fn step(&mut self, step: &StepOwned) -> Result<(), Breach> {
        self.call(Turn::Answer)?;
        let rows = step.block.as_ref().map_or(Ok(0), |block| self.outputs.block(block))?;
        self.turn = match &step.next {
            NextOwned::Block => {
                require(!self.finished, Breach::OutOfTurn)?;
                Turn::Block
            }
            NextOwned::Take { done } => {
                self.idle.step(rows > 0, *done)?;
                Turn::Take
            }
            NextOwned::Done(findings) => {
                require(self.finished, Breach::OutOfTurn)?;
                self.outputs.end()?;
                findings.check(&self.request, &self.plan)?;
                Turn::Over
            }
            NextOwned::Unknown(_) => return Err(Breach::Newer(eventfull_table_api::What::Progress)),
        };
        Ok(())
    }

    /// Whether the job is over.
    pub fn is_over(&self) -> bool {
        self.turn == Turn::Over
    }

    /// Goes on from `due`: to an answer after a call. An answer sets its own.
    fn call(&mut self, due: Turn) -> Result<(), Breach> {
        require(self.turn == due, Breach::OutOfTurn)?;
        self.turn = Turn::Answer;
        Ok(())
    }
}
