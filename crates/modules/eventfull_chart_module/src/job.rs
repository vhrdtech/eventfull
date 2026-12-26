//! A chart being drawn, between the host's calls and its work.

use core::convert::Infallible;
use std::collections::VecDeque;

use eventfull_chart_api::{AnswerOwned, ChartKind, DrawnOwned, JobCheck, Keys, Next, Refused, RequestOwned, Tables, VALUES_MAX, Why};
use eventfull_module_kit::{Question, Reply, Result, Talk, Turn, failed, own_fault, too_large};
use eventfull_table_api::{BlockOwned, ValuesOwned};

use crate::sheet::filled;
use crate::{Chart, Desk, Sent};

/// A running work.
#[derive(Debug)]
pub(crate) struct Job {
    talk: Talk<Question<Infallible>, Reply, Result<Sent>>,
    check: JobCheck,
    kind: ChartKind,
    request: RequestOwned,
    /// The numbers that came in, for the check of a drawing that uses them. None where there are too many to keep.
    kept: Option<Kept>,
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
    /// It rests.
    Resting,
    /// It is over, before the last block or with it.
    Over(Box<Sent>),
    /// Its messages are on their way.
    Sending(VecDeque<Vec<u8>>),
}

impl Job {
    pub(crate) fn new(chart: &dyn Chart, kind: ChartKind, request: RequestOwned) -> Self {
        let tables = request.tables.iter().map(|table| (table.columns.len(), table.rows)).collect();
        let talk = Talk::new(|line| {
            let desk = Desk::new(tables, line);
            chart.draw(request.clone(), desk)
        });
        Self {
            talk,
            check: JobCheck::new(&request),
            kind,
            kept: Kept::new(&request),
            request,
            input: None,
            is_whole: false,
            at: At::Start,
        }
    }

    pub(crate) fn is_over(&self) -> bool {
        self.check.is_over()
    }

    pub(crate) fn write(&mut self, block: BlockOwned) -> Result<AnswerOwned> {
        self.check.write(&block)?;
        if let Some(kept) = &mut self.kept {
            kept.take(&block);
        }
        self.input = Some(block);
        self.checked()
    }

    pub(crate) fn finish(&mut self) -> Result<AnswerOwned> {
        self.check.finish()?;
        self.is_whole = true;
        self.checked()
    }

    pub(crate) fn take(&mut self) -> Result<AnswerOwned> {
        self.check.take()?;
        self.checked()
    }

    /// The next answer. One that breaks the contract never leaves the module.
    fn checked(&mut self) -> Result<AnswerOwned> {
        let answer = self.go()?;
        self.check.answer(&answer).map_err(own_fault)?;
        Ok(answer)
    }

    /// Lets the work go on until it rests, waits for a block that is not there, or has something to send.
    fn go(&mut self) -> Result<AnswerOwned> {
        loop {
            match &mut self.at {
                At::Start => {}
                At::Resting => self.talk.answer(Reply::GoOn),
                At::Hungry => match self.input.take() {
                    Some(block) => self.talk.answer(Reply::Block(Some(block))),
                    None if self.is_whole => self.talk.answer(Reply::Block(None)),
                    None => return Ok(AnswerOwned { message: None, next: Next::Block }),
                },
                At::Over(sent) => {
                    // a work may be over before it has seen every row
                    self.input = None;
                    if !self.is_whole {
                        return Ok(AnswerOwned { message: None, next: Next::Block });
                    }
                    let sent = core::mem::replace(&mut **sent, crate::Sheet::default().overlay(Vec::new()));
                    self.at = At::Sending(self.messages(sent)?);
                    continue;
                }
                At::Sending(messages) => {
                    let message = messages.pop_front();
                    let next = if messages.is_empty() {
                        Next::Done
                    } else {
                        Next::Take { done: None }
                    };
                    return Ok(AnswerOwned { message, next });
                }
            }
            match self.talk.go() {
                Turn::Asked(Question::Next) => self.at = At::Hungry,
                Turn::Asked(Question::Rest(done)) => {
                    self.at = At::Resting;
                    return Ok(AnswerOwned { message: None, next: Next::Take { done } });
                }
                Turn::Done(sent) => self.at = At::Over(Box::new(sent?)),
                Turn::Stuck => return Err(failed("The module is faulty: its work waits for something that is not the app.")),
            }
        }
    }

    /// The messages of `sent`, once an app would take them.
    fn messages(&self, mut sent: Sent) -> Result<VecDeque<Vec<u8>>> {
        let fits = match self.kind {
            ChartKind::Overlay => matches!(sent.drawing.drawn, DrawnOwned::Overlay(_)),
            _ => matches!(sent.drawing.drawn, DrawnOwned::Chart(_)),
        };
        if !fits {
            return Err(failed("The module is faulty: it draws a chart for an overlay, or an overlay for a chart."));
        }
        sent.fit();
        let messages = sent.messages().map_err(|e| failed(format!("The drawing cannot be sent: {e:?}.")))?;
        let checked = self.request.offer(&Keys::places(&self.request), |offered| {
            let filler = filled(&messages, offered)?;
            self.kept.as_ref().map_or(Ok(()), |kept| filler.finish(kept).map(drop))
        });
        checked.map_err(|refused| not_taken(&refused))?;
        Ok(messages.into())
    }
}

/// What is answered where an app would refuse the drawing.
fn not_taken(refused: &Refused) -> eventfull_table_api::JobErrorOwned {
    if matches!(refused.why, Why::TooMany { .. }) {
        too_large(format!("The picture has more than an app takes: {refused}."))
    } else {
        failed(format!("The module is faulty: {refused}."))
    }
}

/// The numbers of the tables that came in, each found by its place as its key.
#[derive(Debug)]
struct Kept(Vec<Vec<Vec<f64>>>);

impl Kept {
    /// Room for the tables of `request`, unless they have more numbers than a drawing. Then the app finds what is wrong with
    /// a drawing that uses them.
    fn new(request: &RequestOwned) -> Option<Self> {
        let numbers = request.tables.iter().map(|table| table.rows.saturating_mul(table.columns.len() as u64));
        let is_small = numbers.fold(0, u64::saturating_add) <= VALUES_MAX;
        is_small.then(|| Self(request.tables.iter().map(|table| vec![Vec::new(); table.columns.len()]).collect()))
    }

    fn take(&mut self, block: &BlockOwned) {
        let table = self.0.get_mut(usize::from(block.table)).into_iter().flatten();
        for (column, cells) in table.zip(&block.columns) {
            column.extend_from_slice(cells.as_numbers().unwrap_or_default());
        }
    }
}

impl Tables for Kept {
    fn column(&self, table: u64, column: u16) -> Option<ValuesOwned> {
        let table = self.0.get(usize::try_from(table).ok()?)?;
        table.get(usize::from(column)).cloned().map(ValuesOwned::F64)
    }
}
