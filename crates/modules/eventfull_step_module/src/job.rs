//! A step that runs, between the host's calls and its work.

use eventfull_module_kit::{Question, Reply, Result, Talk, Turn, failed, own_fault};
use eventfull_step_api::{FindingsOwned, JobCheck, NextOwned, PlanOwned, RequestOwned, StepOwned};
use eventfull_table_api::{BlockOwned, name, sentence};

use crate::{Desk, Step};

/// A running step.
#[derive(Debug)]
pub(crate) struct Job {
    talk: Talk<Question<BlockOwned>, Reply, Result<FindingsOwned>>,
    check: JobCheck,
    /// A block the work has not taken yet.
    input: Option<BlockOwned>,
    /// No block follows.
    is_whole: bool,
    at: At,
}

/// Where the work is.
#[derive(Debug)]
enum At {
    /// It has not begun.
    Start,
    /// It waits for a block.
    Hungry,
    /// It gave something and rests.
    Resting,
    /// It is over, before the last block or with it.
    Over(FindingsOwned),
}

impl Job {
    pub(crate) fn new(step: &dyn Step, request: RequestOwned, plan: PlanOwned) -> Result<Self> {
        let check = JobCheck::new(request.clone(), plan).map_err(own_fault)?;
        let tables = request.tables.iter().map(|table| (table.columns.len(), table.rows)).collect();
        let talk = Talk::new(|line| {
            let desk = Desk::new(tables, line);
            step.run(request, desk)
        });
        Ok(Self { talk, check, input: None, is_whole: false, at: At::Start })
    }

    pub(crate) fn is_over(&self) -> bool {
        self.check.is_over()
    }

    pub(crate) fn write(&mut self, block: BlockOwned) -> Result<StepOwned> {
        self.check.write(&block)?;
        self.input = Some(block);
        self.checked()
    }

    pub(crate) fn finish(&mut self) -> Result<StepOwned> {
        self.check.finish()?;
        self.is_whole = true;
        self.checked()
    }

    pub(crate) fn take(&mut self) -> Result<StepOwned> {
        self.check.take()?;
        self.checked()
    }

    /// The next answer. One that breaks the contract never leaves the module.
    fn checked(&mut self) -> Result<StepOwned> {
        let step = self.go()?;
        self.check.step(&step).map_err(own_fault)?;
        Ok(step)
    }

    /// Lets the work go on until it gives something, rests, or waits for a block that is not there.
    fn go(&mut self) -> Result<StepOwned> {
        loop {
            match &mut self.at {
                At::Start => {}
                At::Resting => self.talk.answer(Reply::GoOn),
                At::Hungry => match self.input.take() {
                    Some(block) => self.talk.answer(Reply::Block(Some(block))),
                    None if self.is_whole => self.talk.answer(Reply::Block(None)),
                    None => return Ok(StepOwned { block: None, next: NextOwned::Block }),
                },
                At::Over(findings) => {
                    // a work may be over before it has seen every row
                    self.input = None;
                    let next = if self.is_whole {
                        NextOwned::Done(core::mem::take(findings))
                    } else {
                        NextOwned::Block
                    };
                    return Ok(StepOwned { block: None, next });
                }
            }
            match self.talk.go() {
                Turn::Asked(Question::Next) => self.at = At::Hungry,
                Turn::Asked(Question::Give(block)) => {
                    self.at = At::Resting;
                    let next = NextOwned::Take { done: None };
                    return Ok(StepOwned { block: Some(block), next });
                }
                Turn::Asked(Question::Rest(done)) => {
                    self.at = At::Resting;
                    return Ok(StepOwned { block: None, next: NextOwned::Take { done } });
                }
                Turn::Done(end) => self.at = At::Over(shown(end?)),
                Turn::Stuck => return Err(failed("The module is faulty: its work waits for something that is not the app.")),
            }
        }
    }
}

/// `findings` with texts that can be shown: names in them may come from outside.
fn shown(mut findings: FindingsOwned) -> FindingsOwned {
    findings.bands.iter_mut().for_each(|band| band.name = name(&band.name));
    findings.marks.iter_mut().for_each(|mark| mark.name = name(&mark.name));
    findings.figures.iter_mut().for_each(|figure| figure.name = name(&figure.name));
    findings.limits.iter_mut().for_each(|limit| limit.name = name(&limit.name));
    findings.notes.iter_mut().for_each(|note| note.text = sentence(&note.text));
    findings
}
