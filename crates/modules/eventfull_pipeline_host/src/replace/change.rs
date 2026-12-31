//! What a job is replaced by, checked before the one at work is touched.

use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::time::Duration;

use eventfull_feed::Runs;
use eventfull_pipeline::Module;
use eventfull_pipeline_api::{PipelineErrorOwned, PipelineModule, RequestOwned};
use eventfull_pipeline_client::PipelineProgram;
use wire_weaver::CallContext;
use wire_weaver::call::CallError;

use crate::job::timer::within;
use crate::job::{Place, Programs, Timer};
use crate::{HostError, Openers, same_tracks};

/// A job as it is from now on: a rebuilt module, other settings, or another text of a script.
///
/// A changed file is allowed by the person first. [Programs::start] asks the allow list, so one that is not allowed is
/// refused there and never runs.
pub struct Change<R, P> {
    /// Where the pipeline runs.
    pub place: Place<P>,
    /// The tracks and the settings.
    pub request: RequestOwned,
    /// Where the items lie and where the output goes. It is read from its beginning.
    pub runs: R,
    /// What the app may open for a source, as the person agreed; the default for all else.
    pub openers: Openers,
}

impl<R, P> fmt::Debug for Change<R, P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Change").field("request", &self.request).finish_non_exhaustive()
    }
}

/// A change whose module takes the tracks and the settings.
pub(super) struct Checked<R, P> {
    pub place: Place<First<P>>,
    pub request: RequestOwned,
    pub runs: R,
    pub openers: Openers,
}

/// Starts programs of a module, first the one that was checked already.
pub(super) struct First<P> {
    checked: Option<PipelineProgram>,
    programs: P,
}

impl<P: Programs> Programs for First<P> {
    fn start(&mut self) -> impl Future<Output = Result<PipelineProgram, HostError>> + Send {
        let Self { checked, programs } = self;
        let checked = checked.take();
        async move {
            match checked {
                Some(program) => Ok(program),
                None => programs.start().await,
            }
        }
    }
}

/// Asks the module of `change` whether it takes the tracks and the settings. No run begins.
///
/// A program that does not answer a call within `patience` is refused, and killed.
pub(super) async fn check<R: Runs, P: Programs>(
    change: Change<R, P>,
    timer: Arc<dyn Timer>,
    patience: Option<Duration>,
) -> Result<Checked<R, P>, HostError> {
    let Change { place, request, runs, openers } = change;
    same_tracks(&request, &runs)?;
    let place = match place {
        Place::Linked(module) => {
            check_linked(&module, &request, &openers)?;
            Place::Linked(module)
        }
        Place::Program(mut programs) => {
            let program = programs.start().await?;
            if let Err(error) = check_program(&program, &request, &openers, (&timer, patience)).await {
                if matches!(error, HostError::Program(_)) {
                    // one that does not answer would not end by itself either: the drop kills it
                    drop(program);
                } else {
                    // how it ended adds nothing to why it was refused
                    drop(program.end().await);
                }
                return Err(error);
            }
            Place::Program(First { checked: Some(program), programs })
        }
    };
    Ok(Checked { place, request, runs, openers })
}

/// Asks a linked module. Its code may panic, and the job at work goes on also then.
fn check_linked(module: &Module, request: &RequestOwned, openers: &Openers) -> Result<(), HostError> {
    let checked = catch_unwind(AssertUnwindSafe(|| {
        module.check(request).map_err(|error| HostError::Pipeline(error.shown()))?;
        let described = module.describe(&request.pipeline, &request.settings)?;
        let opened = described.pipelines.iter().map(|info| openers.check(info, request, |_| true).map(drop));
        opened.collect()
    }));
    let panicked = |_| Err(PipelineErrorOwned::failed("The pipeline crashed while it checked the tracks and settings.").into());
    checked.unwrap_or_else(panicked)
}

/// Asks a program, and checks its answer as the start of a job does.
async fn check_program(
    program: &PipelineProgram,
    request: &RequestOwned,
    openers: &Openers,
    (timer, patience): (&Arc<dyn Timer>, Option<Duration>),
) -> Result<(), HostError> {
    let cx = CallContext::local();
    let describe = async { program.describe(&cx, request.pipeline.clone(), request.settings.clone()).await.map_err(failed) };
    let info = within(timer, patience, describe).await?.pipelines.pop().ok_or(PipelineErrorOwned::NoEntry)?;
    let check = async { program.check(&cx, request.clone()).await.map_err(failed) };
    let plan = within(timer, patience, check).await?;
    plan.check(&info, request).map_err(HostError::Module)?;
    openers.check(&info, request, |opener| program.program().may_open(opener)).map(drop)
}

/// A call that the pipeline refused, or that failed.
fn failed(error: CallError<PipelineErrorOwned>) -> HostError {
    match error.into_api() {
        Ok(refused) => HostError::Pipeline(refused.shown()),
        Err(failed) => HostError::Program(Box::new(failed)),
    }
}
