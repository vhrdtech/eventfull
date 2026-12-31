//! Steps served as the contract.

use eventfull_module_api::{EntryOwned, NeedsOwned, PermissionKindOwned, ShapeOwned};
use eventfull_module_kit::{About, Answer, Describes, Group, Jobs, Level, Result, answer, own_fault};
use eventfull_step_api::{CONTRACT, PlanOwned, RequestOwned, StepModule, StepOwned, StepsOwned};
use eventfull_table_api::{BlockOwned, ConditionValueOwned, JobErrorOwned, JobId, NAME_MAX, SENTENCE_MAX, is_text, name, sentence};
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
        fit(&mut plan);
        plan.check(request).map_err(own_fault)?;
        Ok((step, plan))
    }
}

/// Makes the texts of `plan` fit to be shown: a name a step makes of the input's may be too long. One that fits stays.
fn fit(plan: &mut PlanOwned) {
    let fit_name = |text: &mut String| {
        if !is_text(text, NAME_MAX) {
            *text = name(text);
        }
    };
    for table in &mut plan.tables {
        fit_name(&mut table.name);
        table.columns.iter_mut().for_each(|column| fit_name(&mut column.column.name));
        for condition in &mut table.conditions {
            fit_name(&mut condition.name);
            match &mut condition.value {
                ConditionValueOwned::Text(text) if !is_text(text, SENTENCE_MAX) => *text = sentence(text),
                ConditionValueOwned::Number { unit, .. } => fit_name(unit),
                _ => {}
            }
        }
    }
    plan.notes.iter_mut().for_each(|note| note.text = sentence(&note.text));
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

#[cfg(test)]
#[expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]
mod tests {
    use eventfull_step_api::{
        FindingsOwned, InputColumnOwned, InputInfoOwned, InputOwned, OutputColumnOwned, OutputOwned, PlanOwned, Relation, RequestOwned,
        RoleNeeded, Rows, StepInfoOwned,
    };
    use eventfull_table_api::{ColumnAt, ColumnOwned, KindOwned, NAME_MAX, Role, Stored};

    use super::Module;
    use crate::{Desk, Result, Step, Work, column, need};

    /// Names its column after the input's.
    struct Longer;

    impl Step for Longer {
        fn info(&self) -> StepInfoOwned {
            StepInfoOwned {
                id: "longer".to_owned(),
                label: "Longer".to_owned(),
                about: "Names its column after the input's.".to_owned(),
                menu: "Test".to_owned(),
                settings: vec![],
                inputs: vec![InputInfoOwned {
                    label: "Curve".to_owned(),
                    tables_min: 1,
                    tables_max: 1,
                    needs: vec![need("Values", RoleNeeded::Measured)],
                }],
                drawn: vec![],
            }
        }

        fn check(&self, request: &RequestOwned) -> Result<PlanOwned> {
            let of = column(request, ColumnAt { table: 0, column: 0 })?;
            let longer = ColumnOwned { name: format!("removed from {}", of.name), ..of.clone() };
            let table = OutputOwned {
                name: "Result".to_owned(),
                rows: Rows::Of { table: 0 },
                columns: vec![OutputColumnOwned { column: longer, relation: Relation::New }],
                conditions: vec![],
            };
            Ok(PlanOwned { tables: vec![table], notes: vec![] })
        }

        fn run(&self, _request: RequestOwned, _desk: Desk) -> Work<Result<FindingsOwned>> {
            Box::pin(async { Ok(FindingsOwned::default()) })
        }
    }

    #[test]
    fn a_name_made_too_long_is_cut() {
        let module = Module::new("org.example.longer", "Longer", "1.0.0", "MIT").step(Longer);
        let values = ColumnOwned {
            name: "v".repeat(NAME_MAX),
            unit: String::new(),
            role: Role::Measured,
            kind: KindOwned::Number { stored: Stored::F64 },
        };
        let request = RequestOwned {
            step: "longer".to_owned(),
            tables: vec![InputOwned {
                input: 0,
                name: "Curve".to_owned(),
                columns: vec![InputColumnOwned { need: 0, column: values }],
                conditions: vec![],
                rows: 1,
            }],
            settings: vec![],
        };
        let plan = module.checked(&request).map(|(_, plan)| plan).expect("a plan with a long name");
        let made = &plan.tables[0].columns[0].column.name;
        assert!(made.len() <= NAME_MAX && made.starts_with("removed from v") && made.ends_with('…'), "{made}");
    }
}
