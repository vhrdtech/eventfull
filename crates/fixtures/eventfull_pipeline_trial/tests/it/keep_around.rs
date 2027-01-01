//! A job as a judge of its live inputs (CORE-277): its errors keep the data around them, whatever becomes of the job.
//!
//! The jobs in the app are polled by hand: one that is not polled is one that does not come on.
#![cfg(unix)]

use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use eventfull_core::{AroundWhat, KeepAround, KeepRule, KeepWindow, TrackId};
use eventfull_feed_api::HowOwned;
use eventfull_feed_store::StoreRuns;
use eventfull_pipeline::{Events, Info, Look, Module, NoSettings, Outputs, Pipeline, Port, Result, Severity, Tracks, failed};
use eventfull_pipeline_api::RequestOwned;
use eventfull_pipeline_host::{Ended, HostError, Job, JobHandle, Place, Policy};
use eventfull_pipeline_testkit::output;
use eventfull_store::{EventsChain, KeepNow, MemoryBound, Pressure, Store, StoreOptions};
use eventfull_time::{Tick, TickSpan};
use exact_units::{Bytes, Nanos};
use shrink_wrap::ArrayVec;

use eventfull_pipeline_trial::Number;

use crate::life::{Bench, Clock, Hand, Plan, Trials, hold_still, runtime};
use crate::live::{Live, Woken, request};

/// The name of each job as a judge.
const NAME: &str = "decoder";
/// The ticks between two items; a tick is 1 ns.
const PERIOD: i64 = 10;
/// The ticks that the rule keeps of the newest data. A piece of the track is as long, and the rule lets go of
/// 8 at once (`DROP_BATCH_PIECES`), so a recording has more pieces than that before anything goes.
const AGE: u64 = 5000;
/// The items of a recording of which the rule lets some go.
const LONG: i64 = 8000;
/// The ticks kept before and after an error.
const BEFORE: i64 = 1000;
const AFTER: i64 = 2000;
/// More than any judge here leaves waiting.
const WAIT: u64 = 16 << 20;
/// A number that is neither an error nor a warning, and those that are.
const GOOD: u16 = 1;
const WARNING: u16 = 5;
const ERROR: u16 = 7;
/// The number at which the decoder fails.
const FAILS: u16 = 13;

/// Puts its numbers out again, and says which are errors.
struct Decoder;

impl Pipeline for Decoder {
    type Settings = NoSettings;

    fn info() -> Info {
        let look = Look::line("{value}")
            .severity("value", "5", Severity::Warning)
            .severity("value", "7", Severity::Error);
        Info::new("decoder", "Decoder", "Says which numbers are errors.")
            .takes::<Number>("numbers", "Numbers")
            .gives::<Number>("decoded", "Decoded", look)
    }

    fn start(_settings: NoSettings, _tracks: &Tracks) -> Result<Self> {
        Ok(Self)
    }

    fn events(&mut self, _from: Port, items: Events<'_>, out: &mut Outputs) -> Result<()> {
        for item in items.read::<Number>() {
            if item.value.value == FAILS {
                return Err(failed("the test's failure"));
            }
            out.put(Port(0), item.start, &item.value)?;
        }
        Ok(())
    }
}

/// A rule with a window of [AGE], `wait` bytes that may wait for a judge, and data kept around errors where `keeps`.
fn rule(wait: u64, keeps: bool) -> KeepRule {
    let mut around = ArrayVec::new();
    if keeps {
        let margins = KeepAround {
            what: AroundWhat::Errors,
            before: Nanos::new(BEFORE.unsigned_abs()),
            after: Nanos::new(AFTER.unsigned_abs()),
        };
        around.push(margins).expect("a rule takes one");
    }
    let window = KeepWindow { age: Some(Nanos::new(AGE)), bytes: None };
    KeepRule {
        around,
        ..KeepRule::new(window, Bytes::new(wait), Bytes::new(WAIT))
    }
}

/// A recording under a rule.
struct Data {
    live: Live,
    /// How many items it has
    count: i64,
}

impl Data {
    fn new(rule: KeepRule) -> Self {
        let store = Store::memory(StoreOptions::deterministic(), MemoryBound::keeping(1 << 30, 1 << 29)).expect("a store in memory");
        let live = Live::new(Arc::new(store)).with_numbers(&["numbers"], EventsChain::Pieces);
        let data = Self { live, count: 0 };
        data.store().set_keep_rule(None, data.at(), rule).expect("a rule");
        data
    }

    fn store(&self) -> &Arc<Store> {
        &self.live.store
    }

    fn at(&self) -> (eventfull_core::RunId, TrackId) {
        let track = self.live.tracks.first().expect("the one track");
        (track.run, track.id)
    }

    fn runs(&self, into: &Arc<Store>) -> StoreRuns {
        self.live.runs(Pressure::Everything, into).with_judge_name(NAME)
    }

