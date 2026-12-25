//! A module that breaks the contract, one way at a time. The host names what is wrong and drops the job.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use eventfull_module_api::GroupValueOwned;
use eventfull_step_api::{
    FindingsOwned, NextOwned, OutputColumnOwned, OutputOwned, PlanOwned, Relation, RequestOwned, Rows, StepModule, StepOwned,
};
use eventfull_table_api::{BLOCK_BYTES_MAX, BlockOwned, Breach, COLUMNS_MAX, ColumnAt, IDLE_STEPS_MAX, JobErrorOwned, JobId, Role, What};
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error};

use crate::baseline::Baseline;
use crate::host::{Curve, Stopped, block, numbers, run};
use crate::module::{Module, Work};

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
    /// It works for ever and gets no further.
    EndlessWork,
    /// It says it is done and rows are missing.
    ShortTable,
    /// It is done before the last block.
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

#[expect(clippy::unused_async_trait_impl, reason = "the contract is async; these calls answer at once")]
impl StepModule for Hostile {
    type Module<'a> = &'a Module;

    fn module(&self) -> &Module {
        &self.honest
    }

    async fn check(&self, _: &CallContext, _: RequestOwned) -> Answer<PlanOwned> {
        let columns = if self.how == How::TooManyColumns { COLUMNS_MAX + 1 } else { 1 };
        let column = |n| OutputColumnOwned {
            column: numbers(&format!("c{n}"), "", Role::Measured),
            relation: Relation::New,
        };
        let rows = if self.how == How::LargeBlock {
            Rows::Own { rows: None }
        } else {
            Rows::Of { table: 0 }
        };
        let table = OutputOwned {
            name: "Result".to_owned(),
            rows,
            columns: (0..columns).map(column).collect(),
            conditions: Vec::new(),
        };
        Ok(PlanOwned { tables: vec![table], notes: Vec::new() })
    }

    async fn begin(&self, _: &CallContext, _: RequestOwned) -> Answer<JobId> {
        if self.how == How::EndlessBegin {
            core::future::pending::<()>().await;
        }
        Ok(JobId(5))
    }

    async fn write(&self, _: &CallContext, _: JobId, _: BlockOwned) -> Answer<StepOwned> {
        let next = if self.how == How::EarlyEnd {
            NextOwned::Done(FindingsOwned::default())
        } else {
            NextOwned::Block
        };
        Ok(StepOwned { block: None, next })
    }

    async fn finish(&self, _: &CallContext, _: JobId) -> Answer<StepOwned> {
        let rows = match self.how {
            How::LongBlock => 11,
            How::LargeBlock => BLOCK_BYTES_MAX / 8 + 1,
            How::ShortTable => 9,
            _ => return Ok(StepOwned { block: None, next: NextOwned::Take { done: None } }),
        };
        Ok(StepOwned {
            block: Some(block(0, [vec![1.0; rows].as_slice()])),
            next: NextOwned::Done(FindingsOwned::default()),
        })
    }

    async fn take(&self, _: &CallContext, _: JobId) -> Answer<StepOwned> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        Ok(StepOwned { block: None, next: NextOwned::Take { done: None } })
    }

    async fn cancel(&self, _: &CallContext, _: JobId) -> Result<(), Error> {
        self.cancelled.store(true, Ordering::Relaxed);
        Ok(())
    }
}

/// How the host stops a module that breaks the contract in `how`, on a curve of 10 rows, and whether it dropped a job.
fn stopped(how: How) -> (Stopped, bool, u32) {
    let hostile = Hostile {
        how,
        honest: Module::new(),
        calls: AtomicU32::new(0),
        cancelled: AtomicBool::new(false),
    };
    let curve = Curve::new((0..10).map(f64::from).collect(), vec![0.0; 10]);
    let info = Baseline.info();
    let settings = info.settings.iter().map(|group| GroupValueOwned { group: group.clone(), value: vec![] }).collect();
    let stopped = run(&hostile, &info, &curve.request("baseline", settings), &curve).expect_err("the host stops it");
    (stopped, hostile.cancelled.into_inner(), hostile.calls.into_inner())
}

#[test]
fn too_many_columns_are_refused_before_anything_starts() {
    let (has, max) = (COLUMNS_MAX as u64 + 1, COLUMNS_MAX as u64);
    let too_many = Stopped::Broke(Breach::TooMany { what: What::Column, has, max });
    assert_eq!(stopped(How::TooManyColumns), (too_many, false, 0));
}

#[test]
fn a_block_longer_than_promised_ends_the_job() {
    let long = Stopped::Broke(Breach::TooMany { what: What::Row, has: 11, max: 10 });
    assert_eq!(stopped(How::LongBlock), (long, true, 0));
    let max = BLOCK_BYTES_MAX as u64;
    let large = Stopped::Broke(Breach::TooMany { what: What::Block, has: max + 8, max });
    assert_eq!(stopped(How::LargeBlock), (large, true, 0));
}

#[test]
fn an_endless_begin_ends_with_the_time_of_a_call() {
    assert_eq!(stopped(How::EndlessBegin), (Stopped::Overdue, false, 0));
}

#[test]
fn work_that_gets_no_further_ends() {
    // the answer of `finish` counts too
    assert_eq!(stopped(How::EndlessWork), (Stopped::Broke(Breach::Idle), true, IDLE_STEPS_MAX - 1));
}

#[test]
fn an_end_that_is_not_due_ends_the_job() {
    assert_eq!(stopped(How::ShortTable), (Stopped::Broke(Breach::Short { rows: 9, said: 10 }), true, 0));
    assert_eq!(stopped(How::EarlyEnd), (Stopped::Broke(Breach::OutOfTurn), true, 0));
}

#[test]
fn a_cancelled_job_is_gone() {
    let (module, cx) = (Module::new(), CallContext::local());
    let curve = Curve::new((0..10).map(f64::from).collect(), vec![0.0; 10]);
    let group = Baseline.group();
    let settings = GroupValueOwned { group: group.id, value: group.initial };
    let request = curve.request("baseline", vec![settings]);
    futures_lite::future::block_on(async {
        let job = StepModule::begin(&module, &cx, request).await.expect("begins");
        assert_eq!(module.running(), 1);
        StepModule::cancel(&module, &cx, job).await.expect("cancels");
        assert_eq!(module.running(), 0);
        let gone = StepModule::finish(&module, &cx, job).await.expect_err("gone");
        assert!(matches!(gone, CallError::Api(JobErrorOwned::NoJob)), "{gone:?}");
        StepModule::cancel(&module, &cx, job).await.expect("a job that is not there is no error");
    });
}

#[test]
fn a_column_out_of_the_request_is_none() {
    let curve = Curve::new(vec![1.0], vec![1.0]);
    let request = curve.request("baseline", Vec::new());
    assert!(request.column(ColumnAt { table: 0, column: 1 }).is_some());
    assert!(request.column(ColumnAt { table: 0, column: 2 }).is_none());
    assert!(request.column(ColumnAt { table: 1, column: 0 }).is_none());
}
