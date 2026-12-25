//! The command-line arguments `eventfull-scenarios` and `eventfull-scenarios-run` share.
//!
//! [OptionsArgs] is flattened into each binary's command, [complete_scenario] completes scenario names and [chosen]
//! turns names into registered entries. Only the binaries link clap: the frame and the scenarios do not.

use std::fmt;
use std::path::PathBuf;

use clap::builder::TypedValueParser as _;
use eventfull_scenario::{Options, ScenarioEntry, Size, entries, find};

/// How each scenario is run: size, seed and scratch directory.
#[derive(clap::Args, Debug, Clone)]
pub struct OptionsArgs {
    /// How much each scenario does: test (quick), bench (measured) or full (the story's real size).
    #[arg(long, default_value = "test", value_parser = clap::builder::PossibleValuesParser::new(["test", "bench", "full"]).try_map(|s| s.parse::<Size>()))]
    pub size: Size,
    /// The seed everything is written from.
    #[arg(long, default_value_t = 1)]
    pub seed: u64,
    /// Where the scratch directories go (the system's temporary directory when not given); big sizes want a disk.
    #[arg(long, value_name = "DIR", value_hint = clap::ValueHint::DirPath)]
    pub scratch: Option<PathBuf>,
}

impl OptionsArgs {
    /// The frame's options these arguments give.
    pub fn options(&self) -> Options {
        Options { seed: self.seed, size: self.size, scratch: self.scratch.clone() }
    }
}

/// Scenario names with their titles, for the shell's completion.
pub fn complete_scenario(typed: &std::ffi::OsStr) -> Vec<clap_complete::CompletionCandidate> {
    let typed = typed.to_string_lossy();
    entries()
        .into_iter()
        .filter(|e| vc_complete::starts(e.name, &typed))
        .map(|e| vc_complete::cand(e.name, e.title))
        .collect()
}

/// A scenario name that no registered scenario has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownScenario(pub String);

impl fmt::Display for UnknownScenario {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "no scenario {:?}; `eventfull-scenarios-run list` names them", self.0)
    }
}

impl std::error::Error for UnknownScenario {}

/// The scenarios `names` asks for, in that order: every registered one when `names` is empty.
pub fn chosen(names: &[String]) -> Result<Vec<&'static ScenarioEntry>, UnknownScenario> {
    if names.is_empty() {
        return Ok(entries());
    }
    names.iter().map(|n| find(n).ok_or_else(|| UnknownScenario(n.clone()))).collect()
}
