//! Whose turn it is in a job, and whether what comes is due.

use eventfull_table_api::{BlockCheck, BlockOwned, Breach, Expected, IdleCheck, What, require};

use crate::{AnswerOwned, Next, RequestOwned};

/// A job as it runs, checked call by call: the host's calls and the module's answers.
///
/// A host asks it before each call and with each answer, a module's kit the other way round. Both see the same faults.
/// It counts messages and does not read them: that is for [Filler](crate::Filler).
#[derive(Debug, Clone)]
pub struct JobCheck {
    inputs: BlockCheck,
    idle: IdleCheck,
    turn: Turn,
    /// Every row went in.
    is_whole: bool,
    /// A message came.
    has_message: bool,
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
    /// The job of `request`, checked before.
    pub fn new(request: &RequestOwned) -> Self {
        let tables = request.tables.iter().zip(0_u16..);
        let tables = tables.map(|(table, at)| Expected::new(at, table.columns.iter().map(|c| &c.column), Some(table.rows)));
        Self {
            inputs: BlockCheck::new(tables.collect()),
            idle: IdleCheck::default(),
            turn: Turn::Block,
            is_whole: false,
            has_message: false,
        }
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
        self.is_whole = true;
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

    /// The module answers.
    ///
    /// # Errors
    ///
    /// It is not due: a message before every row went in, an end without a drawing, or nothing for too long.
    pub fn answer(&mut self, answer: &AnswerOwned) -> Result<(), Breach> {
        self.call(Turn::Answer)?;
        let gave = answer.message.is_some();
        require(self.is_whole || !gave, Breach::OutOfTurn)?;
        self.has_message |= gave;
        self.turn = match answer.next {
            Next::Block => {
                require(!self.is_whole, Breach::OutOfTurn)?;
                Turn::Block
            }
            Next::Take { done } => {
                self.idle.step(gave, done)?;
                Turn::Take
            }
            Next::Done => {
                require(self.is_whole && self.has_message, Breach::OutOfTurn)?;
                Turn::Over
            }
            Next::Unknown(_) => return Err(Breach::Newer(What::Progress)),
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
