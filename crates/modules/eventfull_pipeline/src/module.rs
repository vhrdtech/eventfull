//! The pipelines of a module, and a job of one of them.

use std::time::Duration;

use eventfull_module_api::{EntryOwned, GroupValueOwned, NeedsOwned, PermissionKindOwned, ShapeOwned};
use eventfull_module_kit::{About, Describes, Group, Refused, read};
use eventfull_pipeline_api::{CONTRACT, PipelineInfoOwned, PipelinesOwned, PlanOwned, RequestOwned};
use eventfull_table_api::sentence;
use ww_tape::ClockNum;

use crate::control::{Control, Now};
use crate::outputs::{Outputs, Rules};
use crate::{Error, Info, Pipeline, Planning, Result, Tracks, Work, failed};

/// The pipelines of a module. An app links it and runs its jobs, or `eventfull_pipeline_program` serves it.
pub struct Module {
    about: About,
    pipelines: Vec<Box<dyn Make>>,
    groups: Vec<&'static str>,
}

/// Makes a pipeline that has no Rust type of its own, such as one a script or a file describes.
pub trait Make: Send + Sync + 'static {
    /// Its name, what it takes and what it gives, before any setting is known.
    fn info(&self) -> Info;

    /// The same with these settings. For a pipeline whose settings decide what goes in and comes out; [info](Self::info)
    /// then says so with [Info::ports_by_settings].
    ///
    /// # Errors
    ///
    /// A setting that cannot be used, with the place in its text where it is one.
    fn describe(&self, settings: &[GroupValueOwned]) -> Result<Info> {
        let _ = settings;
        Ok(self.info())
    }

    /// As [Pipeline::plan].
    ///
    /// # Errors
    ///
    /// As [Pipeline::plan].
    fn plan(&self, settings: &[GroupValueOwned], tracks: &Tracks, plan: &mut Planning) -> Result<()>;

    /// As [Pipeline::start].
    ///
    /// # Errors
    ///
    /// As [Pipeline::start].
    fn start(&self, settings: &[GroupValueOwned], tracks: &Tracks) -> Result<Box<dyn Work>>;
}

/// A pipeline with a type.
struct Typed<P>(core::marker::PhantomData<fn() -> P>);

impl<P: Pipeline> Typed<P> {
    fn settings(settings: &[GroupValueOwned]) -> Result<P::Settings> {
        if P::Settings::ID.is_empty() {
            return Ok(P::Settings::default());
        }
        read(settings).map_err(refused)
    }
}

/// A setting that cannot be used, as the contract says it.
fn refused(refused: Refused) -> Error {
    let Refused { group, field, reason } = refused;
    Error::setting(group, &field, reason, None)
}

impl<P: Pipeline> Make for Typed<P> {
    fn info(&self) -> Info {
        let mut info = P::info();
        if !P::Settings::ID.is_empty() {
            info.info.settings = vec![P::Settings::ID.to_owned()];
        }
        info
    }

    fn plan(&self, settings: &[GroupValueOwned], tracks: &Tracks, plan: &mut Planning) -> Result<()> {
        P::plan(&Self::settings(settings)?, tracks, plan)
    }

    fn start(&self, settings: &[GroupValueOwned], tracks: &Tracks) -> Result<Box<dyn Work>> {
        Ok(Box::new(P::start(Self::settings(settings)?, tracks)?))
    }
}

impl Module {
    /// A module without pipelines. `id` is unique, as a reverse domain: `org.example.bursts`. `licence` is an SPDX
    /// expression.
    pub fn new(id: &str, label: &str, version: &str, licence: &str) -> Self {
        Self {
            about: About::new(id, label, version, licence),
            pipelines: Vec::new(),
            groups: Vec::new(),
        }
    }

    /// The module with the pipeline `P` and its settings. Its id must be unique in the module.
    #[must_use]
    pub fn pipeline<P: Pipeline>(self) -> Self {
        self.group::<P::Settings>().made(Typed::<P>(core::marker::PhantomData))
    }

    /// The module with a pipeline that has no type of its own. Each settings group it names is added with
    /// [group](Self::group).
    #[must_use]
    pub fn made(mut self, pipeline: impl Make) -> Self {
        self.pipelines.push(Box::new(pipeline));
        self
    }

