//! One job over all its starts: programs that die, hang or are stopped, and a panic in the app.
//!
//! No test waits for a time: the clock of a job is moved by hand, and each step follows something the job said.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use eventfull_feed::{Begin, RunTrack, Runs, RunsError, Source, Supply};
use eventfull_feed_api::{HowOwned, Input, Position, RunId};
use eventfull_feed_store::StoreRuns;
use eventfull_module_host::{AllowList, Grants, ModuleFile, PersonsAct, Relay, Starter, read_module};
use eventfull_pipeline_api::{At, PipelineErrorOwned, RequestOwned};
use eventfull_pipeline_client::PipelineProgram;
use eventfull_pipeline_host::{Ended, HostError, Job, JobHandle, Place, Policy, Programs, Sleeping, State, Timer, View};
use eventfull_pipeline_testkit::{Outcome, Recording, Tape, held, job, linked, output, stored};
use eventfull_pipeline_trial::{EXTRA, Number, TrialSettings, module, seen};
use eventfull_store::Store;
use eventfull_time::Tick;
use exact_units::{Bytes, Permille};
use futures_lite::future::or;
use tempfile::TempDir;
use tokio::runtime::Runtime;
use tokio::task::JoinHandle;
use ww_tape::{ItemNum, TrackNum};

use crate::PROGRAM;

/// Items of a chunk of a [Tape]: a job gets them block by block.
const CHUNK: u64 = 64;
/// The items of the recording.
const ITEMS: u16 = 1000;
/// The number whose batch goes wrong, and the first item of that batch.
const WRONG: u16 = 400;
const WRONG_FIRST: u64 = 384;

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A clock that stands until the test moves it.
#[derive(Default)]
struct Hand(Mutex<Time>);

#[derive(Default)]
struct Time {
    now: Duration,
    /// Who sleeps, by a number of its own
    sleepers: BTreeMap<u64, (Duration, Waker)>,
    next: u64,
    /// Who waits for a sleeper
    watcher: Option<Waker>,
}

/// One sleep, forgotten when it is dropped.
struct Sleep {
    clock: Arc<Hand>,
    number: u64,
    at: Duration,
}

impl Future for Sleep {
    type Output = ();

    fn poll(self: std::pin::Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let mut time = lock(&self.clock.0);
        if time.now >= self.at {
            return Poll::Ready(());
        }
        time.sleepers.insert(self.number, (self.at, cx.waker().clone()));
        let watcher = time.watcher.take();
        drop(time);
        watcher.into_iter().for_each(Waker::wake);
        Poll::Pending
    }
}

impl Drop for Sleep {
    fn drop(&mut self) {
        lock(&self.clock.0).sleepers.remove(&self.number);
    }
}

/// The clock as a job has it.
struct Clock(Arc<Hand>);

impl Timer for Clock {
    fn now(&self) -> Duration {
        lock(&self.0.0).now
    }

    fn sleep_until(&self, at: Duration) -> Sleeping {
        let mut time = lock(&self.0.0);
        time.next += 1;
        Box::pin(Sleep { clock: Arc::clone(&self.0), number: time.next, at })
    }
}

impl Hand {
    fn set(&self, now: Duration) {
        let mut time = lock(&self.0);
        time.now = time.now.max(now);
        let now = time.now;
        let due: Vec<Waker> = time.sleepers.values().filter(|(at, _)| *at <= now).map(|(_, waker)| waker.clone()).collect();
        drop(time);
        due.into_iter().for_each(Waker::wake);
    }

    fn advance(&self, by: Duration) {
        let now = lock(&self.0).now;
        self.set(now + by);
    }

    /// Moves to the next time that somebody waits for, once somebody does.
    async fn pass(&self) {
        let at = std::future::poll_fn(|cx| {
            let mut time = lock(&self.0);
            let next = time.sleepers.values().map(|(at, _)| *at).filter(|at| *at > time.now).min();
            if next.is_none() {
                time.watcher = Some(cx.waker().clone());
            }
            next.map_or(Poll::Pending, Poll::Ready)
        });
        self.set(at.await);
    }
}

/// What the runs of a job were asked for.
#[derive(Default)]
struct Asked {
    /// The item at which the inputs stand still, at each start; a start past them has no gate
    gates: Vec<u64>,
    sources: usize,
    /// What each start of the feed may let an item wait
    delays: Vec<Duration>,
    begun: Vec<RunId>,
    ended: Vec<HowOwned>,
    taken_back: Vec<RunId>,
}

