//! A reader that runs, between the host's calls and its work.

use eventfull_module_kit::{Result, Talk, Turn, failed, own_fault};
use eventfull_reader_api::{
    FoundOwned, JobCheck, LeftOutOwned, NextOwned, PartOwned, PartShapeOwned, ReadBreach, RequestOwned, RestOwned, StepOwned, WantedOwned,
};
use eventfull_table_api::{ConditionValueOwned, JobErrorOwned, KindOwned, NAME_MAX, NoteOwned, SENTENCE_MAX, is_text, name, sentence};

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

    pub(crate) fn read(&mut self, wanted: WantedOwned) -> Result<StepOwned> {
        self.check.read(&wanted)?;
        if !wanted.recordings.is_empty() {
            return Err(failed("The module gives the tables of a file, and none of its recordings."));
        }
        self.talk.answer(Answer::Parts(wanted.parts));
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
    found.parts.iter_mut().for_each(shown_part);
    shown_texts(&mut found.notes, &mut found.left_out);
}

/// The names, units and conditions of a part. One that fits stays as the file has it; a blank name stays blank.
fn shown_part(part: &mut PartOwned) {
    fit_name(&mut part.name);
    for condition in &mut part.conditions {
        fit_name(&mut condition.name);
        match &mut condition.value {
            ConditionValueOwned::Text(text) if !is_text(text, SENTENCE_MAX) => *text = sentence(text),
            ConditionValueOwned::Number { unit, .. } => fit_name(unit),
            _ => {}
        }
    }
    match &mut part.shape {
        PartShapeOwned::Table { columns, .. } => {
            for column in columns {
                fit_name(&mut column.name);
                fit_name(&mut column.unit);
                if let KindOwned::Choice { choices } = &mut column.kind {
                    choices.iter_mut().for_each(fit_name);
                }
            }
        }
        PartShapeOwned::Grid { axes, cells } => {
            for axis in axes {
                fit_name(&mut axis.name);
                fit_name(&mut axis.unit);
            }
            fit_name(&mut cells.name);
            fit_name(&mut cells.unit);
        }
        PartShapeOwned::Unknown(_) => {}
    }
}

fn fit_name(text: &mut String) {
    if !is_text(text, NAME_MAX) {
        *text = name(text);
    }
}

fn shown_texts(notes: &mut [NoteOwned], left_out: &mut [LeftOutOwned]) {
    for note in notes {
        note.text = sentence(&note.text);
    }
    for one in left_out {
        one.text = sentence(&one.text);
    }
}

#[cfg(test)]
#[expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]
mod tests {
    use eventfull_reader_api::{
        FileHeadOwned, FileInfoOwned, FoundOwned, NextOwned, PartOwned, PartShapeOwned, ReaderInfoOwned, RequestOwned, RestOwned, Sure,
    };
    use eventfull_table_api::{ColumnOwned, ConditionOwned, ConditionValueOwned, KindOwned, NAME_MAX, Role, Stored};

    use super::Job;
    use crate::{Desk, Reader, Result, Work, only};

    /// Says a file holds texts that cannot be shown as they are.
    struct Untidy;

    impl Reader for Untidy {
        fn info(&self) -> ReaderInfoOwned {
            ReaderInfoOwned {
                id: "untidy".to_owned(),
                label: "Untidy".to_owned(),
                about: "Says texts of a file.".to_owned(),
                extensions: vec![],
                signatures: vec![],
                settings: vec![],
            }
        }

        fn recognise(&self, _file: &FileHeadOwned) -> Option<(Sure, String)> {
            None
        }

        fn read(&self, _request: RequestOwned, mut desk: Desk) -> Work<Result<RestOwned>> {
            Box::pin(async move {
                let column = ColumnOwned {
                    name: "load\tcurrent".to_owned(),
                    unit: "m\nA".to_owned(),
                    role: Role::Measured,
                    kind: KindOwned::Number { stored: Stored::F64 },
                };
                let condition = ConditionOwned {
                    name: "c".repeat(NAME_MAX + 1),
                    value: ConditionValueOwned::Text("two\r\nlines".to_owned()),
                };
                let shape = PartShapeOwned::Table { columns: vec![column], rows: Some(0) };
                let part = PartOwned {
                    name: "Sweep\u{202e}".to_owned(),
                    conditions: vec![condition],
                    shape,
                };
                desk.choose(only(part)).await;
                Ok(RestOwned::default())
            })
        }
    }

    #[test]
    fn texts_of_a_file_are_made_fit_to_be_shown() {
        let request = RequestOwned {
            reader: "untidy".to_owned(),
            file: FileInfoOwned { name: "a".to_owned(), size: 0 },
            settings: vec![],
        };
        let step = Job::new(&Untidy, request).take().expect("the file is not refused");
        let NextOwned::Choose(FoundOwned { parts, .. }) = step.next else {
            panic!("no parts: {:?}", step.next);
        };
        let PartShapeOwned::Table { columns, .. } = &parts[0].shape else {
            panic!("no table");
        };
        assert_eq!((columns[0].name.as_str(), columns[0].unit.as_str()), ("load current", "m A"));
        assert_eq!(parts[0].name, "Sweep ");
        assert!(parts[0].conditions[0].name.len() <= NAME_MAX);
        assert_eq!(parts[0].conditions[0].value, ConditionValueOwned::Text("two  lines".to_owned()));
    }
}