    /// The module with a settings group, once however often it is named.
    #[must_use]
    pub fn group<G: Group>(mut self) -> Self {
        if !G::ID.is_empty() && !self.groups.contains(&G::ID) {
            self.groups.push(G::ID);
            self.about = self.about.group::<G>();
        }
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

    /// What its pipelines are, with the definitions of the types they give.
    pub fn pipelines(&self) -> PipelinesOwned {
        let mut all = PipelinesOwned { pipelines: Vec::new(), bundles: Vec::new() };
        for pipeline in &self.pipelines {
            let Info { info, bundles } = pipeline.info();
            all.pipelines.push(info);
            for bundle in bundles {
                if all.bundles.iter().all(|held| held.hash != bundle.hash) {
                    all.bundles.push(bundle);
                }
            }
        }
        all
    }

    /// What the module says about itself, its pipelines and settings groups included.
    ///
    /// # Errors
    ///
    /// Pipelines or defaults that cannot be written as bytes, such as a list that is too long.
    pub fn shape(&self) -> core::result::Result<ShapeOwned, shrink_wrap::Error> {
        self.about.shape(&CONTRACT, &self.pipelines(), [], |_| None)
    }

    /// What goes in and comes out of `pipeline` with these settings.
    ///
    /// # Errors
    ///
    /// There is no such pipeline, or a setting cannot be used.
    pub fn describe(&self, pipeline: &str, settings: &[GroupValueOwned]) -> Result<PipelinesOwned> {
        let Info { info, bundles } = self.find(pipeline)?.describe(settings)?;
        Ok(PipelinesOwned { pipelines: vec![info], bundles })
    }

    /// Checks the tracks and settings of a job, and says which tracks come out. Nothing starts.
    ///
    /// # Errors
    ///
    /// What does not fit.
    pub fn check(&self, request: &RequestOwned) -> Result<PlanOwned> {
        self.planned(request).map(|planned| planned.plan)
    }

    /// Makes a job ready.
    ///
    /// # Errors
    ///
    /// As [check](Self::check).
    pub fn start(&self, request: &RequestOwned) -> Result<Job> {
        let Planned { info, rules, tracks, plan } = self.planned(request)?;
        let work = self.find(&request.pipeline)?.start(&request.settings, &tracks)?;
        Ok(Job {
            work,
            info,
            rules,
            tracks,
            plan,
            on: request.on.clone(),
            wait_max: request.wait_max.map(Duration::from),
        })
    }

    fn find(&self, pipeline: &str) -> Result<&dyn Make> {
        let found = self.pipelines.iter().find(|made| made.info().info.id == pipeline);
        found.map(Box::as_ref).ok_or(Error::NoEntry)
    }

    fn planned(&self, request: &RequestOwned) -> Result<Planned> {
        let made = self.find(&request.pipeline)?;
        let info = made.describe(&request.settings)?;
        request.check(&info.info)?;
        let rules = Rules::of(&info)?;
        let tracks = Tracks::of(request);
        let mut planning = Planning::new(info.clone(), &tracks);
        made.plan(&request.settings, &tracks, &mut planning)?;
        let mut plan = planning.finish()?;
        plan.notes.iter_mut().for_each(|note| *note = sentence(note));
        plan.check(&info.info, request)
            .map_err(|breach| failed(format!("The module is faulty: {breach}.")))?;
        Ok(Planned { info, rules, tracks, plan })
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

/// A request that fits.
struct Planned {
    info: Info,
    rules: Rules,
    tracks: Tracks,
    plan: PlanOwned,
}

/// A job made ready, for an [Engine](crate::Engine).
pub struct Job {
    work: Box<dyn Work>,
    info: Info,
    rules: Rules,
    tracks: Tracks,
    plan: PlanOwned,
    on: Vec<bool>,
    wait_max: Option<Duration>,
}

impl Job {
    /// How long items wait for an input that says nothing; None without a limit.
    pub fn wait_max(&self) -> Option<Duration> {
        self.wait_max
    }

    /// What comes out.
    pub fn plan(&self) -> &PlanOwned {
        &self.plan
    }

    /// The pipeline.
    pub fn info(&self) -> &PipelineInfoOwned {
        &self.info.info
    }

    /// The work, the tracks that go in, what takes the output, and the handle on all of it.
    pub(crate) fn parts(self, now: impl Now) -> (Box<dyn Work>, Tracks, Outputs, Control) {
        let control = Control::new(&self.info.info, &self.on, now);
        let clock = self.tracks.all().next().map_or(ClockNum::new(1), |track| track.offered().def.clock);
        let outputs = Outputs::new((self.info, self.rules), self.plan, clock, self.on, control.clone());
        (self.work, self.tracks, outputs, control)
    }
}
