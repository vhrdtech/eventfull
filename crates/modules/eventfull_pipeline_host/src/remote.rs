//! A pipeline in a program of its own.

use std::collections::BTreeMap;
use std::future::poll_fn;
use std::sync::Arc;
use std::task::{Context, Poll, ready};
use std::time::Duration;

use eventfull_feed::{Alarm, Begin, FeedReader, Pump, PumpError, Receiver, Runs, SendError, Sender, Source, Supply, Timer, go_on, wanted};
use eventfull_feed_api::{AttachOwned, AttachedOwned, HowOwned, Input, Limits, Next, Position, RunId};
use eventfull_module_host::TokioTimer;
use eventfull_module_host::feed::HostCarrier;
use eventfull_pipeline_api::{
    Breach, GivesOwned, PipelineErrorOwned, PipelineInfoOwned, PipelineModule, PlanOwned, PlannedOwned, RequestOwned, StatusOwned,
    TRACKS_OUT_MAX, What,
};
use eventfull_pipeline_client::PipelineProgram;
use eventfull_time::Tick;
use exact_units::Millis;
use wire_weaver::CallContext;
use wire_weaver::call::CallError;
use ww_tape::{ClockDefOwned, DescribeOwned, ItemNum, Segment, TrackDefOwned, TrackNum, api_root_id, track_key};

use crate::begun::Begun;
use crate::ends::{Earlier, Ends};
use crate::hand::Hand;
use crate::job::timer::within;
use crate::job::why;
use crate::{HostError, OpenView, Openers, Policy, same_tracks};

/// How long the output is still read after the link takes no more input: the program may have said its last already.
const REST_MAX: Duration = Duration::from_secs(5);

/// A job of a pipeline in a program of its own, which runs this job only.
pub struct Remote<R: Runs> {
    runs: R,
    sender: Sender<Counted<R::Source>>,
    reader: FeedReader<HostCarrier>,
    pump: Pump,
    /// What is open for a source
    hand: Option<Hand>,
    is_source: bool,
    writer: Ends<R::Writer>,
    plan: PlanOwned,
    run: RunId,
    /// The module took the end of the inputs, or takes no more
    sent: bool,
    /// The link took no more, and until when the output is read on
    lost: Option<(Duration, HostError)>,
    /// The end of the outputs is here
    received: bool,
    alarm: Alarm,
}

/// How a job is fed.
pub(crate) struct Terms {
    /// The longest a live item waits for others at each side
    pub delay_max: Duration,
    /// How long each call before the feed may take
    pub patience: Option<Duration>,
    pub timer: Arc<dyn Timer>,
    /// What the runs before hold already
    pub earlier: Earlier,
    /// What a source may have opened for it
    pub openers: Openers,
}

/// The inputs, and how far they were supplied: a pipeline can have worked off no more.
struct Counted<S> {
    source: S,
    /// The item after the last one, or after the last gap
    next: BTreeMap<TrackNum, ItemNum>,
    /// Of a bank of digital signals, up to where it is known
    known_to: BTreeMap<TrackNum, Tick>,
}

impl<S> Counted<S> {
    fn new(source: S, inputs: &[Input]) -> Self {
        let next = inputs.iter().map(|input| (input.track, input.first_item)).collect();
        Self { source, next, known_to: BTreeMap::new() }
    }

    fn reach(&mut self, track: TrackNum, item: ItemNum) {
        let next = self.next.entry(track).or_insert(item);
        *next = item.max(*next);
    }

    fn is_known(&mut self, track: TrackNum, until: Tick) {
        let known_to = self.known_to.entry(track).or_insert(until);
        *known_to = until.max(*known_to);
    }

    /// Whether `status` tells only of items that were supplied.
    fn check(&self, status: &StatusOwned) -> Result<(), Breach> {
        let was_there = |track, item| self.next.get(&track).is_some_and(|next| item <= *next);
        let was_known = |track, until: Tick| self.known_to.get(&track).is_some_and(|known_to| until <= *known_to);
        let right = |done: &Position| was_there(done.track, done.next_item) && done.known_to.is_none_or(|to| was_known(done.track, to));
        let right = status.done.iter().all(right);
        if right { Ok(()) } else { Err(Breach::NoPlace(What::Position)) }
    }
}

impl<S: Source> Source for Counted<S> {
    type Error = S::Error;

    fn begin(&mut self, begin: &Begin) -> Result<(), S::Error> {
        self.source.begin(begin)
    }

