//! A job in programs of its own, one after the other.

use std::future::poll_fn;
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use eventfull_feed::{Alarm, Runs, Timer, first_of};
use eventfull_feed_api::{HowOwned, Input, Position, RunId};
use eventfull_pipeline_api::{PipelineErrorOwned, PipelineModule, RequestOwned, StatusOwned};
use eventfull_pipeline_client::PipelineProgram;
use exact_units::Permille;
use futures_lite::StreamExt as _;
use wire_weaver::CallContext;
use wire_weaver::call::BoxFuture;

use super::deaths::{Deaths, Spot};
use super::desk::{Desk, Switch};
use super::pulse::Pulse;
use super::timer::Unanswered;
use super::{Ended, Programs, why};
use crate::ends::Earlier;
use crate::remote::{Left, Remote, Terms, failed};
use crate::{HostError, Openers, Policy, Recorded, State};

/// How long a program that was stopped may take to end its job, and one that failed to say its last status.
const STOP_MAX: Duration = Duration::from_secs(5);

/// A job, and what its programs left.
pub struct ProgramJob<R, P> {
    programs: P,
    openers: Openers,
    /// Known once its program said so
    is_source: bool,
    /// The switches in it are those of the next start
    request: RequestOwned,
    /// From the first item, or from the one the next start goes on at
    runs: R,
    policy: Policy,
    timer: Arc<dyn Timer>,
    desk: Arc<Desk>,
    deaths: Deaths,
    /// What the runs before hold, for a job that goes on
    earlier: Earlier,
    /// The runs that broke and are made again
    broken: Vec<RunId>,
    /// The runs that hold the output by now, oldest first
    made: Vec<RunId>,
    /// A switch that its program did not answer: for the next one
    switch: Option<Switch>,
}

/// How a program came to its end.
enum Turn {
    /// The feed ended, or broke
    Fed(Result<(), HostError>),
    /// Why it counts as hung
    Hung(String),
    /// It was stopped and did not end
    Forced,
}

/// A switch on its way.
type Switching = (Switch, BoxFuture<'static, Result<(), HostError>>);

/// What goes on beside the feed of one program.
struct Beside {
    program: Arc<PipelineProgram>,
    pulse: Pulse,
    alarm: Alarm,
    switching: Option<Switching>,
    /// The call, None once it was answered, and when the program is ended by force
    stopping: Option<(Option<BoxFuture<'static, ()>>, Duration)>,
}

fn switched(program: &Arc<PipelineProgram>, output: u16, on: bool) -> BoxFuture<'static, Result<(), HostError>> {
    let program = Arc::clone(program);
    Box::pin(async move { program.switch(&CallContext::local(), output, on).await.map(drop).map_err(failed) })
}

fn stopped(program: &Arc<PipelineProgram>) -> BoxFuture<'static, ()> {
    let program = Arc::clone(program);
    // one that does not hear it is ended by force
    Box::pin(async move { drop(program.stop(&CallContext::local()).await) })
}

impl<R: Runs, P: Programs> ProgramJob<R, P> {
    pub fn new(
        (programs, openers): (P, Openers),
        request: RequestOwned,
        runs: R,
        policy: Policy,
        timer: Arc<dyn Timer>,
        desk: Arc<Desk>,
    ) -> Self {
        Self {
            programs,
            openers,
            is_source: false,
            request,
            runs,
            deaths: Deaths::new(&policy),
            policy,
            timer,
            desk,
            earlier: Earlier::new(),
            broken: Vec::new(),
            made: Vec::new(),
            switch: None,
        }
    }

    /// Starts programs until one ends the job, or too many died.
    pub async fn run(mut self) -> Result<Ended, HostError> {
        loop {
            let desk = Arc::clone(&self.desk);
            let Some(started) = desk.unless_stopped(self.start()).await else {
                return Ok(self.ended(HowOwned::Cancelled));
            };
            let (program, begun) = started?;
            let remote = match begun {
                Ok(remote) => remote,
                Err(HostError::Program(error)) => {
                    let hangs = error.is::<Unanswered>();
                    let said = HostError::Program(error);
                    let fault = if hangs {
                        // killed as it is dropped: it would not hear that it shall end
                        drop(program);
                        told(&said)
                    } else {
                        fault(program, Some(&said)).await
                    };
                    // it had no item yet
                    match self.died(&Spot::of(&[], &StatusOwned::idle()), &fault) {
                        Some(how) => return Ok(self.ended(how)),
                        None => continue,
                    }
                }
                Err(error) => return Err(error),
            };
            if let Some(how) = self.work(program, remote).await? {
                return Ok(self.ended(how));
            }
        }
    }