type StoreSource = <StoreRuns as Runs>::Source;

/// The runs of a store, which note what a job asks of them.
struct Noted {
    runs: StoreRuns,
    is_live: bool,
    asked: Arc<Mutex<Asked>>,
}

/// Inputs that stand still at an item, so a program dies at a place that the test knows.
struct Gated {
    source: StoreSource,
    gate: Option<u64>,
    given: u64,
    asked: Arc<Mutex<Asked>>,
}

impl Source for Gated {
    type Error = <StoreSource as Source>::Error;

    fn begin(&mut self, begin: &Begin) -> Result<(), Self::Error> {
        lock(&self.asked).delays.push(begin.delay_max);
        self.source.begin(begin)
    }

    fn poll_next(&mut self, cx: &mut Context<'_>, now: Duration) -> Poll<Result<Option<Supply>, Self::Error>> {
        if self.gate.is_some_and(|gate| self.given >= gate) {
            // it never opens: the program dies, or the job is stopped
            return Poll::Pending;
        }
        let supplied = self.source.poll_next(cx, now);
        if let Poll::Ready(Ok(Some(Supply::Block(block)))) = &supplied {
            self.given = block.next_item.get();
        }
        supplied
    }

    fn wake_at(&self) -> Option<Duration> {
        self.source.wake_at()
    }

    fn taken(&mut self, track: TrackNum, next_item: ItemNum) {
        self.source.taken(track, next_item);
    }
}

impl Runs for Noted {
    type Source = Gated;
    type Reader = <StoreRuns as Runs>::Reader;
    type Writer = <StoreRuns as Runs>::Writer;

    fn tracks(&self) -> Result<Vec<RunTrack>, RunsError> {
        let tracks = self.runs.tracks()?;
        Ok(tracks.into_iter().map(|track| RunTrack { live: self.is_live, ..track }).collect())
    }

    fn inputs(&self) -> Result<Vec<Input>, RunsError> {
        self.runs.inputs()
    }

    fn source(&self) -> Result<Gated, RunsError> {
        let source = self.runs.source()?;
        let mut asked = lock(&self.asked);
        let gate = asked.gates.get(asked.sources).copied();
        asked.sources += 1;
        Ok(Gated { source, gate, given: 0, asked: Arc::clone(&self.asked) })
    }

    fn reader(&self) -> Result<Self::Reader, RunsError> {
        self.runs.reader()
    }

    fn begin(&self) -> Result<(RunId, Self::Writer), RunsError> {
        let (run, writer) = self.runs.begin()?;
        lock(&self.asked).begun.push(run);
        Ok((run, writer))
    }

    fn end(&self, writer: Self::Writer, how: &HowOwned) -> Result<(), RunsError> {
        lock(&self.asked).ended.push(how.clone());
        self.runs.end(writer, how)
    }

    fn after(&self, done: &[Position]) -> Result<Self, RunsError> {
        Ok(Self {
            runs: self.runs.after(done)?,
            is_live: self.is_live,
            asked: Arc::clone(&self.asked),
        })
    }

    fn newest(&self) -> Result<Vec<(TrackNum, Tick)>, RunsError> {
        self.runs.newest()
    }

    fn replace(&self, old: RunId, new: RunId) -> Result<(), RunsError> {
        self.runs.replace(old, new)
    }

    fn take_back(&self, run: RunId) -> Result<(), RunsError> {
        // only noted: the test still looks into it
        lock(&self.asked).taken_back.push(run);
        Ok(())
    }

    fn left_over(&self) -> Result<Vec<RunId>, RunsError> {
        self.runs.left_over()
    }
}

/// Starts the trial module as an app does, and notes the id of each process.
struct Trials {
    list: AllowList,
    file: ModuleFile,
    starter: Starter,
    started: Arc<Mutex<Vec<String>>>,
    _folders: [TempDir; 2],
}

