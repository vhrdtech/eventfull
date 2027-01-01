//! A job whose pipeline is built into the app.

use std::future::poll_fn;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::task::Poll;
use std::time::{Duration, SystemTime};

use eventfull_feed::{RunTrack, Runs, RunsError};
use eventfull_feed_api::{HowOwned, Input, Position, RunId};
use eventfull_pipeline::{Control, Module, Now, Port};
use eventfull_pipeline_api::{PipelineErrorOwned, RequestOwned, STATUS_EVERY_MIN, StatusOwned};
use eventfull_time::Tick;
use ww_tape::TrackNum;

use super::deaths::Spot;
use super::desk::Desk;
use super::{Ended, why, words};
use crate::ends::{Earlier, Ends, Home, take_home};
use crate::openers::Shown;
use crate::{HostError, Linked, Openers, State};
use eventfull_feed::{Alarm, Timer, first_of};

/// How long the pipeline works at one poll, one batch at least.
const TURN: Duration = Duration::from_millis(10);

/// The runs of a job whose writer comes back after a panic.
struct Lent<R: Runs> {
    runs: R,
    home: Home<R::Writer>,
}

impl<R: Runs> Runs for Lent<R> {
    type Source = R::Source;
    type Reader = R::Reader;
    type Writer = Ends<R::Writer>;

    fn tracks(&self) -> Result<Vec<RunTrack>, RunsError> {
        self.runs.tracks()
    }

    fn inputs(&self) -> Result<Vec<Input>, RunsError> {
        self.runs.inputs()
    }

    fn source(&self) -> Result<R::Source, RunsError> {
        self.runs.source()
    }

    fn reader(&self) -> Result<R::Reader, RunsError> {
        self.runs.reader()
    }

    fn begin(&self) -> Result<(RunId, Ends<R::Writer>), RunsError> {
        let (run, writer) = self.runs.begin()?;
        Ok((run, Ends::with_home(writer, Earlier::new(), Arc::clone(&self.home))))
    }

    fn end(&self, writer: Ends<R::Writer>, how: &HowOwned) -> Result<(), RunsError> {
        self.runs.end(writer.into_parts().0, how)
    }

    fn after(&self, done: &[Position]) -> Result<Self, RunsError> {
        Ok(Self { runs: self.runs.after(done)?, home: Arc::clone(&self.home) })
    }

    fn for_job(&self) -> Result<Self, RunsError> {
        Ok(Self { runs: self.runs.for_job()?, home: Arc::clone(&self.home) })
    }

    fn worked(&self, done: &[Position]) -> Result<(), RunsError> {
        self.runs.worked(done)
    }

    fn over(&self, how: &HowOwned) -> Result<(), RunsError> {
        self.runs.over(how)
    }

    fn newest(&self) -> Result<Vec<(TrackNum, Tick)>, RunsError> {
        self.runs.newest()
    }

    fn replace(&self, old: &[RunId], new: &[RunId]) -> Result<(), RunsError> {
        self.runs.replace(old, new)
    }

    fn take_back(&self, run: RunId) -> Result<(), RunsError> {
        self.runs.take_back(run)
    }

    fn left_over(&self) -> Result<Vec<RunId>, RunsError> {
        self.runs.left_over()
    }
}

/// Shows how the job goes.
struct Teller<'a, R> {
    own: R,
    control: Control,
    shown: Shown,
    desk: &'a Desk,
}

impl<R: Runs> Teller<'_, R> {
    /// By `&mut`, so the task of the job can go to another thread though the runs are for one at a time.
    ///
    /// # Errors
    ///
    /// The runs cannot take how far the job is.
    fn tell(&mut self) -> Result<(), RunsError> {
        let status = self.control.status().shown();
        // a lag that cannot be read is not known
        let behind = crate::lag::lag(&self.own, &status).ok().flatten();
        let done = status.done.clone();
        self.desk.tell(|view| {
            view.status = status;
            view.behind = behind;
            view.opened = self.shown.view();
        });
        self.own.worked(&done)
    }
}

/// The clocks of the PC, and the time since the start by the timer of the job.
struct Clocks(Arc<dyn Timer>);

impl Now for Clocks {
    fn now(&self) -> Duration {
        self.0.now()
    }

    fn utc(&self) -> Option<Duration> {
        SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).ok()
    }
}

/// A job that is at work now.
struct Begun<R: Runs> {
    job: Linked<R>,
    is_source: bool,
    shown: Shown,
}