    /// Writes items up to the item `to`; those of `marked` have a number of their own.
    fn push_to(&mut self, to: i64, marked: &[(i64, u16)]) {
        for n in self.count..to {
            let value = marked.iter().find(|(at, _)| *at == n).map_or(GOOD, |(_, value)| *value);
            self.live.push(0, n * PERIOD, value);
        }
        self.count = to;
    }

    fn now(&self) -> KeepNow {
        self.store().keep_now(self.at()).expect("a track in pieces of its own")
    }

    /// The mark of the one judge.
    fn mark(&self) -> Option<Tick> {
        let judges = self.now().judges;
        assert_eq!(judges.len(), 1, "{judges:?}");
        judges.first().and_then(|judge| judge.mark)
    }

    /// The ticks kept, each stretch by itself, in order. None of them is in a hole.
    fn kept(&self) -> Vec<(i64, i64)> {
        let (run, track) = self.at();
        let state = self.store().run_state(run).expect("the run");
        let spans = state.keep.kept.values().filter(|kept| kept.held).flat_map(|kept| kept.spans.iter());
        let mut spans: Vec<TickSpan> = spans.map(|kept| kept.span).collect();
        spans.sort_unstable_by_key(|span| span.start());
        let holes = self.store().dropped_by_rules(run, track);
        for span in &spans {
            assert!(holes.iter().all(|hole| !hole.span.overlaps(*span)), "{span:?} is there: {holes:?}");
        }
        spans.iter().map(|span| (span.start().0, span.end().0)).collect()
    }

    /// Whether the rule let go of anything.
    fn lost_some(&self) -> bool {
        let (run, track) = self.at();
        !self.store().dropped_by_rules(run, track).is_empty()
    }
}

/// What is kept around an error at the item `n`.
fn around(n: i64) -> (i64, i64) {
    (n * PERIOD - BEFORE, n * PERIOD + AFTER)
}

type Working = dyn Future<Output = Result<Ended, HostError>>;

/// A job of the decoder in the app.
struct InApp {
    working: Pin<Box<Working>>,
    _handle: JobHandle,
    clock: Arc<Hand>,
}

impl InApp {
    /// Begins it over `data`, its output in the same store.
    fn begin(data: &Data) -> Self {
        let runs = data.runs(data.store());
        let module = Module::new("org.example.decoder", "Decoder", "1.0.0", "MIT").pipeline::<Decoder>();
        let asked = request("decoder", &runs, None);
        // the clock stands: nothing may wait for others
        let policy = Policy { delay_max: Duration::ZERO, ..Policy::default() };
        let (job, handle) = Job::new(Place::<Trials>::Linked(Arc::new(module)), asked, runs, policy);
        let clock = Arc::new(Hand::default());
        let job = job.with_timer(Arc::new(Clock(Arc::clone(&clock))));
        let mut begun = Self { working: Box::pin(job.run()), _handle: handle, clock };
        assert!(begun.go().is_none(), "the recording goes on");
        begun
    }

    /// Lets it work off all there is and say so. How it ended, once it has.
    fn go(&mut self) -> Option<Result<Ended, HostError>> {
        self.settle().or_else(|| {
            self.clock.advance(Duration::from_secs(1));
            self.settle()
        })
    }

    /// Polls it until it waits for something that no poll brings.
    fn settle(&mut self) -> Option<Result<Ended, HostError>> {
        let woken = Arc::new(Woken::default());
        let waker = Waker::from(Arc::clone(&woken));
        let mut cx = Context::from_waker(&waker);
        for _ in 0..10_000 {
            woken.0.store(false, Ordering::Relaxed);
            match self.working.as_mut().poll(&mut cx) {
                Poll::Ready(ended) => return Some(ended),
                Poll::Pending if woken.0.load(Ordering::Relaxed) => {}
                Poll::Pending => return None,
            }
        }
        panic!("the job is always woken and never done");
    }
}

/// An error keeps the data around it while all else goes; a warning keeps none. A job that ends well holds nothing any more.
#[test]
fn an_error_of_a_job_keeps_the_data_around_it() {
    let mut data = Data::new(rule(WAIT, true));
    let mut job = InApp::begin(&data);
    for to in (500..=LONG).step_by(500) {
        data.push_to(to, &[(1000, ERROR), (1700, WARNING)]);
        assert!(job.go().is_none(), "the recording goes on");
    }
    assert_eq!(data.kept(), [around(1000)]);
    assert!(data.lost_some(), "the window moved on");
    let behind = LONG * PERIOD - data.mark().expect("a mark").0;
    assert!((BEFORE..BEFORE + 10 * PERIOD).contains(&behind), "the margin before the next error: {behind}");

    data.push_to(8010, &[(8005, ERROR)]);
    data.live.close();
    let ended = job.go().expect("the recording ended").expect("the job runs");
    assert_eq!(ended.how, HowOwned::Finished);
    assert_eq!(data.kept(), [around(1000), around(8005)], "the last error too");
    assert!(data.now().judges.is_empty(), "nothing waits for it");
}