impl Trials {
    fn new(started: Arc<Mutex<Vec<String>>>) -> Self {
        let folder = || tempfile::tempdir().expect("a temporary folder");
        let (modules, work) = (folder(), folder());
        let name = Path::new(PROGRAM.module).file_name().expect("a program has a name");
        let installed = modules.path().join(name);
        std::fs::copy(PROGRAM.module, &installed).expect("a copy of the program");
        let written = Command::new(&installed).arg("--shape").status().expect("the program runs");
        assert!(written.success(), "--shape: {written}");
        let file = read_module(&installed).unwrap_or_else(|e| panic!("the shape file: {e}"));
        let mut list = AllowList::default();
        let grants = Grants { unprotected: true, ..Grants::default() };
        list.allow(PersonsAct::by_the_person(), &file, grants).expect("the person may allow it");
        let starter = Starter {
            relay: Relay { program: PROGRAM.relay.into(), command: "relay".into() },
            work: work.path().to_owned(),
            memory_default: Bytes::new(1 << 30),
            memory_max: Bytes::new(1 << 30),
            start_max: Starter::START_MAX,
        };
        Self { list, file, starter, started, _folders: [modules, work] }
    }
}

impl Programs for Trials {
    async fn start(&mut self) -> Result<PipelineProgram, HostError> {
        let started = PipelineProgram::start(&self.list, &self.file, &self.starter).await;
        let program = started.map_err(|e| HostError::Program(Box::new(e)))?;
        lock(&self.started).push(process(&program));
        Ok(program)
    }
}

/// The id of the process of `program`, which only its text for a developer has.
fn process(program: &PipelineProgram) -> String {
    let text = format!("{:?}", program.program());
    let (_, id) = text.split_once("id: ").expect("the text has the id");
    let id: String = id.chars().skip_while(|c| !c.is_ascii_digit()).take_while(char::is_ascii_digit).collect();
    assert!(!id.is_empty(), "the text has the id: {text}");
    id
}

/// Programs that never come up.
struct Stuck;

impl Programs for Stuck {
    async fn start(&mut self) -> Result<PipelineProgram, HostError> {
        std::future::pending().await
    }
}

/// A job at work, and all that the test sees and moves.
struct Bench {
    handle: JobHandle,
    working: JoinHandle<Result<Ended, HostError>>,
    clock: Arc<Hand>,
    asked: Arc<Mutex<Asked>>,
    started: Arc<Mutex<Vec<String>>>,
    into: Arc<Store>,
}

/// What a job works on, and how.
struct Plan {
    settings: TrialSettings,
    on: [bool; 2],
    is_live: bool,
    gates: Vec<u64>,
    policy: Policy,
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            settings: TrialSettings::default(),
            on: [true, false],
            is_live: false,
            gates: Vec::new(),
            // the clock stands: nothing may wait for others
            policy: Policy { delay_max: Duration::ZERO, ..Policy::default() },
        }
    }
}

fn numbers() -> Recording {
    let number = |n: u16| (Tick(i64::from(n) * 10), Number { value: n });
    Tape::new().items("numbers", (1..=ITEMS).map(number)).closed()
}

fn request(plan: &Plan, tape: &Recording) -> RequestOwned {
    let mut request = job("trial", &plan.settings, (tape, &[1, 0]), &plan.on);
    for track in &mut request.tracks {
        track.live = plan.is_live;
    }
    request
}

impl Bench {
    /// Starts the job of `plan` over `tape` at `place`, on the runtime that this runs in.
    fn start<P: Programs>(plan: Plan, tape: &Recording, place: Place<P>, started: Arc<Mutex<Vec<String>>>) -> Self {
        let (into, clock) = (output(), Arc::new(Hand::default()));
        let request = request(&plan, tape);
        let asked = Arc::new(Mutex::new(Asked { gates: plan.gates, ..Asked::default() }));
        let runs = Noted {
            runs: tape.runs(&into),
            is_live: plan.is_live,
            asked: Arc::clone(&asked),
        };
        let (job, handle) = Job::new(place, request, runs, plan.policy);
        let job = job.with_timer(Arc::new(Clock(Arc::clone(&clock))));
        let working = tokio::spawn(job.run());
        Self { handle, working, clock, asked, started, into }
    }

    fn in_programs(plan: Plan, tape: &Recording) -> Self {
        let started = Arc::default();
        Self::start(plan, tape, Place::Program(Trials::new(Arc::clone(&started))), started)
    }

    /// Waits until the job was started again `restarts` times and the first `item` items are worked off for good.
    async fn worked(&self, restarts: u32, item: u64) -> View {
        let is_there = |view: &View| view.restarts == restarts && view.state == State::Runs && done(view) == item;
        let view = self.handle.wait_for(is_there).await;
        assert!(is_there(&view), "it is over before: {view:?}");
        view
    }

