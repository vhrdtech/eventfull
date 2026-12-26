//! The run of a job that does not run yet.

use eventfull_feed::Runs;
use eventfull_feed_api::{HowOwned, RunId};
use eventfull_pipeline_api::{PipelineInfoOwned, PlanOwned};

use crate::{HostError, keep_looks};

/// A run that began before its job did. Dropped before the job has it, also as the person stops the start, it is closed and
/// taken back: nothing is in it.
pub(crate) struct Begun<R: Runs> {
    pub run: RunId,
    open: Option<(R, R::Writer)>,
}

impl<R: Runs> Begun<R> {
    /// Begins the run, and keeps in it how its outputs are shown.
    pub fn new(runs: R, outputs: (&PipelineInfoOwned, &PlanOwned)) -> Result<Self, HostError> {
        let (run, writer) = runs.begin()?;
        let mut begun = Self { run, open: Some((runs, writer)) };
        if let Some((_, writer)) = &mut begun.open {
            keep_looks(run, outputs, writer)?;
        }
        Ok(begun)
    }

    /// The runs and the writer, for the job that runs now.
    pub fn keep(mut self) -> (R, R::Writer) {
        self.open.take().expect("only this and the drop take it, and each is the last")
    }
}

impl<R: Runs> Drop for Begun<R> {
    fn drop(&mut self) {
        if let Some((runs, writer)) = self.open.take() {
            // why the job did not start is the error to tell
            drop(runs.end(writer, &HowOwned::Cancelled));
            drop(runs.take_back(self.run));
        }
    }
}