    fn poll_next(&mut self, cx: &mut Context<'_>, now: Duration) -> Poll<Result<Option<Supply>, S::Error>> {
        let supplied = ready!(self.source.poll_next(cx, now))?;
        match &supplied {
            Some(Supply::Block(block)) => {
                self.reach(block.track, block.next_item);
                if let Some(known_to) = block.known_to {
                    self.is_known(block.track, known_to);
                }
            }
            Some(Supply::Gap(gap)) => self.reach(gap.track, gap.first_item.checked_add(gap.items).unwrap_or(gap.first_item)),
            Some(Supply::End(end)) => self.reach(end.track, end.items),
            Some(Supply::Mark(mark)) => self.is_known(mark.track, mark.until),
            Some(Supply::Define(_) | Supply::Late(_)) | None => {}
        }
        Poll::Ready(Ok(supplied))
    }

    fn wake_at(&self) -> Option<Duration> {
        self.source.wake_at()
    }

    fn taken(&mut self, next: Next) {
        self.source.taken(next);
    }
}

/// The tracks that a job may put out: those of its plan as they were planned, and where the plan leaves it open further
/// ones of an output of items, told apart by their dimensions.
pub(crate) struct Allowed {
    info: PipelineInfoOwned,
    request: RequestOwned,
    /// More than those planned may come
    more: bool,
    /// The clocks of a source; None for a pipeline, which has those of its inputs
    clocks: Option<Vec<ClockDefOwned>>,
    known: BTreeMap<TrackNum, TrackDefOwned>,
}

impl Allowed {
    fn new(info: PipelineInfoOwned, request: RequestOwned, plan: &PlanOwned) -> Self {
        let known = plan.tracks.iter().map(|track| (track.def.number, once(&track.def))).collect();
        let clocks = info.source.is_some().then(|| plan.clocks.clone());
        Self { info, request, more: plan.more, clocks, known }
    }

    /// Whether `definition` may come: of a source only the clocks it planned, and maps between them.
    pub fn check(&mut self, definition: &DescribeOwned) -> Result<(), Breach> {
        match (definition, &self.clocks) {
            (DescribeOwned::Track(def), _) => self.check_track(def),
            (DescribeOwned::Clock(def), Some(clocks)) => match clocks.iter().find(|clock| clock.number == def.number) {
                Some(planned) if planned == def => Ok(()),
                Some(_) => Err(Breach::Unfit(What::Clock)),
                None => Err(Breach::NoPlace(What::Clock)),
            },
            (DescribeOwned::Map(map), Some(clocks)) => {
                let is_planned = |number| clocks.iter().any(|clock| clock.number == number);
                if is_planned(map.from) && is_planned(map.to) {
                    Ok(())
                } else {
                    Err(Breach::NoPlace(What::Clock))
                }
            }
            _ => Ok(()),
        }
    }

    /// Whether the track `def` may come.
    pub fn check_track(&mut self, def: &TrackDefOwned) -> Result<(), Breach> {
        let def = once(def);
        if let Some(known) = self.known.get(&def.number) {
            return if *known == def { Ok(()) } else { Err(Breach::Unfit(What::Track)) };
        }
        let key = |name: &str| track_key(api_root_id(&self.info.id), &[Segment::Name(name)]);
        let mut outputs = (0..).zip(&self.info.outputs);
        let output = outputs.find(|(_, port)| self.more && matches!(port.gives, GivesOwned::Events(_)) && key(&port.name) == def.key);
        let (output, _) = output.ok_or(Breach::NoPlace(What::Track))?;
        let is_same = |known: &TrackDefOwned| known.key == def.key && known.dimensions == def.dimensions;
        if def.dimensions.is_empty() || self.known.values().any(is_same) {
            return Err(Breach::Twice(What::Track));
        }
        if self.known.len() >= TRACKS_OUT_MAX {
            return Err(Breach::TooMany { what: What::Track, max: TRACKS_OUT_MAX });
        }
        let further = PlannedOwned { output, def };
        further.check(&self.info, &self.request)?;
        self.known.insert(further.def.number, further.def);
        Ok(())
    }
}

/// `def` without the mark that its run defines it a second time.
fn once(def: &TrackDefOwned) -> TrackDefOwned {
    TrackDefOwned { defined_twice: false, ..def.clone() }
}

/// What a job leaves.
pub(crate) struct Left<R: Runs> {
    pub runs: R,
    pub writer: R::Writer,
    /// How the outputs ended; finished when they did not
    pub how: HowOwned,
    /// How far the outputs came
    pub reached: Earlier,
}

/// `delay` as the contract has it, to the whole millisecond below.
fn millis(delay: Duration) -> Millis<u32> {
    Millis::new(u32::try_from(delay.as_millis()).unwrap_or(u32::MAX))
}

