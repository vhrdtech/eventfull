//! A run written alone into a project of its own: a capture tool's file, a sample, a bench's scratch run.

use std::path::Path;

use eventfull_core::RunRecordOwned;

use super::{MemoryBound, ProjectFile, ProjectOptions};
use crate::error::{Refused, StoreError};
use crate::write::{CloseAs, RunClosed, RunOptions, RunWriter};

/// A run in a project that holds it alone: the run's writer, and the project it closes with.
///
/// Derefs to the [RunWriter]. [Self::close] closes the run, then the project; dropped without a close, the run is
/// recovered at the project's next open.
pub struct RunFile {
    writer: RunWriter,
    project: ProjectFile,
}

impl RunFile {
    /// Create the project file at `path` (which must not exist) with `project` and begin the run of `run` in it with
    /// `options`. The project's pieces are cut as the run's options say ([RunOptions::cut], [RunOptions::index]).
    pub fn create(path: &Path, project: ProjectOptions, run: &RunRecordOwned, options: RunOptions) -> Result<Self, StoreError> {
        let project = ProjectFile::create(path, ProjectOptions { cut: options.cut, index: options.index, ..project })?;
        Self::begin(project, run, options)
    }

    /// Make a project kept in memory within `bound` and begin the run of `run` in it with `options`.
    pub fn memory(project: ProjectOptions, bound: MemoryBound, run: &RunRecordOwned, options: RunOptions) -> Result<Self, StoreError> {
        Self::begin(ProjectFile::memory(project, bound)?, run, options)
    }

    fn begin(project: ProjectFile, run: &RunRecordOwned, options: RunOptions) -> Result<Self, StoreError> {
        match RunWriter::begin_in(&project, run, options) {
            Ok(writer) => Ok(Self { writer, project }),
            Err(e) => {
                // the project holds no run: its close only places what it wrote
                project.close()?;
                Err(e)
            }
        }
    }

    /// The project file; None for a project in memory.
    pub fn path(&self) -> Option<&Path> {
        self.project.path()
    }

    /// The project the run is written into.
    pub fn project(&self) -> &ProjectFile {
        &self.project
    }

    /// Close the run as `how` says, then the project. A close refused with a handle out ([Refused::TrackHeld]) leaves
    /// both open: drop the handles and call again.
    pub fn close(mut self, how: CloseAs<'_>) -> Result<RunClosed, StoreError> {
        let closed = self.writer.close(how)?;
        drop(self.writer);
        match self.project.close() {
            // a handle still out holds the project: it closes when the last one goes
            Ok(()) | Err(StoreError::Refused(Refused::RunsOpen)) => Ok(closed),
            Err(e) => Err(e),
        }
    }
}

impl std::ops::Deref for RunFile {
    type Target = RunWriter;
    fn deref(&self) -> &RunWriter {
        &self.writer
    }
}

impl std::ops::DerefMut for RunFile {
    fn deref_mut(&mut self) -> &mut RunWriter {
        &mut self.writer
    }
}
