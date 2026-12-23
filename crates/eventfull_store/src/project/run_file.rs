//! A run written alone into a project of its own: a capture tool's file, a sample, a bench's scratch run.

use std::path::Path;

use eventfull_core::RunRecordOwned;

use super::{MemoryBound, ProjectFile, ProjectOptions};
use crate::error::StoreError;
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
    /// `options`. The project's pieces are written as the run's options say ([RunOptions::cut], [RunOptions::index],
    /// [RunOptions::outlasts]).
    pub fn create(path: &Path, project: ProjectOptions, run: &RunRecordOwned, options: RunOptions) -> Result<Self, StoreError> {
        let project = ProjectFile::create(path, options.project(project))?;
        Self::begin(project, run, options)
    }

    /// Open the project at `path` to write, or create it when there is none, and begin the run of `run` in it with
    /// `options`: [ProjectFile::open], or [Self::create]. A run a stopped writer left in the project is recovered
    /// first. Refused while another writer holds the project, as [ProjectFile::open] refuses. The project's pieces are
    /// written as the run's options say ([RunOptions::cut], [RunOptions::index], [RunOptions::outlasts]).
    pub fn open(path: &Path, project: ProjectOptions, run: &RunRecordOwned, options: RunOptions) -> Result<Self, StoreError> {
        let project = options.project(project);
        let held = path.try_exists().map_err(crate::error::io("look for a project", path))?;
        let project = if held {
            ProjectFile::open(path, project)?
        } else {
            ProjectFile::create(path, project)?
        };
        Self::begin(project, run, options)
    }

    /// Make a project kept in memory within `bound` and begin the run of `run` in it with `options`.
    pub fn memory(project: ProjectOptions, bound: MemoryBound, run: &RunRecordOwned, options: RunOptions) -> Result<Self, StoreError> {
        Self::begin(ProjectFile::memory(project, bound)?, run, options)
    }

    /// Begin the run of `run` with `options` in `project`, open to write and to hold until the run closes: for an
    /// application that looks at the project first. Its options are the project's own; [RunOptions::project] gives
    /// those [Self::open] uses. A run refused closes the project.
    pub fn begin(project: ProjectFile, run: &RunRecordOwned, options: RunOptions) -> Result<Self, StoreError> {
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

    /// Close the run as `how` says, then the project. A close refused with a handle out
    /// ([Refused::TrackHeld](crate::Refused::TrackHeld)) leaves both open: drop the handles and call again.
    pub fn close(mut self, how: CloseAs<'_>) -> Result<RunClosed, StoreError> {
        let closed = self.writer.close(how)?;
        drop(self.writer);
        self.project.close()?;
        Ok(closed)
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
