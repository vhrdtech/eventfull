//! One job over all its starts.

mod deaths;
mod desk;
mod linked;
mod program;
mod pulse;
pub(crate) mod timer;

use std::any::Any;
use std::convert::Infallible;
use std::error::Error;
use std::sync::Arc;

use eventfull_feed::Runs;
use eventfull_feed_api::{HowOwned, RunId};
use eventfull_pipeline::Module;
use eventfull_pipeline::private::said;
use eventfull_pipeline_api::RequestOwned;
use eventfull_pipeline_client::PipelineProgram;

use crate::{HostError, Openers, Policy, State};

use desk::Desk;
pub use desk::JobHandle;
pub use eventfull_feed::{Sleeping, Timer};
use eventfull_module_host::TokioTimer;

/// Starts a program of the module anew, as one program runs one job in its life. A test counts the starts.
pub trait Programs: Send + 'static {
    /// Starts one.
    fn start(&mut self) -> impl Future<Output = Result<PipelineProgram, HostError>> + Send;
}

/// The programs of a job that is linked in: there are none.
impl Programs for Infallible {
    async fn start(&mut self) -> Result<PipelineProgram, HostError> {
        match *self {}
    }
}

/// Where a job works.
pub enum Place<P> {
    /// In the app, by a module that is built in. `Place<Infallible>` has no other.
    Linked(Arc<Module>),
    /// In a program of its own.
    Program(P),
}

/// A job from its first start to its end, whatever its program does meanwhile.
///
/// - A program that dies, hangs, or does not answer as the job starts is started again. Recorded inputs are worked off again from the first item, into a new
///   run, and the broken run is taken back once the new one is whole. With a live input the job goes on after the last item
///   whose output arrived, in a new run: no item is in both.
/// - A source goes on in a new run from now on: what its program had not sent is lost, and nothing comes twice. One for which
///   something was opened is not started again by itself, as the person agrees to each start.
/// - The second death at the same item, and one more than the [Policy] allows within its time, end the job.
/// - A linked pipeline that panics ends the job as [HowOwned::Failed]. It is never started again: it would do the same.
pub struct Job<R: Runs, P> {
    place: Place<P>,
    request: RequestOwned,
    runs: R,
    policy: Policy,
    openers: Openers,
    timer: Arc<dyn Timer>,
    desk: Arc<Desk>,
}

/// The runs that came out, and how the job ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ended {
    /// The runs, oldest first; none when none began. Together they are the output, and no item is in two of them.
    ///
    /// A job that went on after its program died has one for each start. One that began again has the last only: those
    /// before it hold the same items, and are taken back once it is whole.
    pub runs: Vec<RunId>,
    /// How.
    pub how: HowOwned,
}

impl<R: Runs, P: Programs> Job<R, P> {
    /// The job `request` at `place` over `runs`, and a handle on it. Nothing starts before [run](Self::run).
    pub fn new(place: Place<P>, request: RequestOwned, runs: R, policy: Policy) -> (Self, JobHandle) {
        let (desk, handle) = Desk::new();
        let job = Self {
            place,
            request,
            runs,
            policy,
            openers: Openers::default(),
            timer: Arc::new(TokioTimer::start()),
            desk: Arc::new(desk),
        };
        (job, handle)
    }

    /// The same with what the app may open for a source, as the person agreed. Without it, a source that wants something
    /// opened does not start.
    #[must_use]
    pub fn with_openers(self, openers: Openers) -> Self {
        Self { openers, ..self }
    }

    /// The same by the clock `timer`.
    #[must_use]
    pub fn with_timer(self, timer: Arc<dyn Timer>) -> Self {
        Self { timer, ..self }
    }

    /// Runs the job to its end. Dropped before that, it kills its program and leaves its run open.
    ///
    /// A linked pipeline works inside the poll, in turns of about 10 ms; one batch is the shortest turn. An app gives such a
    /// job a thread.
    ///
    /// # Errors
    ///
    /// No program started, the pipeline refuses the job, the module broke the contract, or the runs failed. A pipeline that
    /// fails, and a program that dies too often, end the job as [HowOwned::Failed].
    ///
    /// # Panics
    ///
    /// Outside a tokio runtime with its time on.
    pub async fn run(self) -> Result<Ended, HostError> {
        let Self { place, request, runs, policy, openers, timer, desk } = self;
        // one for all its starts, which says at the end that no other comes
        let (own, runs) = match runs.for_job().and_then(|runs| Ok((runs.after(&[])?, runs))) {
            Ok(both) => both,
            Err(error) => {
                let error = HostError::from(error);
                desk.tell(|view| view.state = State::Over(why(&error)));
                return Err(error);
            }
        };
        let ended = match place {
            Place::Linked(module) => linked::run(&module, &request, runs, &openers, timer, &desk).await,
            Place::Program(programs) => {
                program::ProgramJob::new((programs, openers), request, runs, policy, timer, Arc::clone(&desk))
                    .run()
                    .await
            }
        };
        let how_of = |ended: &Result<Ended, HostError>| match ended {
            Ok(ended) => ended.how.clone(),
            Err(error) => why(error),
        };
        let over = own.over(&how_of(&ended));
        // the first error is the one to tell
        let ended = ended.and_then(|ended| over.map(|()| ended).map_err(HostError::from));
        let how = how_of(&ended);
        desk.tell(|view| view.state = State::Over(how));
        ended
    }
}

/// How a run ends that `error` cut short.
pub(crate) fn why(error: &HostError) -> HowOwned {
    HowOwned::Failed(match error.source() {
        Some(source) => format!("{error}: {source}"),
        None => error.to_string(),
    })
}

/// What a panic says.
fn words(panic: &(dyn Any + Send)) -> String {
    format!("the pipeline panicked: {}", said(panic))
}