    /// Waits until the program is in a batch at `item`, at the start `restarts`.
    async fn in_batch(&self, restarts: u32, item: u64) -> View {
        let is_there = |view: &View| view.restarts == restarts && done(view) == item && view.status.working.is_some();
        let view = self.handle.wait_for(is_there).await;
        assert!(is_there(&view), "it is over before: {view:?}");
        view
    }

    /// Sends the signal `name` to the program that was started last.
    fn signal(&self, name: &str) {
        let process = lock(&self.started).last().expect("a program was started").clone();
        let sent = Command::new("sh").args(["-c", &format!("kill -{name} {process}")]).status().expect("a shell");
        assert!(sent.success(), "kill -{name} {process}: {sent}");
    }

    async fn ended(&mut self) -> Ended {
        (&mut self.working)
            .await
            .expect("the job does not panic")
            .unwrap_or_else(|e| panic!("the job runs: {e}: {e:?}"))
    }

    fn starts(&self) -> usize {
        lock(&self.started).len()
    }

    /// What the run `run` holds.
    fn outcome(&self, run: RunId, how: HowOwned) -> Outcome {
        Outcome { how, tracks: held(&self.into, stored(run)) }
    }
}

/// The items worked off for good.
fn done(view: &View) -> u64 {
    view.status.done.first().map_or(0, |done| done.next_item.get())
}

fn failure(how: &HowOwned) -> &str {
    match how {
        HowOwned::Failed(why) => why,
        other => panic!("it ended as {other:?}"),
    }
}

/// Where the last error of the job says that it was.
fn place(view: &View) -> At {
    match &view.status.error {
        Some(PipelineErrorOwned::Failed { at: Some(at), .. }) => *at,
        other => panic!("an error with a place, not {other:?}"),
    }
}

fn runtime() -> Runtime {
    tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a runtime")
}

#[test]
fn a_killed_program_does_a_recorded_run_again() {
    runtime().block_on(async {
        let tape = numbers();
        let mut bench = Bench::in_programs(Plan { gates: vec![5 * CHUNK], ..Plan::default() }, &tape);
        bench.worked(0, 5 * CHUNK).await;
        bench.signal("KILL");
        let ended = bench.ended().await;

        assert_eq!(bench.starts(), 2);
        let begun = lock(&bench.asked).begun.clone();
        let [broken, whole] = begun.as_slice() else {
            panic!("two runs: {begun:?}")
        };
        assert_eq!(ended, Ended { run: Some(*whole), how: HowOwned::Finished });
        assert_eq!(lock(&bench.asked).taken_back, [*broken], "the broken run goes, and no other");
        let undisturbed = linked(&module(), &request(&Plan::default(), &tape), &tape).expect("it runs");
        assert_eq!(bench.outcome(*whole, ended.how), undisturbed, "as if nothing had happened");

        let view = bench.handle.view();
        assert_eq!(view.state, State::Over(HowOwned::Finished));
        assert_eq!((view.restarts, view.done), (1, Some(Permille::new(1000))));
        assert!(view.last_fault.is_some_and(|fault| fault.contains("module")), "it names the fault");
    });
}

#[test]
fn a_killed_program_goes_on_with_a_live_run() {
    runtime().block_on(async {
        let tape = numbers();
        let mut bench = Bench::in_programs(Plan { is_live: true, gates: vec![5 * CHUNK], ..Plan::default() }, &tape);
        bench.worked(0, 5 * CHUNK).await;
        bench.signal("KILL");
        let ended = bench.ended().await;

        let begun = lock(&bench.asked).begun.clone();
        let [first, second] = begun.as_slice() else {
            panic!("two runs: {begun:?}")
        };
        assert_eq!(ended, Ended { run: Some(*second), how: HowOwned::Finished });
        assert!(lock(&bench.asked).taken_back.is_empty(), "what was made stays");
        let of = |run: &RunId| seen(&bench.outcome(*run, HowOwned::Finished), "Seen");
        let (mut both, rest) = (of(first), of(second));
        assert_eq!(both.len(), 320, "all that came before the kill");
        both.extend(rest);
        let whole = linked(&module(), &request(&Plan::default(), &tape), &tape).expect("it runs");
        assert_eq!(both, seen(&whole, "Seen"), "no item twice and none left out");

        let view = bench.handle.view();
        assert_eq!((view.restarts, view.done), (1, None), "a live input has no end to count to");
        assert!(view.last_fault.is_some_and(|fault| fault.contains("module")), "it names the fault");
    });
}