/// The attach of a job: the module's side of the feed.
fn attach_of(inputs: Vec<Input>, output: RunId, delay_max: Duration) -> AttachOwned {
    AttachOwned {
        number: 1,
        inputs,
        output,
        go_on: Vec::new(),
        limits: Limits::DEFAULT,
        delay_max: millis(delay_max),
    }
}

/// How the app's side of the feed begins after `answer`.
fn begin_of(inputs: &[Input], answer: &AttachedOwned, delay_max: Duration) -> Result<Begin, HostError> {
    Ok(Begin {
        go_on: go_on(inputs, answer).map_err(|e| HostError::Program(Box::new(e)))?,
        limits: answer.limits,
        delay_max,
        wanted: wanted(inputs, answer).map_err(|e| HostError::Program(Box::new(e)))?,
    })
}

impl<R: Runs> Remote<R> {
    /// Begins the job `request` in `program` over `runs`.
    ///
    /// # Errors
    ///
    /// The pipeline refuses the tracks or the settings, the program does not answer, or the runs cannot be used. Also a source
    /// for which something is opened: [Job::with_openers](crate::Job::with_openers) is for that.
    ///
    /// # Panics
    ///
    /// Outside a tokio runtime with its time on.
    pub async fn begin(program: &PipelineProgram, request: &RequestOwned, runs: R) -> Result<Self, HostError> {
        let terms = Terms {
            delay_max: Policy::default().delay_max,
            patience: Policy::default().patience,
            timer: Arc::new(TokioTimer::start()),
            earlier: Earlier::new(),
            openers: Openers::default(),
        };
        Self::begin_with(program, request, runs, terms).await
    }

    /// The same on `terms`. No run is left after an error. A program that answered too late is of no more use.
    pub(crate) async fn begin_with(program: &PipelineProgram, request: &RequestOwned, runs: R, terms: Terms) -> Result<Self, HostError> {
        same_tracks(request, &runs)?;
        let cx = CallContext::local();
        let (timer, patience) = (&terms.timer, terms.patience);
        let described = async { program.describe(&cx, request.pipeline.clone(), request.settings.clone()).await.map_err(failed) };
        let mut listed = within(timer, patience, described).await?;
        let info = listed.pipelines.pop().ok_or(PipelineErrorOwned::NoEntry)?;
        let started = async { program.start(&cx, request.clone()).await.map_err(failed) };
        let plan = within(timer, patience, started).await?;
        plan.check(&info, request).map_err(HostError::Module)?;
        let to_open = terms.openers.check(&info, request, |opener| program.program().may_open(opener))?;
        let sink = if to_open.is_empty() {
            None
        } else {
            let opened = async { program.hand_over().await.map_err(|e| HostError::Program(Box::new(e))) };
            Some(Box::pin(within(timer, patience, opened)).await?)
        };
        let inputs = runs.inputs()?;
        let source = Counted::new(runs.source()?, &inputs);
        let begun = Begun::new(runs, (&info, &plan))?;
        let run = begun.run;
        let attach = attach_of(inputs.clone(), run, terms.delay_max);
        let attached = async { Box::pin(program.attach(&cx, attach)).await.map_err(|e| HostError::Program(Box::new(e))) };
        let (answer, carrier) = within(timer, patience, attached).await?;
        let mut sender = Sender::new(source);
        let begin = begin_of(&inputs, &answer, terms.delay_max)?;
        sender.begin(&begin).map_err(|e| HostError::Items(Box::new(e)))?;
        let (runs, writer) = begun.keep();
        let mut receiver = Receiver::new(Limits::DEFAULT);
        let input_runs: Vec<RunId> = inputs.iter().map(|input| input.run).collect();
        receiver.begin_output(run, &input_runs);
        // last: all else is ready, so nobody is asked for a password in vain
        let hand = sink.map(|sink| Hand::new(terms.openers.open(to_open, &plan), sink));
        Ok(Self {
            runs,
            hand,
            is_source: info.source.is_some(),
            sender,
            reader: FeedReader::new(carrier, receiver),
            pump: Pump::default(),
            writer: Ends::new(writer, terms.earlier).only(Allowed::new(info, request.clone(), &plan)),
            plan,
            run,
            sent: false,
            lost: None,
            received: false,
            alarm: Alarm::new(terms.timer),
        })
    }

    /// The tracks that come out.
    pub fn plan(&self) -> &PlanOwned {
        &self.plan
    }

    /// The run that comes out.
    pub fn run_id(&self) -> RunId {
        self.run
    }

    /// Whether it is a source.
    pub(crate) fn is_source(&self) -> bool {
        self.is_source
    }

