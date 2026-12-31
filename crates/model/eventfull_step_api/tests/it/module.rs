//! Steps served as the contract, as a module's kit does it.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Mutex, MutexGuard};

use eventfull_module_api::{
    GrantedOwned, GroupValueOwned, Module as ModuleLevel, NeedsOwned, ReportOwned, ServedOwned, SettingsGroupOwned, ShapeOwned,
};
use eventfull_step_api::{
    CONTRACT, FindingsOwned, JobCheck, NextOwned, PlanOwned, RequestOwned, StepInfoOwned, StepModule, StepOwned, StepsOwned, VERSION,
};
use eventfull_table_api::{BlockOwned, JobErrorOwned, JobId};
use exact_units::Ppm;
use shrink_wrap::prelude::*;
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error, ItemStream};
use ww_version::{FullVersionOwned, VersionOwned};

use crate::{bands, baseline};

/// One step: its rows are kept until all are there.
pub trait Work: Send + Sync {
    fn info(&self) -> StepInfoOwned;
    fn group(&self) -> SettingsGroupOwned;
    fn plan(&self, request: &RequestOwned) -> Result<PlanOwned, JobErrorOwned>;
    /// The blocks and findings for the columns of the first table.
    fn run(&self, request: &RequestOwned, columns: &[Vec<f64>]) -> Result<(Vec<BlockOwned>, FindingsOwned), JobErrorOwned>;
}

/// The value of the settings group `id` in `request`.
pub fn settings<T: DeserializeShrinkWrapOwned>(request: &RequestOwned, id: &str) -> Result<T, JobErrorOwned> {
    let given = request.settings.iter().find(|given| given.group == id);
    let value = given.ok_or_else(|| wrong(id, "", "The settings were not sent."))?;
    T::from_ww_bytes_owned(&value.value).map_err(|e| wrong(id, "", &format!("The settings cannot be read: {e:?}.")))
}

/// What is wrong with a setting.
pub fn wrong(group: &str, field: &str, reason: &str) -> JobErrorOwned {
    JobErrorOwned::Setting {
        group: group.to_owned(),
        field: field.to_owned(),
        reason: reason.to_owned(),
    }
}

/// A value of the settings group `id`.
pub fn value(id: &str, settings: &impl SerializeShrinkWrapOwned) -> GroupValueOwned {
    GroupValueOwned {
        group: id.to_owned(),
        value: settings.to_ww_bytes_owned().expect("encodes"),
    }
}

/// A module with both steps.
pub struct Module {
    works: Vec<Box<dyn Work>>,
    jobs: Mutex<BTreeMap<u32, Job>>,
}

struct Job {
    work: usize,
    request: RequestOwned,
    check: JobCheck,
    columns: Vec<Vec<f64>>,
    blocks: VecDeque<BlockOwned>,
    /// How many blocks there were.
    all: usize,
    findings: FindingsOwned,
}

impl Module {
    pub fn new() -> Self {
        Self {
            works: vec![Box::new(baseline::Baseline), Box::new(bands::Bands)],
            jobs: Mutex::default(),
        }
    }

    fn jobs(&self) -> MutexGuard<'_, BTreeMap<u32, Job>> {
        self.jobs.lock().expect("no test panics with it")
    }

    pub fn running(&self) -> usize {
        self.jobs().len()
    }

    fn planned(&self, request: &RequestOwned) -> Result<(usize, PlanOwned), JobErrorOwned> {
        let at = self.works.iter().position(|work| work.info().id == request.step).ok_or(JobErrorOwned::NoEntry)?;
        request.check(&self.works[at].info())?;
        Ok((at, self.works[at].plan(request)?))
    }

    /// Lets a job go on. Its end or an error takes it off the list.
    fn step(&self, job: JobId, act: impl FnOnce(&mut Job, &dyn Work) -> Result<StepOwned, JobErrorOwned>) -> Answer<StepOwned> {
        let mut jobs = self.jobs();
        let running = jobs.get_mut(&job.0).ok_or(CallError::Api(JobErrorOwned::NoJob))?;
        let work = self.works[running.work].as_ref();
        let step = act(running, work).and_then(|step| {
            running.check.step(&step)?;
            Ok(step)
        });
        if step.is_err() || running.check.is_over() {
            jobs.remove(&job.0);
        }
        step.map_err(CallError::Api)
    }
}