#[test]
fn the_second_death_at_the_same_item_ends_the_job() {
    runtime().block_on(async {
        let tape = numbers();
        let settings = TrialSettings { crashes_at: WRONG, ..TrialSettings::default() };
        let mut bench = Bench::in_programs(Plan { settings, ..Plan::default() }, &tape);
        let ended = bench.ended().await;

        assert_eq!(bench.starts(), 2, "it was started again once");
        let why = failure(&ended.how);
        assert!(why.contains(&format!("a second time at item {WRONG_FIRST} of track 11")), "{why}");
        assert!(why.contains("the test's crash"), "it says how the program died: {why}");
        let view = bench.handle.view();
        assert_eq!(place(&view), At { track: TrackNum::new(11), item: ItemNum::new(WRONG_FIRST) });
        assert_eq!(view.state, State::Over(ended.how.clone()));
        let asked = lock(&bench.asked);
        assert!(asked.taken_back.is_empty(), "what was made stays");
        assert_eq!(asked.ended.len(), 2, "both runs are closed");
        drop(asked);
        let kept = seen(&bench.outcome(ended.run.expect("a run"), ended.how), "Seen");
        assert_eq!(kept.len(), 384, "all that came before the batch");
    });
}

#[test]
fn the_fourth_death_in_ten_minutes_ends_the_job() {
    runtime().block_on(async {
        let tape = numbers();
        let gates: Vec<u64> = (1..=4).map(|n| n * CHUNK).collect();
        let mut bench = Bench::in_programs(Plan { gates: gates.clone(), ..Plan::default() }, &tape);
        for (restarts, gate) in (0..).zip(&gates) {
            bench.worked(restarts, *gate).await;
            bench.signal("KILL");
            bench.clock.advance(Duration::from_secs(60));
        }
        let ended = bench.ended().await;
        assert_eq!(bench.starts(), 4);
        let why = failure(&ended.how);
        assert!(why.contains("4 times") && why.contains("item 256 of track 11"), "{why}");
        assert_eq!(place(&bench.handle.view()), At { track: TrackNum::new(11), item: ItemNum::new(256) });
    });
}

#[test]
fn a_batch_over_the_patience_ends_the_program() {
    runtime().block_on(async {
        let tape = numbers();
        let settings = TrialSettings { hangs_at: WRONG, ..TrialSettings::default() };
        let mut bench = Bench::in_programs(Plan { settings, ..Plan::default() }, &tape);
        for restarts in 0..2 {
            bench.in_batch(restarts, WRONG_FIRST).await;
            bench.clock.advance(Duration::from_secs(30));
        }
        let ended = bench.ended().await;
        assert_eq!(bench.starts(), 2);
        let why = failure(&ended.how);
        assert!(
            why.contains("longer than 30 s") && why.contains(&format!("item {WRONG_FIRST} of track 11")),
            "{why}"
        );
    });
}

#[test]
fn a_silent_program_is_ended() {
    runtime().block_on(async {
        let tape = numbers();
        let mut bench = Bench::in_programs(Plan { gates: vec![5 * CHUNK], ..Plan::default() }, &tape);
        bench.worked(0, 5 * CHUNK).await;
        // it has nothing to do, so only a question shows that it does not answer
        bench.signal("STOP");
        while bench.handle.view().restarts == 0 {
            let restarted = async {
                bench.handle.wait_for(|view| view.restarts > 0).await;
            };
            or(restarted, bench.clock.pass()).await;
        }
        let fault = bench.handle.view().last_fault.expect("a fault");
        assert!(fault.contains("said nothing for 30 s"), "{fault}");
        assert_eq!(bench.ended().await.how, HowOwned::Finished, "the next program does it");
        assert_eq!(bench.starts(), 2);
    });
}

#[test]
fn without_patience_a_long_batch_goes_on() {
    runtime().block_on(async {
        let tape = numbers();
        let settings = TrialSettings { hangs_at: WRONG, ..TrialSettings::default() };
        let policy = Policy { patience: None, ..Plan::default().policy };
        let mut bench = Bench::in_programs(Plan { settings, policy, ..Plan::default() }, &tape);
        let before = bench.in_batch(0, WRONG_FIRST).await;
        bench.clock.advance(Duration::from_hours(10));
        // the program still tells how long the batch takes, and the job has seen the new time by then
        let after = bench.handle.wait_for(|view| view.status.working > before.status.working).await;
        assert_eq!((after.state, after.restarts), (State::Runs, 0));
        bench.handle.stop();
        let ended = bench.ended().await;
        assert_eq!(ended.how, HowOwned::Cancelled);
        assert_eq!(bench.starts(), 1);
    });
}

