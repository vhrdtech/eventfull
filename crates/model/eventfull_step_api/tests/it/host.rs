//! A host that trusts no module: it checks every answer, bounds every call and drops what goes wrong.

use core::pin::pin;
use core::task::{Context, Poll, Waker};
use core::time::Duration;

use eventfull_step_api::{
    CONTRACT, FindingsOwned, InputColumnOwned, InputOwned, JobCheck, NextOwned, PlanOwned, RequestOwned, StepInfoOwned, StepModuleDyn,
    StepOwned,
};
use eventfull_table_api::{BlockOwned, Breach, CellsOwned, ColumnOwned, ConditionOwned, JobErrorOwned, JobId, KindOwned, Role, Stored};
use shrink_wrap::prelude::*;
use wire_weaver::CallContext;
use wire_weaver::call::CallError;

/// What a step made of a table.
#[derive(Debug, Clone, PartialEq)]
pub struct Made {
    pub plan: PlanOwned,
    /// The numbers of each column of each table.
    pub tables: Vec<Vec<Vec<f64>>>,
    pub findings: FindingsOwned,
}

/// Why a host stopped.
#[derive(Debug, Clone, PartialEq)]
pub enum Stopped {
    /// The module refuses.
    Refused(JobErrorOwned),
    /// The module broke the contract.
    Broke(Breach),
    /// A call did not answer in the contract's time.
    Overdue,
}

impl From<Breach> for Stopped {
    fn from(breach: Breach) -> Self {
        Self::Broke(breach)
    }
}

/// A column of numbers.
pub fn numbers(name: &str, unit: &str, role: Role) -> ColumnOwned {
    ColumnOwned {
        name: name.to_owned(),
        unit: unit.to_owned(),
        role,
        kind: KindOwned::Number { stored: Stored::F64 },
    }
}

/// A curve as the only table of a request: counts over a shift, in blocks of `rows`.
#[derive(Debug, Clone)]
pub struct Curve {
    pub across: Vec<f64>,
    pub counts: Vec<f64>,
    pub conditions: Vec<ConditionOwned>,
    pub rows: usize,
}

impl Curve {
    pub fn new(across: Vec<f64>, counts: Vec<f64>) -> Self {
        Self { across, counts, conditions: Vec::new(), rows: 100 }
    }

    pub fn request(&self, step: &str, settings: Vec<eventfull_module_api::GroupValueOwned>) -> RequestOwned {
        let column = |need, column| InputColumnOwned { need, column };
        RequestOwned {
            step: step.to_owned(),
            tables: vec![InputOwned {
                input: 0,
                name: "Sample 7".to_owned(),
                columns: vec![
                    column(0, numbers("shift", "1/cm", Role::Independent)),
                    column(1, numbers("counts", "", Role::Measured)),
                ],
                conditions: self.conditions.clone(),
                rows: self.across.len() as u64,
            }],
            settings,
        }
    }

    fn blocks(&self) -> impl Iterator<Item = BlockOwned> {
        let pieces = self.across.chunks(self.rows).zip(self.counts.chunks(self.rows));
        pieces.map(|(across, counts)| block(0, [across, counts]))
    }
}

/// A block of numbers.
pub fn block<'a>(table: u16, columns: impl IntoIterator<Item = &'a [f64]>) -> BlockOwned {
    BlockOwned {
        table,
        columns: columns.into_iter().map(|column| CellsOwned::numbers(column.to_vec())).collect(),
    }
}

/// `value` as it is on the other side of the wire.
fn sent<T: SerializeShrinkWrapOwned + DeserializeShrinkWrapOwned>(value: &T) -> T {
    let bytes = value.to_ww_bytes_owned().expect("encodes");
    assert!(bytes.len() <= CONTRACT.message_max(), "a message of {} bytes", bytes.len());
    T::from_ww_bytes_owned(&bytes).expect("decodes")
}

/// The answer of a call. Each time it is not there yet, a second passes on the host's clock.
fn answer<T>(call: impl Future<Output = Result<T, CallError<JobErrorOwned>>>) -> Result<T, Stopped> {
    let (mut call, mut waited) = (pin!(call), Duration::ZERO);
    while waited < CONTRACT.answer_max {
        match call.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(Ok(answer)) => return Ok(answer),
            Poll::Ready(Err(CallError::Api(e))) => return Err(Stopped::Refused(sent(&e))),
            Poll::Ready(Err(e)) => panic!("not an answer of the contract: {e:?}"),
            Poll::Pending => waited += Duration::from_secs(1),
        }
    }
    Err(Stopped::Overdue)
}

/// Runs a step of `module` on `curve`. A job that was begun is over afterwards, whatever happens.
pub fn run(module: &dyn StepModuleDyn, info: &StepInfoOwned, request: &RequestOwned, curve: &Curve) -> Result<Made, Stopped> {
    let cx = CallContext::local();
    let request = sent(request);
    request.check(info)?;
    let plan = sent(&answer(module.check(&cx, request.clone()))?);
    plan.check(&request)?;
    let job = answer(module.begin(&cx, request.clone()))?;
    let made = rows(module, &cx, job, JobCheck::new(request, plan.clone())?, curve, plan);
    if made.is_err() {
        futures_lite::future::block_on(module.cancel(&cx, job)).expect("cancel is always taken");
    }
    made
}

fn rows(
    module: &dyn StepModuleDyn,
    cx: &CallContext,
    job: JobId,
    mut check: JobCheck,
    curve: &Curve,
    plan: PlanOwned,
) -> Result<Made, Stopped> {
    let mut tables: Vec<Vec<Vec<f64>>> = plan.tables.iter().map(|table| vec![Vec::new(); table.columns.len()]).collect();
    let mut blocks = curve.blocks();
    let mut next = NextOwned::Block;
    loop {
        let call = match next {
            NextOwned::Block => match blocks.next() {
                Some(block) => {
                    check.write(&block)?;
                    module.write(cx, job, sent(&block))
                }
                None => {
                    check.finish()?;
                    module.finish(cx, job)
                }
            },
            NextOwned::Take { .. } => {
                check.take()?;
                module.take(cx, job)
            }
            NextOwned::Done(findings) => return Ok(Made { plan, tables, findings }),
            NextOwned::Unknown(_) => unreachable!("the check refuses it"),
        };
        let step: StepOwned = sent(&answer(call)?);
        check.step(&step)?;
        if let Some(block) = step.block {
            for (column, cells) in tables[usize::from(block.table)].iter_mut().zip(&block.columns) {
                column.extend_from_slice(cells.as_numbers().expect("both steps give floats"));
            }
        }
        next = step.next;
    }
}
