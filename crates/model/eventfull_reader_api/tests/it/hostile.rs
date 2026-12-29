//! A module that breaks the contract, one way at a time. The host names what is wrong and drops the job.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use eventfull_feed_api::NoFeed;
use eventfull_reader_api::{
    ASK_BYTES_MAX, ASKED_FREE_MAX, Ask, FileHeadOwned, FoundOwned, GuessOwned, NextOwned, PASSES_MAX, PartOwned, PartShapeOwned,
    ReadBreach, ReaderModule, RecognisedOwned, RequestOwned, RestOwned, StepOwned, Sure, WantedOwned,
};
use eventfull_table_api::{
    BLOCK_BYTES_MAX, BlockOwned, Breach, COLUMNS_MAX, CellsOwned, ColumnOwned, IDLE_STEPS_MAX, JobErrorOwned, JobId, KindOwned, Role,
    Stored, What,
};
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error};

use crate::host::{Read, Stopped, read, recognise};
use crate::module::Module;

/// How it breaks the contract.
#[derive(Debug, Clone, Copy, PartialEq)]
enum How {
    TooManyColumns,
    /// More rows than the table has.
    LongBlock,
    /// More bytes than a block holds.
    LargeBlock,
    /// `begin` never answers.
    EndlessBegin,
    /// It reads the start of the file over and over.
    EndlessReading,
    /// It works for ever and gets no further.
    EndlessWork,
    /// It asks past the end of the file.
    PastTheEnd,
    /// It gives rows before the host chose.
    EarlyRows,
    /// It is done before it said what the file holds.
    EarlyEnd,
}

struct Hostile {
    how: How,
    /// The module whose shape it shows.
    honest: Module,
    calls: AtomicU32,
    cancelled: AtomicBool,
}

type Answer<T> = Result<T, CallError<JobErrorOwned>>;

const FILE: [u8; 100] = [0; 100];

fn rows(rows: usize) -> BlockOwned {
    BlockOwned { table: 0, columns: vec![CellsOwned::numbers(vec![1.0; rows])] }
}

impl Hostile {
    /// What it answers to `take` and `give`.
    fn answer(&self) -> StepOwned {
        self.calls.fetch_add(1, Ordering::Relaxed);
        let next = match self.how {
            How::EndlessReading => NextOwned::Give(Ask { at: 0, len: 1 }),
            How::EndlessWork => NextOwned::Take { done: None },
            How::PastTheEnd => NextOwned::Give(Ask { at: 90, len: 11 }),
            How::EarlyEnd => NextOwned::Done(RestOwned::default()),
            _ => NextOwned::Choose(self.found()),
        };
        StepOwned { block: (self.how == How::EarlyRows).then(|| rows(1)), next }
    }

    fn found(&self) -> FoundOwned {
        let columns = if self.how == How::TooManyColumns { COLUMNS_MAX + 1 } else { 1 };
        let column = |n| ColumnOwned {
            name: format!("c{n}"),
            unit: String::new(),
            role: Role::Measured,
            kind: KindOwned::Number { stored: Stored::F64 },
        };
        let known = (self.how == How::LongBlock).then_some(10);
        let shape = PartShapeOwned::Table { columns: (0..columns).map(column).collect(), rows: known };
        let part = PartOwned { name: "Curve".to_owned(), conditions: Vec::new(), shape };
        FoundOwned { parts: vec![part], ..FoundOwned::default() }
    }
}

#[expect(clippy::unused_async_trait_impl, reason = "the contract is async; these calls answer at once")]
impl ReaderModule for Hostile {
    type Module<'a> = &'a Module;
    type Feed<'a> = NoFeed;

    fn module(&self) -> &Module {
        &self.honest
    }

    fn feed(&self) -> NoFeed {
        NoFeed::default()
    }

    async fn recognise(&self, _: &CallContext, _: FileHeadOwned) -> Answer<RecognisedOwned> {
        let guess = GuessOwned { reader: 0, sure: Sure::Sure, reason: "It is mine.".to_owned() };
        Ok(RecognisedOwned { guesses: vec![guess; 2] })
    }

    async fn begin(&self, _: &CallContext, _: RequestOwned) -> Answer<JobId> {
        if self.how == How::EndlessBegin {
            core::future::pending::<()>().await;
        }
        Ok(JobId(5))
    }