    /// Whether something is open for it, or was.
    pub(crate) fn has_opened(&self) -> bool {
        self.hand.is_some()
    }

    /// What is open for it.
    pub(crate) fn opened(&self) -> Vec<OpenView> {
        self.hand.as_ref().map(|hand| hand.shown().view()).unwrap_or_default()
    }

    /// Ends what is open for it: the source gets the rest and ends too, once its program is told to stop.
    pub(crate) fn stop_opened(&mut self) {
        if let Some(hand) = &mut self.hand {
            hand.stop();
        }
    }

    /// Runs the job to its end. The program answers status, switch and stop meanwhile.
    ///
    /// # Errors
    ///
    /// The feed broke, or the runs failed. What came until then is kept, in a run cut short.
    pub async fn run(mut self) -> Result<HowOwned, HostError> {
        let fed = poll_fn(|cx| self.poll(cx)).await;
        let Left { runs, writer, how, .. } = self.into_left();
        match fed {
            Ok(()) => {
                runs.end(writer, &how)?;
                Ok(how)
            }
            Err(error) => {
                // the first error is the one to tell
                drop(runs.end(writer, &why(&error)));
                Err(error)
            }
        }
    }

    /// The runs and the writer, whose run is still open.
    pub(crate) fn into_left(mut self) -> Left<R> {
        // a writer that takes no more says so again as its run is closed
        drop(self.writer.break_off());
        let (writer, how, reached) = self.writer.into_parts();
        Left { runs: self.runs, writer, how, reached }
    }

    /// Checks that `status` tells only of items that the program was sent.
    pub(crate) fn check_status(&self, status: &StatusOwned) -> Result<(), HostError> {
        self.sender.source().check(status).map_err(HostError::Module)
    }

    /// Feeds the program, and writes what comes back; ready once every output has ended.
    ///
    /// A link that breaks is told only once all that came over it before is written.
    pub(crate) fn poll(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), HostError>> {
        loop {
            let now = self.alarm.now();
            if let Some(hand) = &mut self.hand {
                hand.poll(cx);
            }
            if !self.sent
                && let Poll::Ready(sent) = self.sender.poll_send(cx, now, self.reader.carrier_mut())
            {
                self.sent = true;
                match sent {
                    Ok(()) => {}
                    // a pipeline that failed or was stopped takes no more, and the end of its outputs says why
                    Err(e @ (SendError::Broken(_) | SendError::Stopped)) => {
                        self.lost = Some((now.saturating_add(REST_MAX), HostError::Program(Box::new(e))));
                    }
                    // the app's own items
                    Err(e @ (SendError::Source(_) | SendError::Supply(_))) => return Poll::Ready(Err(HostError::Items(Box::new(e)))),
                }
            }
            let received = if self.received {
                Poll::Pending
            } else {
                self.pump.poll(cx, &mut self.reader, &mut self.writer)
            };
            if let Some(breach) = self.writer.breach() {
                return Poll::Ready(Err(HostError::Module(breach)));
            }
            if let Poll::Ready(received) = received {
                received.map_err(|e| match e {
                    PumpError::Read(e) => HostError::Program(Box::new(e)),
                    PumpError::Write(e) => HostError::Items(Box::new(e)),
                })?;
                self.received = true;
            }
            // the pipeline may end before its input does
            if self.received {
                return Poll::Ready(Ok(()));
            }
            let until = self.lost.as_ref().map(|(until, _)| *until);
            if until.is_some_and(|until| now >= until)
                && let Some((_, error)) = self.lost.take()
            {
                return Poll::Ready(Err(error));
            }
            let at = if self.sent { until } else { self.sender.wake_at() };
            ready!(self.alarm.poll_at(cx, at));
        }
    }
}

