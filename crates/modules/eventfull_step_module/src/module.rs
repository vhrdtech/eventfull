//! Steps served as the contract.

use eventfull_module_api::{NeedsOwned, PermissionKindOwned, ShapeOwned};
use eventfull_module_kit::{About, Answer, Describes, Group, Jobs, Level, Result, answer, own_fault};
use eventfull_step_api::{CONTRACT, PlanOwned, RequestOwned, StepModule, StepOwned, StepsOwned};
use eventfull_table_api::{BlockOwned, JobErrorOwned, JobId, sentence};
use wire_weaver::CallContext;
use wire_weaver::call::Error;

use crate::Step;
use crate::job::Job;

/// The steps of a module, served as the contract.
///
/// An app calls it as it is. Every call answers at once, so the futures never wait: the work of a step runs inside the call.
pub struct Module {
    about: About,
    steps: Vec<Box<dyn Step>>,
    jobs: Jobs<Job>,
}

impl Module {
    /// A module without steps. `id` is unique, as a reverse domain: `org.example.steps`. `licence` is an SPDX expression.
    pub fn new(id: &str, label: &str, version: &str, licence: &str) -> Self {
        Self {
            about: About::new(id, label, version, licence),
            steps: Vec::new(),
            jobs: Jobs::default(),
        }
    }

    /// The module with `step`. Its id must be unique in the module.
    #[must_use]
    pub fn step(mut self, step: impl Step) -> Self {
        self.steps.push(Box::new(step));
        self
    }

    /// The module with a settings group. Each group a step names must be here.
    #[must_use]
    pub fn group<G: Group>(mut self) -> Self {
        self.about = self.about.group::<G>();
        self
    }

    /// The module with what it needs from the PC.
    #[must_use]
    pub fn needs(mut self, needs: NeedsOwned) -> Self {
        self.about = self.about.needs(needs);
        self
    }

    /// What the person granted of what it needs. Nothing before the host said it.
    pub fn granted(&self) -> &[PermissionKindOwned] {
        self.about.granted()
    }

    /// What its steps are.
    pub fn steps(&self) -> StepsOwned {
        StepsOwned { steps: self.steps.iter().map(|step| step.info()).collect() }
    }

    /// What the module says about itself, its steps and settings groups included.
    ///
    /// # Errors
    ///
    /// Steps or defaults that cannot be written as bytes, such as a list that is too long.
    pub fn shape(&self) -> core::result::Result<ShapeOwned, shrink_wrap::Error> {
        self.about.shape(&CONTRACT, &self.steps(), [], |_| None)
    }

    fn checked(&self, request: &RequestOwned) -> Result<(&dyn Step, PlanOwned)> {
        let mut steps = self.steps.iter().map(|step| (step.as_ref(), step.info()));
        let (step, info) = steps.find(|(_, info)| info.id == request.step).ok_or(JobErrorOwned::NoEntry)?;
        request.check(&info)?;
        let mut plan = step.check(request)?;
        plan.notes.iter_mut().for_each(|note| note.text = sentence(&note.text));
        plan.check(request).map_err(own_fault)?;
        Ok((step, plan))
    }
}

impl Describes for Module {
    fn about(&self) -> &About {
        &self.about
    }

    fn shape(&self) -> core::result::Result<ShapeOwned, shrink_wrap::Error> {
        self.shape()
    }
}

#[expect(clippy::unused_async_trait_impl, reason = "the contract is async; these calls answer at once")]
impl StepModule for Module {
    type Module<'a> = Level<'a, Self>;

    fn module(&self) -> Level<'_, Self> {
        Level(self)
    }

    async fn check(&self, _: &CallContext, request: RequestOwned) -> Answer<PlanOwned> {
        answer(self.checked(&request).map(|(_, plan)| plan))
    }

    async fn begin(&self, _: &CallContext, request: RequestOwned) -> Answer<JobId> {
        self.jobs.begin(|| {
            let (step, plan) = self.checked(&request)?;
            Job::new(step, request, plan)
        })
    }

    async fn write(&self, _: &CallContext, job: JobId, block: BlockOwned) -> Answer<StepOwned> {
        self.jobs.go_on(job, |job| job.write(block), Job::is_over)
    }

    async fn finish(&self, _: &CallContext, job: JobId) -> Answer<StepOwned> {
        self.jobs.go_on(job, Job::finish, Job::is_over)
    }

    async fn take(&self, _: &CallContext, job: JobId) -> Answer<StepOwned> {
        self.jobs.go_on(job, Job::take, Job::is_over)
    }

    async fn cancel(&self, _: &CallContext, job: JobId) -> core::result::Result<(), Error> {
        self.jobs.cancel(job.0);
        Ok(())
    }
}