/// A job that is far behind loses nothing: the data waits for it, also past the window.
#[test]
fn data_waits_for_a_slow_job() {
    let mut data = Data::new(rule(WAIT, true));
    let mut job = InApp::begin(&data);
    data.push_to(LONG, &[(1000, ERROR)]);
    assert!(!data.lost_some(), "it was not looked at");
    assert!(data.now().waiting > Bytes::new(0), "and the state says so");
    assert!(job.go().is_none(), "the recording goes on");
    assert_eq!(data.kept(), [around(1000)]);
    data.push_to(8500, &[]);
    assert!(data.lost_some(), "the rest goes once it was looked at");
    assert_eq!(data.kept(), [around(1000)]);
}

/// A job that hangs holds as much as the rule lets it and no more. Given up, its judge is told as lost.
#[test]
fn a_job_that_hangs_holds_no_more_than_the_rule_allows() {
    let mut data = Data::new(rule(1, true));
    let mut job = InApp::begin(&data);
    data.push_to(500, &[]);
    assert!(job.go().is_none(), "the recording goes on");
    let mark = data.mark();
    data.push_to(LONG, &[]);
    assert!(data.now().unjudged > Bytes::new(0), "what went before it was looked at is counted");
    assert!(data.lost_some(), "the recording goes on without it");
    drop(job);
    assert_eq!(data.mark(), mark);
    assert!(data.now().judges.iter().all(|judge| judge.is_lost), "nobody is at work");
}

/// A job that fails for good has its errors named. Its place and its mark stay for the next of its name.
#[test]
fn a_job_that_fails_leaves_its_mark_to_the_next() {
    let mut data = Data::new(rule(WAIT, true));
    let mut job = InApp::begin(&data);
    data.push_to(500, &[(450, ERROR)]);
    assert!(job.go().is_none(), "the recording goes on");
    assert_eq!(data.kept(), [], "the next error may join it");
    data.push_to(600, &[(550, FAILS)]);
    let ended = job.go().expect("it failed").expect("the job runs");
    assert!(matches!(ended.how, HowOwned::Failed(_)), "{ended:?}");
    assert_eq!(data.kept(), [around(450)]);
    let judges = data.now().judges;
    assert!(judges.len() == 1 && judges.iter().all(|judge| judge.is_lost), "{judges:?}");

    let mark = data.mark();
    assert!(mark.is_some_and(|mark| mark <= Tick(450 * PERIOD - BEFORE)), "{mark:?}");
    let next = data.store().around_judge(data.at(), NAME).expect("a judge");
    assert_eq!((next.name(), next.mark()), (NAME, mark));
}

/// A rule that asks for nothing around errors keeps nothing, and the job is a judge all the same.
#[test]
fn a_rule_without_margins_keeps_nothing() {
    let mut data = Data::new(rule(WAIT, false));
    let mut job = InApp::begin(&data);
    for to in (500..=LONG).step_by(500) {
        data.push_to(to, &[(1000, ERROR)]);
        assert!(job.go().is_none(), "the recording goes on");
    }
    assert_eq!(data.kept(), []);
    assert!(data.lost_some(), "the window moved on");
    assert!(data.mark().is_some_and(|mark| mark > Tick(7900 * PERIOD)), "no margin holds it back");
}

/// A program that is killed: neither the error that it told last nor the one it had not come to is missed, and none is named
/// twice. The output goes into another store.
#[test]
fn a_killed_program_misses_no_error() {
    runtime().block_on(async {
        let mut data = Data::new(rule(WAIT, true));
        let into = output();
        let runs = data.runs(&into);
        let asked = RequestOwned { on: vec![true; 3], ..request("judge", &runs, None) };
        let plan = Plan { is_live: true, ..Plan::default() };
        let started = Arc::default();
        let place = Place::Program(Trials::new(Arc::clone(&started)));
        let mut bench = Bench::start_over(asked, plan, (runs, into), place, started);

        data.push_to(320, &[(310, ERROR)]);
        bench.worked(0, 320).await;
        assert_eq!(data.kept(), [], "the next error may join it");
        hold_still(&bench.process());
        data.push_to(640, &[(630, ERROR)]);
        bench.signal("KILL");
        bench.worked(1, 640).await;
        assert!(data.now().judges.iter().all(|judge| !judge.is_lost), "the same job is at work");
        for to in (1000..=LONG).step_by(1000) {
            data.push_to(to, &[]);
            bench.worked(1, to.unsigned_abs()).await;
        }
        data.live.close();
        let ended = bench.ended().await;

        assert_eq!((ended.how, ended.runs.len()), (HowOwned::Finished, 2));
        assert_eq!(data.kept(), [around(310), around(630)]);
        assert_eq!(data.now().around.named, 2);
        assert!(data.now().judges.is_empty(), "nothing waits for it");
    });
}