#[test]
fn a_panic_of_a_linked_pipeline_ends_the_job_and_not_the_app() {
    runtime().block_on(async {
        let tape = numbers();
        let settings = TrialSettings { crashes_at: WRONG, ..TrialSettings::default() };
        let place_of = Place::<Infallible>::Linked(Arc::new(module()));
        let mut bench = Bench::start(Plan { settings, ..Plan::default() }, &tape, place_of, Arc::default());
        let ended = bench.ended().await;
        assert!(failure(&ended.how).contains("the test's crash"), "{:?}", ended.how);
        assert_eq!(lock(&bench.asked).ended, [ended.how.clone()], "the run is closed, once");

        let view = bench.handle.view();
        assert_eq!((&view.state, view.restarts), (&State::Over(ended.how.clone()), 0));
        let at = place(&view);
        assert_eq!(at.track, TrackNum::new(11));
        let kept = seen(&bench.outcome(ended.run.expect("a run"), ended.how), "Seen");
        assert_eq!(u64::try_from(kept.len()).expect("few"), at.item.get(), "what came before the batch is kept");
        assert!(!kept.is_empty());
    });
}

#[test]
fn a_linked_job_gives_the_same_as_a_program() {
    runtime().block_on(async {
        let tape = numbers();
        let place_of = Place::<Infallible>::Linked(Arc::new(module()));
        let mut bench = Bench::start(Plan::default(), &tape, place_of, Arc::default());
        let ended = bench.ended().await;
        let whole = linked(&module(), &request(&Plan::default(), &tape), &tape).expect("it runs");
        assert_eq!(bench.outcome(ended.run.expect("a run"), ended.how), whole);
        assert_eq!(bench.handle.view().done, Some(Permille::new(1000)));
    });
}

#[test]
fn a_switch_and_a_stop_hold_over_a_restart() {
    runtime().block_on(async {
        let tape = numbers();
        let gates = vec![5 * CHUNK, 5 * CHUNK];
        let mut bench = Bench::in_programs(Plan { gates, ..Plan::default() }, &tape);
        bench.worked(0, 5 * CHUNK).await;
        let refused = bench.handle.switch(9, true).await;
        assert!(matches!(refused, Err(HostError::Pipeline(PipelineErrorOwned::Output(9)))), "{refused:?}");
        bench.handle.switch(EXTRA.0, true).await.expect("it can be switched");
        bench.signal("KILL");

        bench.worked(1, 5 * CHUNK).await;
        bench.handle.stop();
        let ended = bench.ended().await;
        assert_eq!(ended.how, HowOwned::Cancelled);
        assert_eq!(bench.starts(), 2, "a job that was stopped is not started again");
        let given = bench.outcome(ended.run.expect("a run"), ended.how);
        assert_eq!(seen(&given, "Seen").len(), 320);
        assert_eq!(seen(&given, "Extra"), seen(&given, "Seen"), "the output is on from the first item");
        let late = bench.handle.switch(EXTRA.0, false).await;
        assert!(matches!(late, Err(HostError::Pipeline(PipelineErrorOwned::NoJob))), "{late:?}");
    });
}

#[test]
fn a_stop_ends_a_job_whose_program_does_not_come_up() {
    runtime().block_on(async {
        let tape = numbers();
        let mut bench = Bench::start(Plan::default(), &tape, Place::Program(Stuck), Arc::default());
        bench.handle.stop();
        assert_eq!(bench.ended().await, Ended { run: None, how: HowOwned::Cancelled });
        assert!(lock(&bench.asked).begun.is_empty());
    });
}

#[test]
fn the_delay_of_the_policy_reaches_the_inputs_at_each_start() {
    runtime().block_on(async {
        let tape = numbers();
        let policy = Policy {
            delay_max: Duration::from_millis(7),
            patience: None,
            ..Policy::default()
        };
        let settings = TrialSettings { crashes_at: 1, ..TrialSettings::default() };
        let mut bench = Bench::in_programs(Plan { settings, policy, ..Plan::default() }, &tape);
        while !matches!(bench.handle.view().state, State::Over(_)) {
            let over = async {
                bench.handle.wait_for(|_| false).await;
            };
            // the delay itself passes too
            or(over, bench.clock.pass()).await;
        }
        bench.ended().await;
        assert_eq!(lock(&bench.asked).delays, [Duration::from_millis(7); 2]);
    });
}