impl Job {
    /// The next block, and the findings with the last one.
    fn give(&mut self) -> StepOwned {
        let block = self.blocks.pop_front();
        let next = if self.blocks.is_empty() {
            NextOwned::Done(core::mem::take(&mut self.findings))
        } else {
            let given = self.all - self.blocks.len();
            NextOwned::Take { done: Some(Ppm::new((given * 1_000_000 / self.all) as u32)) }
        };
        StepOwned { block, next }
    }
}

type Answer<T> = Result<T, CallError<JobErrorOwned>>;

#[expect(clippy::unused_async_trait_impl, reason = "the contract is async; these calls answer at once")]
impl StepModule for Module {
    type Module<'a> = &'a Self;

    fn module(&self) -> &Self {
        self
    }

    async fn check(&self, _: &CallContext, request: RequestOwned) -> Answer<PlanOwned> {
        self.planned(&request).map(|(_, plan)| plan).map_err(CallError::Api)
    }

    async fn begin(&self, _: &CallContext, request: RequestOwned) -> Answer<JobId> {
        let begun = self.planned(&request).and_then(|(work, plan)| {
            let check = JobCheck::new(request.clone(), plan)?;
            let columns = request.tables[0].columns.iter().map(|_| Vec::new()).collect();
            let findings = FindingsOwned::default();
            Ok(Job {
                work,
                request,
                check,
                columns,
                blocks: VecDeque::new(),
                all: 0,
                findings,
            })
        });
        let mut jobs = self.jobs();
        let id = jobs.last_key_value().map_or(0, |(id, _)| id + 1);
        jobs.insert(id, begun.map_err(CallError::Api)?);
        Ok(JobId(id))
    }

    async fn write(&self, _: &CallContext, job: JobId, block: BlockOwned) -> Answer<StepOwned> {
        self.step(job, |job, _| {
            job.check.write(&block)?;
            for (column, cells) in job.columns.iter_mut().zip(&block.columns) {
                column.extend_from_slice(cells.as_numbers().expect("the check lets only numbers through"));
            }
            Ok(StepOwned { block: None, next: NextOwned::Block })
        })
    }

    async fn finish(&self, _: &CallContext, job: JobId) -> Answer<StepOwned> {
        self.step(job, |job, work| {
            job.check.finish()?;
            let (blocks, findings) = work.run(&job.request, &job.columns)?;
            (job.all, job.blocks, job.findings) = (blocks.len(), blocks.into(), findings);
            Ok(job.give())
        })
    }

    async fn take(&self, _: &CallContext, job: JobId) -> Answer<StepOwned> {
        self.step(job, |job, _| {
            job.check.take()?;
            Ok(job.give())
        })
    }

    async fn cancel(&self, _: &CallContext, job: JobId) -> Result<(), Error> {
        self.jobs().remove(&job.0);
        Ok(())
    }
}

#[expect(clippy::unused_async_trait_impl, reason = "the contract is async; these calls answer at once")]
impl ModuleLevel for Module {
    async fn shape(&self, _: &CallContext) -> Result<ShapeOwned, Error> {
        let steps = StepsOwned { steps: self.works.iter().map(|work| work.info()).collect() };
        Ok(shape(&steps, self.works.iter().map(|work| work.group()).collect()))
    }

    async fn granted(&self, _: &CallContext, _: GrantedOwned) -> Result<(), Error> {
        Ok(())
    }

    async fn progress(&self, _: &CallContext) -> Result<ItemStream<ReportOwned>, Error> {
        Ok(Box::pin(futures_lite::stream::pending()))
    }

    async fn settled(&self, _: &CallContext) -> Result<(), Error> {
        Ok(())
    }
}

/// The shape of a module with `steps`.
pub fn shape(steps: &StepsOwned, groups: Vec<SettingsGroupOwned>) -> ShapeOwned {
    ShapeOwned {
        module: "org.example.steps".to_owned(),
        label: "Steps".to_owned(),
        version: "1.2.0".to_owned(),
        licence: "MIT".to_owned(),
        serves: vec![ServedOwned {
            contract: FullVersionOwned {
                crate_id: CONTRACT.id.to_owned(),
                version: VersionOwned::new(0, 1, 0),
            },
            wire: VERSION,
            about: steps.to_ww_bytes_owned().expect("encodes"),
        }],
        groups,
        needs: NeedsOwned::default(),
        entries: vec![],
    }
}