    fn ended(&self, how: HowOwned) -> Ended {
        Ended { runs: self.made.clone(), how }
    }

    /// Whether a new start goes on where the last one stopped.
    fn goes_on(&self) -> bool {
        self.policy.recorded == Recorded::GoOn || self.is_live()
    }

    fn is_live(&self) -> bool {
        self.is_source || self.request.tracks.iter().any(|track| track.live)
    }

    /// Starts a program, and the job in it.
    async fn start(&mut self) -> Result<(PipelineProgram, Result<Remote<R>, HostError>), HostError> {
        let runs = self.runs.after(&[])?;
        let program = self.programs.start().await?;
        let terms = Terms {
            delay_max: self.policy.delay_max,
            patience: self.policy.patience,
            timer: Arc::clone(&self.timer),
            earlier: self.earlier.clone(),
            openers: self.openers.clone(),
        };
        let begun = Remote::begin_with(&program, &self.request, runs, terms).await;
        Ok((program, begun))
    }

    /// Lets the program work to its end. How the job ended, or None for another start.
    async fn work(&mut self, program: PipelineProgram, mut remote: Remote<R>) -> Result<Option<HowOwned>, HostError> {
        let run = remote.run_id();
        self.is_source = remote.is_source();
        let is_source = self.is_source;
        let has_opened = remote.has_opened();
        if !self.goes_on() {
            // the new one is made from the first item
            self.made.clear();
        }
        self.made.push(run);
        let made = self.made.clone();
        self.desk.tell(|view| {
            view.state = State::Runs;
            view.status = StatusOwned::idle();
            view.runs = made;
            view.is_source = is_source;
            view.opened = remote.opened();
        });
        let program = Arc::new(program);
        let mut status = StatusOwned::idle();
        let mut turn = self.serve(&program, &mut remote, &mut status).await;
        let is_stopped = self.desk.is_stopped();
        if matches!(turn, Turn::Fed(Ok(()) | Err(HostError::Program(_))))
            && let Err(error) = self.hear_last(&program, &mut remote, &mut status).await
        {
            turn = Turn::Fed(Err(error));
        }
        let opened = remote.opened();
        self.desk.tell(|view| view.opened = opened);
        let left = remote.into_left();
        // what waited for its answers is gone with the turn, so nothing else holds it
        let program = Arc::into_inner(program);
        let fault = match turn {
            Turn::Fed(Ok(())) => {
                if let Some(program) = program {
                    program.end().await;
                }
                return self.over(left).map(Some);
            }
            Turn::Forced => return cancelled(left).map(Some),
            // the program is killed as it is dropped
            Turn::Hung(_) | Turn::Fed(Err(HostError::Program(_))) if is_stopped => return cancelled(left).map(Some),
            Turn::Hung(fault) => {
                drop(program);
                fault
            }
            Turn::Fed(Err(error @ HostError::Program(_))) => match (&status.error, program) {
                (Some(said), _) => said.to_string(),
                (None, Some(program)) => fault(program, Some(&error)).await,
                (None, None) => told(&error),
            },
            Turn::Fed(Err(error)) => {
                // the first error is the one to tell
                drop(left.runs.end(left.writer, &why(&error)));
                return Err(error);
            }
        };
        let inputs = left.runs.inputs()?;
        left.runs.end(left.writer, &HowOwned::Failed(fault.clone()))?;
        let spot = if is_source { Spot::Source } else { Spot::of(&inputs, &status) };
        if has_opened {
            return Ok(Some(self.ends(&spot, "nothing is opened again without the person", &fault)));
        }
        let how = self.died(&spot, &fault);
        if how.is_none() && self.goes_on() {
            // what a source gives after a new start is always new
            self.earlier = if is_source { Earlier::new() } else { left.reached };
            self.runs = left.runs.after(&known(&inputs, &status))?;
        } else if how.is_none() {
            self.broken.push(run);
        }
        Ok(how)
    }

