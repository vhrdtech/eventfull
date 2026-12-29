//! Modules without the kit whose answers break the contract: what a host has to catch by itself.

use std::sync::Mutex;

use eventfull_reader_module::api as read;
use eventfull_reader_module::api::ReaderModule;
use eventfull_step_module::api as step;
use eventfull_step_module::api::StepModule;
use eventfull_step_module::tables::{BlockOwned, JobErrorOwned, JobId};
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error};

/// How an answer is made wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lie {
    /// Its rows are of another table.
    OtherTable,
    /// It is done before its rows are given.
    DoneEarly,
    /// It works for ever and gives nothing.
    NeverDone,
    /// What it plans or asks for is not there: rows of no table, bytes past the end of the file.
    NotThere,
}

type Answer<T> = Result<T, CallError<JobErrorOwned>>;

/// The jobs a host cancelled.
#[derive(Debug, Default)]
struct Cancelled(Mutex<Vec<JobId>>);

impl Cancelled {
    fn add(&self, job: JobId) {
        self.0.lock().expect("no test panics here").push(job);
    }

    fn count(&self) -> usize {
        self.0.lock().expect("no test panics here").len()
    }
}

/// The honest steps, one kind of answer made wrong.
pub struct LyingSteps {
    honest: eventfull_step_module::Module,
    lie: Lie,
    cancelled: Cancelled,
}

impl LyingSteps {
    /// Those that lie by `lie`.
    pub fn new(lie: Lie) -> Self {
        Self { honest: crate::steps(), lie, cancelled: Cancelled::default() }
    }

    /// How many jobs the host cancelled.
    pub fn cancelled(&self) -> usize {
        self.cancelled.count()
    }

    fn lie(&self, answer: step::StepOwned) -> step::StepOwned {
        let step::StepOwned { block, next } = answer;
        match self.lie {
            Lie::OtherTable => step::StepOwned {
                block: block.map(|block| BlockOwned { table: block.table + 1, ..block }),
                next,
            },
            Lie::DoneEarly => step::StepOwned {
                block: None,
                next: step::NextOwned::Done(step::FindingsOwned::default()),
            },
            Lie::NeverDone => step::StepOwned { block: None, next: step::NextOwned::Take { done: None } },
            Lie::NotThere => step::StepOwned { block, next },
        }
    }
}

impl StepModule for LyingSteps {
    type Module<'a> = <eventfull_step_module::Module as StepModule>::Module<'a>;

    fn module(&self) -> Self::Module<'_> {
        self.honest.module()
    }

    async fn check(&self, cx: &CallContext, request: step::RequestOwned) -> Answer<step::PlanOwned> {
        let mut plan = StepModule::check(&self.honest, cx, request).await?;
        if self.lie == Lie::NotThere {
            plan.tables.iter_mut().for_each(|table| table.rows = step::Rows::Of { table: 7 });
        }
        Ok(plan)
    }

    async fn begin(&self, cx: &CallContext, request: step::RequestOwned) -> Answer<JobId> {
        StepModule::begin(&self.honest, cx, request).await
    }

    async fn write(&self, cx: &CallContext, job: JobId, block: BlockOwned) -> Answer<step::StepOwned> {
        Ok(self.lie(StepModule::write(&self.honest, cx, job, block).await?))
    }

    async fn finish(&self, cx: &CallContext, job: JobId) -> Answer<step::StepOwned> {
        Ok(self.lie(StepModule::finish(&self.honest, cx, job).await?))
    }

    async fn take(&self, cx: &CallContext, job: JobId) -> Answer<step::StepOwned> {
        // a lie of a job that never ends needs no job
        if self.lie == Lie::NeverDone {
            return Ok(step::StepOwned { block: None, next: step::NextOwned::Take { done: None } });
        }
        Ok(self.lie(StepModule::take(&self.honest, cx, job).await?))
    }

    async fn cancel(&self, cx: &CallContext, job: JobId) -> Result<(), Error> {
        self.cancelled.add(job);
        StepModule::cancel(&self.honest, cx, job).await
    }
}

/// The honest readers, one kind of answer made wrong.
pub struct LyingReaders {
    honest: eventfull_reader_module::Module,
    lie: Lie,
    cancelled: Cancelled,
}

impl LyingReaders {
    /// Those that lie by `lie`.
    pub fn new(lie: Lie) -> Self {
        Self { honest: crate::readers(), lie, cancelled: Cancelled::default() }
    }

    /// How many jobs the host cancelled.
    pub fn cancelled(&self) -> usize {
        self.cancelled.count()
    }

    fn lie(&self, answer: read::StepOwned) -> read::StepOwned {
        let read::StepOwned { block, next } = answer;
        match self.lie {
            Lie::OtherTable => read::StepOwned {
                block: block.map(|block| BlockOwned { table: block.table + 1, ..block }),
                next,
            },
            Lie::DoneEarly => read::StepOwned {
                block: None,
                next: read::NextOwned::Done(read::RestOwned::default()),
            },
            Lie::NeverDone => read::StepOwned { block: None, next: read::NextOwned::Take { done: None } },
            Lie::NotThere => read::StepOwned {
                block: None,
                next: read::NextOwned::Give(read::Ask { at: u64::MAX, len: 1 }),
            },
        }
    }
}

impl ReaderModule for LyingReaders {
    type Module<'a> = <eventfull_reader_module::Module as ReaderModule>::Module<'a>;
    type Feed<'a> = <eventfull_reader_module::Module as ReaderModule>::Feed<'a>;

    fn module(&self) -> Self::Module<'_> {
        self.honest.module()
    }

    fn feed(&self) -> Self::Feed<'_> {
        self.honest.feed()
    }

    async fn recognise(&self, cx: &CallContext, head: read::FileHeadOwned) -> Answer<read::RecognisedOwned> {
        let mut recognised = ReaderModule::recognise(&self.honest, cx, head).await?;
        if self.lie == Lie::NotThere {
            recognised.guesses.iter_mut().for_each(|guess| guess.reader = 9);
        }
        Ok(recognised)
    }

    async fn begin(&self, cx: &CallContext, request: read::RequestOwned) -> Answer<JobId> {
        ReaderModule::begin(&self.honest, cx, request).await
    }

    async fn take(&self, cx: &CallContext, job: JobId) -> Answer<read::StepOwned> {
        // a lie of a job that never ends needs no job
        if self.lie == Lie::NeverDone {
            return Ok(read::StepOwned { block: None, next: read::NextOwned::Take { done: None } });
        }
        Ok(self.lie(ReaderModule::take(&self.honest, cx, job).await?))
    }

    async fn give(&self, cx: &CallContext, job: JobId, bytes: Vec<u8>) -> Answer<read::StepOwned> {
        Ok(self.lie(ReaderModule::give(&self.honest, cx, job, bytes).await?))
    }

    async fn read(&self, cx: &CallContext, job: JobId, wanted: read::WantedOwned) -> Answer<read::StepOwned> {
        Ok(self.lie(ReaderModule::read(&self.honest, cx, job, wanted).await?))
    }

    async fn cancel(&self, cx: &CallContext, job: JobId) -> Result<(), Error> {
        self.cancelled.add(job);
        ReaderModule::cancel(&self.honest, cx, job).await
    }
}