    async fn take(&self, _: &CallContext, _: JobId) -> Answer<StepOwned> {
        Ok(self.answer())
    }

    async fn give(&self, _: &CallContext, _: JobId, _: Vec<u8>) -> Answer<StepOwned> {
        Ok(self.answer())
    }

    async fn read(&self, _: &CallContext, _: JobId, _: WantedOwned) -> Answer<StepOwned> {
        let len = if self.how == How::LargeBlock { BLOCK_BYTES_MAX / 8 + 1 } else { 11 };
        Ok(StepOwned {
            block: Some(rows(len)),
            next: NextOwned::Done(RestOwned::default()),
        })
    }

    async fn cancel(&self, _: &CallContext, _: JobId) -> Result<(), Error> {
        self.cancelled.store(true, Ordering::Relaxed);
        Ok(())
    }
}

fn hostile(how: How) -> Hostile {
    Hostile {
        how,
        honest: Module::default(),
        calls: AtomicU32::new(0),
        cancelled: AtomicBool::new(false),
    }
}

/// How the host stops a module that breaks the contract in `how`, whether it dropped a job, and how often it asked.
fn stopped(how: How) -> (Stopped, bool, u32) {
    let module = hostile(how);
    let stopped: Result<Read, _> = read(&module, &FILE, |_| vec![0]);
    let stopped = stopped.expect_err("the host stops it");
    (stopped, module.cancelled.into_inner(), module.calls.into_inner())
}

fn table(breach: Breach) -> Stopped {
    Stopped::Broke(ReadBreach::Table(breach))
}

#[test]
fn too_many_columns_are_refused_before_anything_is_read() {
    let (has, max) = (COLUMNS_MAX as u64 + 1, COLUMNS_MAX as u64);
    assert_eq!(stopped(How::TooManyColumns), (table(Breach::TooMany { what: What::Column, has, max }), true, 1));
}

#[test]
fn a_block_longer_than_promised_ends_the_job() {
    let long = table(Breach::TooMany { what: What::Row, has: 11, max: 10 });
    assert_eq!(stopped(How::LongBlock), (long, true, 1));
    let max = BLOCK_BYTES_MAX as u64;
    let large = table(Breach::TooMany { what: What::Block, has: max + 8, max });
    assert_eq!(stopped(How::LargeBlock), (large, true, 1));
}

#[test]
fn an_endless_begin_ends_with_the_time_of_a_call() {
    assert_eq!(stopped(How::EndlessBegin), (Stopped::Overdue, false, 0));
}

#[test]
fn a_file_is_not_read_over_and_over() {
    let max = 100 * PASSES_MAX + ASKED_FREE_MAX;
    // each question counts for 4 KiB at least
    let asks = u32::try_from(max / 4096 + 1).expect("few");
    assert_eq!(stopped(How::EndlessReading), (Stopped::Broke(ReadBreach::AskedTooMuch { max }), true, asks));
}

#[test]
fn work_that_gets_no_further_ends() {
    assert_eq!(stopped(How::EndlessWork), (table(Breach::Idle), true, IDLE_STEPS_MAX));
}

#[test]
fn what_is_not_due_ends_the_job() {
    let past = ReadBreach::Ask { ask: Ask { at: 90, len: 11 }, size: 100 };
    assert_eq!(stopped(How::PastTheEnd), (Stopped::Broke(past), true, 1));
    assert_eq!(stopped(How::EarlyRows), (table(Breach::OutOfTurn), true, 1));
    assert_eq!(stopped(How::EarlyEnd), (table(Breach::OutOfTurn), true, 1));
}

#[test]
fn a_reader_guesses_once() {
    let module = hostile(How::EarlyEnd);
    // one reader, two guesses
    let twice = Breach::TooMany { what: What::Guess, has: 2, max: 1 };
    assert_eq!(recognise(&module, &FILE), Err(table(twice)));
}

#[test]
fn the_largest_question_is_bounded() {
    let mut check = eventfull_reader_api::JobCheck::new(u64::MAX);
    check.take().expect("due");
    let ask = Ask { at: 0, len: ASK_BYTES_MAX + 1 };
    let step = StepOwned { block: None, next: NextOwned::Give(ask) };
    assert_eq!(check.step(&step), Err(ReadBreach::Ask { ask, size: u64::MAX }));
}