/// A call that the pipeline refused, or that failed.
pub(crate) fn failed(error: CallError<PipelineErrorOwned>) -> HostError {
    match error.into_api() {
        Ok(refused) => HostError::Pipeline(refused.shown()),
        Err(failed) => HostError::Program(Box::new(failed)),
    }
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;

    use eventfull_feed_api::{EndOwned, Gap, GapCause, Position};
    use ww_tape::DimensionOwned;

    use super::*;
    use crate::linked::tests::opening;

    const RUN: RunId = RunId { record: [1; 16], nonce: 1 };
    const TRACK: TrackNum = TrackNum::new(11);

    /// Supplies these, the last first.
    struct Given(Vec<Supply>);

    impl Source for Given {
        type Error = Infallible;

        fn begin(&mut self, _: &Begin) -> Result<(), Infallible> {
            Ok(())
        }
        fn poll_next(&mut self, _: &mut Context<'_>, _: Duration) -> Poll<Result<Option<Supply>, Infallible>> {
            Poll::Ready(Ok(self.0.pop()))
        }
        fn wake_at(&self) -> Option<Duration> {
            None
        }
        fn taken(&mut self, _: Next) {}
    }

    #[test]
    fn a_status_past_what_was_supplied_breaks_the_contract() {
        let done = |item| StatusOwned {
            done: vec![Position {
                track: TRACK,
                run: RUN,
                next_item: ItemNum::new(item),
                known_to: None,
            }],
            ..StatusOwned::idle()
        };
        let input = Input {
            track: TRACK,
            run: RUN,
            first_item: ItemNum::new(5),
            by_module: false,
        };
        let gap = Gap {
            track: TRACK,
            first_item: ItemNum::new(5),
            items: 3,
            cause: GapCause::Removed,
        };
        let end = EndOwned { track: TRACK, items: ItemNum::new(20), how: HowOwned::Finished };
        let mut source = Counted::new(Given(vec![Supply::End(end), Supply::Gap(gap)]), &[input]);
        let mut cx = Context::from_waker(std::task::Waker::noop());
        for (reached, beyond) in [(5, 6), (8, 9), (20, u64::MAX)] {
            assert_eq!(source.check(&done(reached)), Ok(()));
            assert_eq!(source.check(&done(beyond)), Err(Breach::NoPlace(What::Position)), "only {reached} were supplied");
            assert!(source.poll_next(&mut cx, Duration::ZERO).is_ready());
        }
    }

    #[test]
    fn only_planned_tracks_and_those_left_open_may_come() {
        let (module, request) = opening();
        let job = module.start(&request).expect("a job");
        let (info, plan) = (job.info().clone(), job.plan().clone());
        let planned = plan.tracks.first().expect("the second output is planned").def.clone();
        let address = |value: &str| vec![DimensionOwned { name: "address".to_owned(), value: value.to_owned() }];
        let further = |number, value: &str| TrackDefOwned {
            number: TrackNum::new(number),
            key: track_key(api_root_id(&info.id), &[Segment::Name("opened")]),
            dimensions: address(value),
            label: format!("Opened {value}"),
            ..planned.clone()
        };

        let mut allowed = Allowed::new(info.clone(), request.clone(), &plan);
        assert_eq!(allowed.check_track(&planned), Ok(()));
        assert_eq!(allowed.check_track(&further(8, "0x68")), Ok(()), "the plan leaves it open");
        assert_eq!(allowed.check_track(&further(8, "0x68")), Ok(()), "the same again");
        assert_eq!(allowed.check_track(&further(9, "0x69")), Ok(()));

        let unfit = Err(Breach::Unfit(What::Track));
        let renamed = TrackDefOwned { label: "Other".to_owned(), ..planned.clone() };
        assert_eq!(allowed.check_track(&renamed), unfit, "it was planned otherwise");
        assert_eq!(allowed.check_track(&further(9, "0x70")), unfit, "it came otherwise");
        let owned = TrackDefOwned { owner: [1; 32], ..further(10, "0x71") };
        assert_eq!(allowed.check_track(&owned), unfit, "a further one is checked as a planned one is");
        assert_eq!(allowed.check_track(&further(10, "0x68")), Err(Breach::Twice(What::Track)));
        let nameless = TrackDefOwned { dimensions: Vec::new(), ..further(10, "") };
        assert_eq!(allowed.check_track(&nameless), Err(Breach::Twice(What::Track)), "nothing tells it apart");
        let nowhere = Err(Breach::NoPlace(What::Track));
        let foreign = TrackDefOwned {
            key: track_key(1, &[Segment::Name("opened")]),
            ..further(10, "0x71")
        };
        assert_eq!(allowed.check_track(&foreign), nowhere, "of no output");

        let closed = PlanOwned { more: false, ..plan };
        assert_eq!(Allowed::new(info.clone(), request.clone(), &closed).check_track(&further(8, "0x68")), nowhere);
    }

    #[test]
    fn both_sides_of_the_feed_get_the_delay_of_the_policy() {
        let output = RunId { record: [1; 16], nonce: 1 };
        let delay_max = Duration::from_micros(7_900);
        let answer = AttachedOwned { go_on: Vec::new(), limits: Limits::DEFAULT, wanted: vec![] };
        assert_eq!(attach_of(Vec::new(), output, delay_max).delay_max, Millis::new(7), "the module waits no longer");
        assert_eq!(begin_of(&[], &answer, delay_max).expect("it begins").delay_max, delay_max);
    }
}
