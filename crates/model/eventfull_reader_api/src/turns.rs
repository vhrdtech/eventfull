//! Whose turn it is in a job, and whether what comes is what was said.

use eventfull_table_api::{BlockCheck, Breach, IdleCheck, What, require};

use crate::{ASK_BYTES_MAX, ASK_COST_MIN, ASKED_FREE_MAX, Ask, FoundOwned, NextOwned, PASSES_MAX, ReadBreach, StepOwned};

/// A job as it runs, checked call by call: the host's calls and the module's answers.
///
/// A host asks it before each call and with each answer, a module's kit the other way round. Both see the same faults.
#[derive(Debug, Clone)]
pub struct JobCheck {
    /// The bytes of the file.
    size: u64,
    /// What the module asked for so far, the smallest question at [ASK_COST_MIN].
    asked: u64,
    found: Option<FoundOwned>,
    /// The parts being read, once the host chose.
    blocks: Option<BlockCheck>,
    idle: IdleCheck,
    turn: Turn,
}

/// What is due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Turn {
    /// A call of `take`.
    Take,
    /// A call of `give` with these bytes.
    Give(Ask),
    /// A call of `read`.
    Read,
    /// The module's answer.
    Answer,
    /// Nothing: the job is over.
    Over,
}

impl JobCheck {
    /// The job on a file of `size` bytes that `begin` started. A call of `take` is due.
    pub fn new(size: u64) -> Self {
        Self {
            size,
            asked: 0,
            found: None,
            blocks: None,
            idle: IdleCheck::default(),
            turn: Turn::Take,
        }
    }

    /// The host calls `take`.
    ///
    /// # Errors
    ///
    /// It is not due.
    pub fn take(&mut self) -> Result<(), ReadBreach> {
        require(self.turn == Turn::Take, Breach::OutOfTurn)?;
        self.turn = Turn::Answer;
        Ok(())
    }

    /// The host calls `give` with so many bytes.
    ///
    /// # Errors
    ///
    /// It is not due, or they are more or fewer than were asked for.
    pub fn give(&mut self, given: usize) -> Result<(), ReadBreach> {
        let Turn::Give(ask) = self.turn else {
            return Err(Breach::OutOfTurn.into());
        };
        self.turn = Turn::Answer;
        let (given, asked) = (given as u64, u64::from(ask.len));
        if given == asked {
            Ok(())
        } else {
            Err(ReadBreach::Given { given, asked })
        }
    }

    /// The host calls `read` with `parts`: places in what was found, each above the one before.
    ///
    /// # Errors
    ///
    /// It is not due, or the parts are none, not there or not in order.
    pub fn read(&mut self, parts: &[u16]) -> Result<(), ReadBreach> {
        require(self.turn == Turn::Read, Breach::OutOfTurn)?;
        self.turn = Turn::Answer;
        require(!parts.is_empty(), Breach::TooFew(What::Table))?;
        require(parts.is_sorted_by(|a, b| a < b), Breach::Unfit(What::Table))?;
        let found = self.found.as_ref().ok_or(Breach::OutOfTurn)?;
        let expected = parts.iter().map(|at| found.parts.get(usize::from(*at)).map(|part| part.expected(*at)));
        let expected = expected.collect::<Option<Vec<_>>>().ok_or(Breach::NoPlace(What::Table))?;
        self.blocks = Some(BlockCheck::new(expected));
        self.idle = IdleCheck::default();
        Ok(())
    }

    /// The module answers with `step`.
    ///
    /// # Errors
    ///
    /// It is not due, asks for bytes it can't have, or is not what the module said before.
    pub fn step(&mut self, step: &StepOwned) -> Result<(), ReadBreach> {
        require(self.turn == Turn::Answer, Breach::OutOfTurn)?;
        let rows = match (&step.block, &mut self.blocks) {
            (None, _) => 0,
            (Some(block), Some(blocks)) => blocks.block(block)?,
            (Some(_), None) => return Err(Breach::OutOfTurn.into()),
        };
        self.turn = match &step.next {
            NextOwned::Give(ask) => {
                self.ask(*ask)?;
                Turn::Give(*ask)
            }
            NextOwned::Take { done } => {
                self.idle.step(rows > 0, *done)?;
                Turn::Take
            }
            NextOwned::Choose(found) => {
                require(self.found.is_none(), Breach::OutOfTurn)?;
                found.check(self.size)?;
                self.found = Some(found.clone());
                Turn::Read
            }
            NextOwned::Done(rest) => {
                let (Some(found), Some(blocks)) = (&self.found, &self.blocks) else {
                    return Err(Breach::OutOfTurn.into());
                };
                blocks.end()?;
                rest.check(self.size, &found.columns())?;
                Turn::Over
            }
            NextOwned::Unknown(_) => return Err(Breach::Newer(What::Progress).into()),
        };
        Ok(())
    }

    /// What the module found in the file, once it said so.
    pub const fn found(&self) -> Option<&FoundOwned> {
        self.found.as_ref()
    }

    /// Whether the job is over.
    pub fn is_over(&self) -> bool {
        self.turn == Turn::Over
    }

    fn ask(&mut self, ask: Ask) -> Result<(), ReadBreach> {
        let within = ask.at.checked_add(u64::from(ask.len)).is_some_and(|end| end <= self.size);
        if !within || ask.len == 0 || ask.len > ASK_BYTES_MAX {
            return Err(ReadBreach::Ask { ask, size: self.size });
        }
        self.asked = self.asked.saturating_add(u64::from(ask.len).max(ASK_COST_MIN));
        let max = self.size.saturating_mul(PASSES_MAX).saturating_add(ASKED_FREE_MAX);
        if self.asked > max {
            Err(ReadBreach::AskedTooMuch { max })
        } else {
            Ok(())
        }
    }
}