/// Begins the job, and opens for it what the person agreed to.
fn begin<R: Runs>(module: &Module, request: &RequestOwned, runs: R, openers: &Openers, clocks: Clocks) -> Result<Begun<R>, HostError> {
    let mut described = module.describe(&request.pipeline, &request.settings)?;
    let info = described.pipelines.pop().ok_or(PipelineErrorOwned::NoEntry)?;
    // the module is a part of the app, so nothing beside the person's word is asked for
    let to_open = openers.check(&info, request, |_| true)?;
    let job = Linked::begin(module, request, runs, clocks)?;
    let opening = openers.open(to_open, job.plan());
    let shown = opening.shown();
    Ok(Begun {
        job: job.with_opens(opening),
        is_source: info.source.is_some(),
        shown,
    })
}

/// Runs the job on the task that polls this.
pub async fn run<R: Runs>(
    module: &Module,
    request: &RequestOwned,
    runs: R,
    openers: &Openers,
    timer: Arc<dyn Timer>,
    desk: &Desk,
) -> Result<Ended, HostError> {
    // the job takes its own; this one closes the run after a panic, and says how far behind the job is
    let own = runs.after(&[])?;
    let inputs = own.inputs()?;
    let home = Home::default();
    let lent = Lent { runs, home: Arc::clone(&home) };
    let clocks = Clocks(Arc::clone(&timer));
    let begun = catch_unwind(AssertUnwindSafe(|| begin(module, request, lent, openers, clocks)));
    let Begun { mut job, is_source, shown } = match begun {
        Ok(begun) => begun?,
        Err(panic) => {
            let how = panicked(desk, &inputs, StatusOwned::idle(), words(panic.as_ref()));
            return Ok(Ended { runs: Vec::new(), how });
        }
    };
    let run = job.run_id();
    let control = job.control().clone();
    desk.works_linked(&control);
    desk.tell(|view| {
        view.state = State::Runs;
        view.is_source = is_source;
        view.runs = vec![run];
    });
    let mut teller = Teller { own, control: control.clone(), shown, desk };
    let mut alarm = Alarm::new(timer);
    let mut told: Option<Duration> = None;
    let mut woken_at = None;
    let worked = poll_fn(|cx| {
        while let Some(switch) = desk.next_switch(cx) {
            let switched = control.switch(Port(switch.output), switch.on);
            // who asked may have gone
            drop(switch.answer.send(switched.map(drop).map_err(|e| HostError::Pipeline(e.shown()))));
        }
        let turn = match catch_unwind(AssertUnwindSafe(|| job.poll_for(cx, TURN))) {
            Ok(turn) => turn,
            Err(panic) => return Poll::Ready(Err(words(panic.as_ref()))),
        };
        if let Poll::Ready(how) = turn {
            return Poll::Ready(Ok(how));
        }
        let now = alarm.now();
        // told now, or once more after the last work
        let due = told.map(|at| at.saturating_add(STATUS_EVERY_MIN)).filter(|due| *due > now);
        if due.is_none() {
            told = Some(now);
            if let Err(error) = teller.tell() {
                return Poll::Ready(Ok(Err(error.into())));
            }
        }
        // a time that brought nothing: the job waits for its runs too
        let at = first_of(job.wake_at().filter(|at| Some(*at) != woken_at), due);
        if alarm.poll_at(cx, at).is_ready() {
            woken_at = at;
            cx.waker().wake_by_ref();
        }
        Poll::Pending
    })
    .await;
    let last = teller.tell();
    let own = teller.own;
    let how = match worked {
        Ok(Ok(how)) => {
            last?;
            how
        }
        Ok(Err(error)) => {
            drop(job);
            // one that ended its run itself left no writer
            if let Some(writer) = take_home(&home) {
                // the first error is the one to tell
                drop(own.end(writer, &why(&error)));
            }
            return Err(error);
        }
        Err(said) => {
            // the author's code runs here too
            if catch_unwind(AssertUnwindSafe(move || drop(job))).is_err() {
                desk.tell(|view| view.last_fault = Some("the pipeline panicked again as it was given up".to_owned()));
            }
            let how = panicked(desk, &inputs, control.status().shown(), said);
            if let Some(writer) = take_home(&home) {
                own.end(writer, &how)?;
            }
            how
        }
    };
    if how == HowOwned::Finished && !is_source && !request.tracks.iter().any(|track| track.live) {
        desk.tell(|view| view.done = Some(exact_units::Permille::new(1000)));
    }
    Ok(Ended { runs: vec![run], how })
}

/// The pipeline panicked after `status` and `said` why: how the job ends.
fn panicked(desk: &Desk, inputs: &[Input], status: StatusOwned, said: String) -> HowOwned {
    let spot = Spot::of(inputs, &status);
    let how = HowOwned::Failed(format!("{said}, at {spot}"));
    let error = PipelineErrorOwned::failed(said);
    let error = match spot.at() {
        Some(at) => error.at(at),
        None => error,
    };
    desk.tell(|view| view.status = StatusOwned { error: Some(error.shown()), working: None, ..status });
    how
}
