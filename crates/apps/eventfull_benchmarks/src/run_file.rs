//! A bench's run alone in a project file of its own, in a scratch folder.

use std::path::{Path, PathBuf};

use eventfull_core::{RunId, RunRecordOwned};
use eventfull_store::{ChainReader, ProjectOptions, ProjectPieces, ReadMode, RunFile, RunOptions, RunReader, StoreError};

/// The project file a bench writes into in folder `dir`.
pub(crate) fn project_path(dir: &Path) -> PathBuf {
    dir.join("run.wwt")
}

/// A run of `record` written with `options` alone into a new deterministic project file in folder `dir`.
pub(crate) fn create(dir: &Path, record: &RunRecordOwned, options: RunOptions) -> Result<RunFile, StoreError> {
    RunFile::create(&project_path(dir), ProjectOptions::deterministic(), record, options)
}

/// Run `run` of the project file in folder `dir`, every chain of it.
pub(crate) fn open(dir: &Path, run: RunId) -> Result<RunReader, StoreError> {
    RunReader::open(&project_path(dir), run, ReadMode::Prefix)
}

/// The tracks of run `run` in the project file in folder `dir`.
pub(crate) fn events(dir: &Path, run: RunId) -> Result<ChainReader<ProjectPieces>, StoreError> {
    open(dir, run).map(|r| r.events)
}

/// The one run of the project file in folder `dir`.
pub(crate) fn only_run(dir: &Path) -> Result<RunId, Box<dyn std::error::Error>> {
    let state = eventfull_store::ProjectFile::read_state(&project_path(dir))?;
    let mut runs = state.runs.keys();
    match (runs.next(), runs.next()) {
        (Some(r), None) => Ok(*r),
        _ => Err(format!("{} holds no single run", project_path(dir).display()).into()),
    }
}

/// Bytes of the project file in folder `dir`.
pub(crate) fn bytes(dir: &Path) -> Result<u64, std::io::Error> {
    Ok(std::fs::metadata(project_path(dir))?.len())
}