    /// The program ended the job itself.
    fn over(&mut self, left: Left<R>) -> Result<HowOwned, HostError> {
        left.runs.end(left.writer, &left.how)?;
        if left.how == HowOwned::Finished {
            // the whole one is there: those that broke have nothing more
            let mut stays = None;
            for run in self.broken.drain(..) {
                if let Err(error) = left.runs.take_back(run) {
                    stays = Some(error);
                }
            }
            if let Some(error) = stays {
                // the output is whole all the same
                let fault = format!("A broken run of the job could not be taken back: {}", told(&error.into()));
                self.desk.tell(|view| view.last_fault = Some(fault));
            }
            if !self.is_live() {
                self.desk.tell(|view| view.done = Some(Permille::new(1000)));
            }
        }
        Ok(left.how)
    }

    /// Counts a death of the program at `spot`. How the job ends, where it is not started again.
    fn died(&mut self, spot: &Spot, fault: &str) -> Option<HowOwned> {
        if let Some(end) = self.deaths.died(self.timer.now(), spot) {
            return Some(self.ends(spot, &end, fault));
        }
        self.desk.tell(|view| {
            view.last_fault = Some(fault.to_owned());
            view.status.working = None;
            view.state = State::Starts;
            view.restarts = view.restarts.saturating_add(1);
        });
        None
    }

    /// The program died at `spot` and is not started again: `end` says why.
    fn ends(&self, spot: &Spot, end: &str, fault: &str) -> HowOwned {
        let said = format!("{end}: {fault}");
        self.desk.tell(|view| {
            view.last_fault = Some(fault.to_owned());
            view.status.working = None;
            let error = PipelineErrorOwned::failed(said.clone());
            let error = if let Some(at) = spot.at() { error.at(at) } else { error };
            view.status.error = Some(error.shown());
        });
        HowOwned::Failed(said)
    }

    /// Feeds the program and does what the person asks of it, until its end.
    async fn serve(&mut self, program: &Arc<PipelineProgram>, remote: &mut Remote<R>, status: &mut StatusOwned) -> Turn {
        let mut beside = Beside {
            program: Arc::clone(program),
            pulse: Pulse::new(program, self.policy.patience, self.timer.now()),
            alarm: Alarm::new(Arc::clone(&self.timer)),
            switching: None,
            stopping: None,
        };
        let turn = poll_fn(|cx| self.poll(cx, &mut beside, remote, status)).await;
        // one that was not answered is for the next program, or hears that there is none
        if let Some((switch, _)) = beside.switching.take() {
            self.switch = Some(switch);
        }
        turn
    }

    fn poll(&mut self, cx: &mut Context<'_>, beside: &mut Beside, remote: &mut Remote<R>, status: &mut StatusOwned) -> Poll<Turn> {
        loop {
            self.poll_switches(cx, beside);
            if let Poll::Ready(fed) = remote.poll(cx) {
                return Poll::Ready(Turn::Fed(fed));
            }
            let now = beside.alarm.now();
            if let Some(new) = beside.pulse.poll(cx, now)
                && let Err(error) = self.hear(new, remote, status)
            {
                return Poll::Ready(Turn::Fed(Err(error)));
            }
            if self.desk.is_stopped() && beside.stopping.is_none() {
                // first, so that the source hears the end of it and puts out all that it read
                remote.stop_opened();
                beside.stopping = Some((Some(stopped(&beside.program)), now.saturating_add(STOP_MAX)));
            }
            if let Some((call, _)) = &mut beside.stopping
                && call.as_mut().is_some_and(|call| call.as_mut().poll(cx).is_ready())
            {
                *call = None;
            }
            let forced = beside.stopping.as_ref().map(|(_, at)| *at);
            if forced.is_some_and(|at| now >= at) {
                return Poll::Ready(Turn::Forced);
            }
            let asked = beside.pulse.wake_at();
            if let Some(hung) = beside.pulse.hangs(now) {
                return Poll::Ready(Turn::Hung(hung));
            }
            let wake_at = beside.pulse.wake_at();
            // a question that was asked just now is polled first
            if asked == wake_at && beside.alarm.poll_at(cx, first_of(wake_at, forced)).is_pending() {
                return Poll::Pending;
            }
        }
    }

