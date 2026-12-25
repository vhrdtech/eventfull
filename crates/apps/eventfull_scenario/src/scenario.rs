//! The [Scenario] trait, its registration, and what a run gives it ([Setup]) and shows of it ([Stage]).

use std::path::Path;
use std::sync::Arc;

use eventfull_store::Store;
use eventfull_time::TickSpan;

/// Why a step or the making of a scenario failed: the cause as it came, kept whole.
pub type StepError = Box<dyn std::error::Error + Send + Sync + 'static>;

/// One step of a scenario, known before it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepInfo {
    /// Its name in reports, unique in the scenario: `write`, `undo`.
    pub name: &'static str,
    /// What it does, in one line.
    pub about: &'static str,
}

/// How much a scenario does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum Size {
    /// Small and quick: what the tests run.
    #[default]
    Test,
    /// What is measured and reported.
    Bench,
    /// The story at its real size, such as an hour at 48 kHz.
    Full,
}

impl Size {
    /// Every size, smallest first.
    pub const ALL: [Self; 3] = [Self::Test, Self::Bench, Self::Full];

    /// Its name on the command line and in reports.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Test => "test",
            Self::Bench => "bench",
            Self::Full => "full",
        }
    }

    /// One of three values by size: `test`, `bench` or `full`.
    pub fn pick<T>(self, test: T, bench: T, full: T) -> T {
        match self {
            Self::Test => test,
            Self::Bench => bench,
            Self::Full => full,
        }
    }
}

impl std::fmt::Display for Size {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A size name that is none of [Size::ALL].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SizeError(pub String);

impl std::fmt::Display for SizeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "size {:?}: one of test, bench, full", self.0)
    }
}

impl std::error::Error for SizeError {}

impl std::str::FromStr for Size {
    type Err = SizeError;

    fn from_str(s: &str) -> Result<Self, SizeError> {
        Self::ALL.into_iter().find(|z| z.as_str() == s).ok_or_else(|| SizeError(s.to_owned()))
    }
}

/// What a run gives a scenario when it is made.
#[derive(Debug, Clone, Copy)]
pub struct Setup<'a> {
    /// Everything the scenario writes comes from this seed.
    pub seed: u64,
    /// How much it does.
    pub size: Size,
    /// A folder of its own, empty, deleted after the run.
    pub scratch: &'a Path,
}

/// What a window shows of a scenario now: its store over a span, and a few lines of state.
#[derive(Debug, Clone, Default)]
pub struct Stage {
    /// The store the scenario works on now; None before it has one.
    pub store: Option<Arc<Store>>,
    /// The ticks to show, on the 1 GHz host clock of `eventfull_samples`.
    pub span: Option<TickSpan>,
    /// Lines of state: `layers of motor.phase: 2`.
    pub notes: Vec<String>,
    /// Whether the window shows the commentary lane over the store.
    pub comments: bool,
}

/// One story told in steps: the state the steps share, and each step.
///
/// The runner calls [Scenario::step] for `0..steps().len()` in order, each once, and reads [Scenario::stage]
/// after each. A step records its metrics and checks in its [StepCtx](crate::StepCtx); the runner times it.
pub trait Scenario: Send {
    /// The steps, in the order they run.
    fn steps(&self) -> &'static [StepInfo];

    /// Runs step `i`. An error ends the run there; a failed check does not.
    fn step(&mut self, i: usize, ctx: &mut crate::StepCtx) -> Result<(), StepError>;

    /// What a window shows now.
    fn stage(&self) -> Stage;
}

/// A scenario's registration.
///
/// ```ignore
/// inventory::submit! { ScenarioEntry { name: "crash-recovery", title: "...", about: "...", make: CrashRecovery::make } }
/// ```
pub struct ScenarioEntry {
    /// Its name on the command line and in reports, kebab-case, unique.
    pub name: &'static str,
    /// What it shows, in a few words.
    pub title: &'static str,
    /// The story, in a sentence or two.
    pub about: &'static str,
    /// Makes it, writing nothing yet.
    pub make: fn(&Setup<'_>) -> Result<Box<dyn Scenario>, StepError>,
}

impl std::fmt::Debug for ScenarioEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScenarioEntry").field("name", &self.name).finish_non_exhaustive()
    }
}

inventory::collect!(ScenarioEntry);

/// Every registered scenario, by name.
pub fn entries() -> Vec<&'static ScenarioEntry> {
    let mut all: Vec<&'static ScenarioEntry> = inventory::iter::<ScenarioEntry>.into_iter().collect();
    all.sort_by_key(|e| e.name);
    all
}

/// The scenario named `name`.
pub fn find(name: &str) -> Option<&'static ScenarioEntry> {
    inventory::iter::<ScenarioEntry>.into_iter().find(|e| e.name == name)
}
