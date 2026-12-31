//! Charts served as the contract.

use eventfull_chart_api::{AnswerOwned, CONTRACT, ChartModule, ChartsOwned, RequestOwned};
use eventfull_module_api::{EntryOwned, NeedsOwned, PermissionKindOwned, ShapeOwned};
use eventfull_module_kit::{About, Answer, Describes, Group, Jobs, Level, Result};
use eventfull_table_api::{BlockOwned, JobErrorOwned, JobId};
use wire_weaver::CallContext;
use wire_weaver::call::Error;

use crate::Chart;
use crate::job::Job;

/// The charts of a module, served as the contract.
///
/// An app calls it as it is. Every call answers at once, so the futures never wait: the work of a chart runs inside the call.
pub struct Module {
    about: About,
    charts: Vec<Box<dyn Chart>>,
    jobs: Jobs<Job>,
}

impl Module {
    /// A module without charts. `id` is unique, as a reverse domain: `org.example.charts`. `licence` is an SPDX expression.
    pub fn new(id: &str, label: &str, version: &str, licence: &str) -> Self {
        Self {
            about: About::new(id, label, version, licence),
            charts: Vec::new(),
            jobs: Jobs::default(),
        }
    }

    /// The module with `chart`. Its id must be unique in the module.
    #[must_use]
    pub fn chart(mut self, chart: impl Chart) -> Self {
        self.charts.push(Box::new(chart));
        self
    }

    /// The module with a settings group. Each group a chart names must be here.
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

    /// The module with `entry` in the menus of the app. Its id must be unique in the module.
    #[must_use]
    pub fn entry(mut self, entry: EntryOwned) -> Self {
        self.about = self.about.entry(entry);
        self
    }

    /// What the person granted of what it needs. Nothing before the host said it.
    pub fn granted(&self) -> &[PermissionKindOwned] {
        self.about.granted()
    }

    /// What its charts are.
    pub fn charts(&self) -> ChartsOwned {
        ChartsOwned { charts: self.charts.iter().map(|chart| chart.info()).collect() }
    }

    /// What the module says about itself, its charts and settings groups included.
    ///
    /// # Errors
    ///
    /// Charts or defaults that cannot be written as bytes, such as a list that is too long.
    pub fn shape(&self) -> core::result::Result<ShapeOwned, shrink_wrap::Error> {
        self.about.shape(&CONTRACT, &self.charts(), [], |_| None)
    }

    fn job(&self, request: RequestOwned) -> Result<Job> {
        let mut charts = self.charts.iter().map(|chart| (chart, chart.info()));
        let (chart, info) = charts.find(|(_, info)| info.id == request.chart).ok_or(JobErrorOwned::NoEntry)?;
        request.check(&info)?;
        Ok(Job::new(chart.as_ref(), info.kind, request))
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
impl ChartModule for Module {
    type Module<'a> = Level<'a, Self>;

    fn module(&self) -> Level<'_, Self> {
        Level(self)
    }

    async fn begin(&self, _: &CallContext, request: RequestOwned) -> Answer<JobId> {
        self.jobs.begin(|| self.job(request))
    }

    async fn write(&self, _: &CallContext, job: JobId, block: BlockOwned) -> Answer<AnswerOwned> {
        self.jobs.go_on(job, |job| job.write(block), Job::is_over)
    }

    async fn finish(&self, _: &CallContext, job: JobId) -> Answer<AnswerOwned> {
        self.jobs.go_on(job, Job::finish, Job::is_over)
    }

    async fn take(&self, _: &CallContext, job: JobId) -> Answer<AnswerOwned> {
        self.jobs.go_on(job, Job::take, Job::is_over)
    }

    async fn cancel(&self, _: &CallContext, job: JobId) -> core::result::Result<(), Error> {
        self.jobs.cancel(job.0);
        Ok(())
    }
}