    /// Hands the switches to the program, one after the other. Registers the task for the next order too.
    fn poll_switches(&mut self, cx: &mut Context<'_>, beside: &mut Beside) {
        // the desk is asked each time, so the task is woken also for a stop
        let mut next = if beside.switching.is_none() && self.switch.is_none() {
            self.desk.next_switch(cx)
        } else {
            self.desk.wake(cx);
            self.switch.take()
        };
        loop {
            if let Some(switch) = next.take() {
                let call = switched(&beside.program, switch.output, switch.on);
                beside.switching = Some((switch, call));
            }
            let Some((_, call)) = &mut beside.switching else { return };
            let Poll::Ready(answer) = call.as_mut().poll(cx) else { return };
            let Some((switch, _)) = beside.switching.take() else { return };
            if let Err(HostError::Program(_)) = answer {
                // the program is gone, and its feed tells so
                self.switch = Some(switch);
                return;
            }
            if answer.is_ok()
                && let Some(on) = self.request.on.get_mut(usize::from(switch.output))
            {
                *on = switch.on;
            }
            // who asked may have gone
            drop(switch.answer.send(answer));
            next = self.desk.next_switch(cx);
        }
    }

    /// Takes in what the program says of the job.
    fn hear(&mut self, new: StatusOwned, remote: &Remote<R>, status: &mut StatusOwned) -> Result<(), HostError> {
        new.check(&self.request).map_err(HostError::Module)?;
        remote.check_status(&new)?;
        *status = new.shown();
        // a lag that cannot be read is not known
        let behind = crate::lag::lag(&self.runs, status).ok().flatten();
        let shown = status.clone();
        let opened = remote.opened();
        self.desk.tell(|view| {
            view.status = shown;
            view.behind = behind;
            view.opened = opened;
        });
        self.runs.worked(&status.done)?;
        Ok(())
    }

    /// Asks a program whose feed is over for its last status. One that is dead or silent leaves the last one as it is.
    ///
    /// By `&mut`, so the task of the job can go to another thread though the runs are for one at a time.
    async fn hear_last(&mut self, program: &PipelineProgram, remote: &mut Remote<R>, status: &mut StatusOwned) -> Result<(), HostError> {
        let mut alarm = Alarm::new(Arc::clone(&self.timer));
        let until = alarm.now().saturating_add(STOP_MAX);
        let new = {
            let cx = CallContext::local();
            let mut asked = pin!(async {
                let mut statuses = program.status(&cx).await.ok()?;
                statuses.next().await?.ok()
            });
            poll_fn(|cx| match asked.as_mut().poll(cx) {
                Poll::Pending => alarm.poll_at(cx, Some(until)).map(|()| None),
                ready @ Poll::Ready(_) => ready,
            })
            .await
        };
        match new {
            Some(new) => self.hear(new, remote, status),
            None => Ok(()),
        }
    }
}

/// The positions of `status` that are ones of `inputs`.
fn known(inputs: &[Input], status: &StatusOwned) -> Vec<Position> {
    let is_known = |done: &&Position| {
        let of = |input: &Input| input.track == done.track && input.run == done.run && input.first_item <= done.next_item;
        inputs.iter().any(of)
    };
    status.done.iter().filter(is_known).copied().collect()
}

/// An error with its cause.
fn told(error: &HostError) -> String {
    match why(error) {
        HowOwned::Failed(text) => text,
        _ => error.to_string(),
    }
}

/// Ends a program that failed, and says why it did.
async fn fault(program: PipelineProgram, error: Option<&HostError>) -> String {
    let ended = program.end().await;
    match error {
        Some(error) => format!("{ended} ({})", told(error)),
        None => ended.to_string(),
    }
}

/// Closes the run of a job that the person ended by force.
fn cancelled<R: Runs>(left: Left<R>) -> Result<HowOwned, HostError> {
    left.runs.end(left.writer, &HowOwned::Cancelled)?;
    Ok(HowOwned::Cancelled)
}
