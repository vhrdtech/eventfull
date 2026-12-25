//! A reader that runs, between the host's calls and its work.

use eventfull_module_kit::{Result, Talk, Turn, failed, own_fault};
use eventfull_reader_api::{FoundOwned, JobCheck, LeftOutOwned, NextOwned, ReadBreach, RequestOwned, RestOwned, StepOwned};
use eventfull_table_api::{JobErrorOwned, NoteOwned, sentence};

use crate::desk::{Answer, Question};
use crate::{Desk, Reader};

/// A running reader.
#[derive(Debug)]
pub(crate) struct Job {
    talk: Talk<Question, Answer, Result<RestOwned>>,
    check: JobCheck,
    has_begun: bool,
}

impl Job {
    pub(crate) fn new(reader: &dyn Reader, request: RequestOwned) -> Self {
        let size = request.file.size;
        let talk = Talk::new(|line| reader.read(request, Desk::new(size, line)));
        Self { talk, check: JobCheck::new(size), has_begun: false }
    }

    pub(crate) fn is_over(&self) -> bool {
        self.check.is_over()
    }

    pub(crate) fn take(&mut self) -> Result<StepOwned> {
        self.check.take()?;
        if self.has_begun {
            self.talk.answer(Answer::GoOn);
        }
        self.has_begun = true;
        self.go()
    }

    pub(crate) fn give(&mut self, bytes: Vec<u8>) -> Result<StepOwned> {
        self.check.give(bytes.len())?;
        self.talk.answer(Answer::Bytes(bytes));
        self.go()
    }

    pub(crate) fn read(&mut self, parts: Vec<u16>) -> Result<StepOwned> {
        self.check.read(&parts)?;
        self.talk.answer(Answer::Parts(parts));
        self.go()
    }

    /// Lets the work go on to its next question. An answer that breaks the contract never leaves the module.
    fn go(&mut self) -> Result<StepOwned> {
        let next = |next| StepOwned { block: None, next };
        let step = match self.talk.go() {
            Turn::Asked(Question::Bytes(ask)) => next(NextOwned::Give(ask)),
            Turn::Asked(Question::Choose(mut found)) => {
                shown(&mut found);
                next(NextOwned::Choose(found))
            }
            Turn::Asked(Question::Give(block)) => StepOwned { block: Some(block), next: NextOwned::Take { done: None } },
            Turn::Asked(Question::Rest(done)) => next(NextOwned::Take { done }),
            Turn::Done(end) => {
                let mut rest = end?;
                shown_texts(&mut rest.notes, &mut rest.left_out);
                next(NextOwned::Done(rest))
            }
            Turn::Stuck => return Err(failed("The module is faulty: its work waits for something that is not the app.")),
        };
        self.check.step(&step).map_err(fault)?;
        Ok(step)
    }
}

/// What is told where the author's own code is about to break the contract.
fn fault(breach: ReadBreach) -> JobErrorOwned {
    match breach {
        ReadBreach::Table(breach) => own_fault(breach),
        other => failed(format!("The module is faulty: {other}.")),
    }
}

/// Makes the texts of `found` fit to be shown: they come from the file.
fn shown(found: &mut FoundOwned) {
    shown_texts(&mut found.notes, &mut found.left_out);
}

fn shown_texts(notes: &mut [NoteOwned], left_out: &mut [LeftOutOwned]) {
    for note in notes {
        note.text = sentence(&note.text);
    }
    for one in left_out {
        one.text = sentence(&one.text);
    }
}
