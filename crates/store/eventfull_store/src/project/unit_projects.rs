//! Projects for the crate's unit tests: a run written alone into a project file, closed with it.

use std::path::{Path, PathBuf};

use eventfull_core::{RunId, RunRecordOwned};

use super::{ProjectFile, ProjectOptions};
use crate::{CloseAs, RunOptions, RunWriter};

/// The project file `p.wwt` under `root`, created, deterministic; its path.
pub(crate) fn project_at(root: &Path) -> (PathBuf, ProjectFile) {
    let path = root.join("p.wwt");
    let project = ProjectFile::create(&path, ProjectOptions::deterministic()).expect("create the project");
    (path, project)
}

/// A run written alone into a project file of its own.
pub(crate) struct Alone {
    pub w: RunWriter,
    project: ProjectFile,
    pub path: PathBuf,
}

impl Alone {
    /// A run of `run` in a new project under `root`.
    pub(crate) fn begin(root: &Path, run: &RunRecordOwned, options: RunOptions) -> Self {
        let (path, project) = project_at(root);
        let w = RunWriter::begin_in(&project, run, options).expect("begin");
        Self { w, project, path }
    }

    /// Close the run and the project; the run's id.
    pub(crate) fn close(mut self, how: CloseAs<'_>) -> RunId {
        let id = self.w.id();
        self.w.close(how).expect("close the run");
        drop(self.w);
        self.project.close().expect("close the project");
        id
    }
}

impl std::ops::Deref for Alone {
    type Target = RunWriter;
    fn deref(&self) -> &RunWriter {
        &self.w
    }
}

impl std::ops::DerefMut for Alone {
    fn deref_mut(&mut self) -> &mut RunWriter {
        &mut self.w
    }
}
