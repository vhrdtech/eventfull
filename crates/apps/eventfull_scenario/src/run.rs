//! A scenario's steps run in order on this thread, each timed: [run] into a [ScenarioRun].

use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::ctx::{Check, Metric, StepCtx};
use crate::scenario::{Scenario, ScenarioEntry, Setup, Size, StepError};

/// How a scenario is run.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// The seed everything comes from.
    pub seed: u64,
    pub size: Size,
    /// Where the run's scratch folder goes: the system's temporary folder when None.
    pub scratch: Option<PathBuf>,
}

/// Why a run could not start.
#[derive(Debug)]
pub enum RunError {
    /// The scratch folder could not be made.
    Scratch(std::io::Error),
    /// The scenario refused to be made.
    Make(StepError),
}

impl std::fmt::Display for RunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Scratch(e) => write!(f, "scratch folder: {e}"),
            Self::Make(e) => write!(f, "making the scenario: {e}"),
        }
    }
}

impl std::error::Error for RunError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Scratch(e) => Some(e),
            Self::Make(e) => Some(e.as_ref()),
        }
    }
}

/// What one step did: its time, metrics and checks.
#[derive(Debug, Clone, PartialEq)]
pub struct StepRun {
    /// The step's name.
    pub name: &'static str,
    /// Wall time of the step.
    pub wall: Duration,
    /// CPU time of the process (every thread) during the step; None where the system doesn't say.
    pub cpu: Option<Duration>,
    pub metrics: Vec<Metric>,
    pub checks: Vec<Check>,
}

impl StepRun {
    /// Whether every check passed.
    pub fn passed(&self) -> bool {
        self.checks.iter().all(|c| c.passed)
    }
}

/// One run of a scenario: its settings, the steps that ran, and where it stopped.
#[derive(Debug, Clone, PartialEq)]
pub struct ScenarioRun {
    /// The scenario's name.
    pub name: &'static str,
    pub seed: u64,
    pub size: Size,
    /// The steps that ran, in order; a failed step is not among them.
    pub steps: Vec<StepRun>,
    /// The step that failed and why; None when every step ran.
    pub failed: Option<(&'static str, String)>,
}

impl ScenarioRun {
    /// Whether every step ran and every check passed.
    pub fn passed(&self) -> bool {
        self.failed.is_none() && self.steps.iter().all(StepRun::passed)
    }

    /// The failed checks and the failed step, one line each: `undo: layers after undo: 2, 1 expected`.
    pub fn failures(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .steps
            .iter()
            .flat_map(|s| s.checks.iter().filter(|c| !c.passed).map(move |c| format!("{}: {}: {}", s.name, c.name, c.detail)))
            .collect();
        if let Some((step, why)) = &self.failed {
            out.push(format!("{step}: failed: {why}"));
        }
        out
    }
}

/// A scenario made in a scratch folder of its own, which goes with it.
pub(crate) struct Made {
    pub(crate) scenario: Box<dyn Scenario>,
    // Dropped after the scenario: fields drop in order of declaration.
    _scratch: tempfile::TempDir,
}

impl Made {
    pub(crate) fn new(entry: &ScenarioEntry, options: &Options) -> Result<Self, RunError> {
        let scratch = match &options.scratch {
            Some(root) => tempfile::Builder::new().prefix("eventfull-scenario-").tempdir_in(root),
            None => tempfile::Builder::new().prefix("eventfull-scenario-").tempdir(),
        }
        .map_err(RunError::Scratch)?;
        let setup = Setup { seed: options.seed, size: options.size, scratch: scratch.path() };
        let scenario = (entry.make)(&setup).map_err(RunError::Make)?;
        Ok(Self { scenario, _scratch: scratch })
    }

    /// Runs step `i`, timed.
    pub(crate) fn step(&mut self, i: usize) -> Result<StepRun, StepError> {
        let name = self.scenario.steps().get(i).map_or("?", |s| s.name);
        let mut ctx = StepCtx::default();
        let cpu0 = cpu_time();
        let t0 = Instant::now();
        self.scenario.step(i, &mut ctx)?;
        let wall = t0.elapsed();
        let cpu = cpu0.zip(cpu_time()).map(|(a, b)| b.saturating_sub(a));
        Ok(StepRun { name, wall, cpu, metrics: ctx.metrics, checks: ctx.checks })
    }
}

/// Runs every step of `entry` in order on this thread, stopping at the first that fails.
pub fn run(entry: &ScenarioEntry, options: &Options) -> Result<ScenarioRun, RunError> {
    let mut made = Made::new(entry, options)?;
    let mut out = ScenarioRun {
        name: entry.name,
        seed: options.seed,
        size: options.size,
        steps: Vec::new(),
        failed: None,
    };
    for (i, info) in made.scenario.steps().iter().enumerate() {
        match made.step(i) {
            Ok(s) => out.steps.push(s),
            Err(e) => {
                out.failed = Some((info.name, e.to_string()));
                break;
            }
        }
    }
    Ok(out)
}

/// The CPU time this process has used, every thread; None where the system doesn't say.
fn cpu_time() -> Option<Duration> {
    #[cfg(unix)]
    {
        let t = rustix::time::clock_gettime(rustix::time::ClockId::ProcessCPUTime);
        Some(Duration::new(u64::try_from(t.tv_sec).ok()?, u32::try_from(t.tv_nsec).ok()?))
    }
    #[cfg(not(unix))]
    {
        None
    }
}
