//! A job replaced by another: which result counts at every moment, and which changes begin.

use std::fmt::Debug;
use std::future::poll_fn;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll, Waker, ready};
use std::time::Duration;

use eventfull_feed::{EventRef, FeedSample, News, ReadItems, RunTrack, Runs, RunsError, WriteItems};
use eventfull_feed_api::{Gap, HowOwned, Input, Late, Position, RunId};
use eventfull_feed_store::{StoreReader, StoreRuns, StoreSource};
use eventfull_module_host::{AllowList, Grants, ModuleFile, PersonsAct, Relay, Starter, read_module};
use eventfull_pipeline::Module;
use eventfull_pipeline_client::PipelineProgram;
use eventfull_pipeline_host::{
    CHANGE_WAIT, Change, Ended, HostError, Place, Policy, Programs, Replacing, ReplacingHandle, Sleeping, Timer, Waits,
};
use eventfull_pipeline_testkit::{Recording, Tape, job, linked};
use eventfull_store::{MemoryBound, Store, StoreOptions};
use eventfull_time::Tick;
use exact_units::Bytes;
use tempfile::TempDir;
use ww_tape::{DescribeOwned, ItemNum, SeriesGrid, TrackNum};

use crate::PROGRAM;
use eventfull_pipeline_trial::{Number, TrialSettings, module};

/// The result of an earlier start of the app.
const OLD: RunId = RunId { record: [0xff; 16], nonce: 7 };
/// The numbers of a short recording.
const COUNT: u16 = 1000;
/// A held job waits after so many of them.
const HELD_AT: usize = 200;

/// What was done to the runs, in order. Runs are named by the number of their begin, 1 and up.
#[derive(Debug, Clone, PartialEq)]
enum Done {
    /// A run began, for the change of this name.
    Began(u64, u8),
    Ended(u64, HowOwned),
    /// The second stands in the place of the first.
    Replaced(RunId, RunId),
    TakenBack(RunId),
}

/// The start and the bytes of an item.
type Item = (i64, Vec<u8>);

/// The runs that come out, in memory.
#[derive(Clone, Default)]
struct Book(Arc<Mutex<Pages>>);

#[derive(Default)]
struct Pages {
    done: Vec<Done>,
    /// The items of each run
    items: Vec<Vec<Item>>,
    /// The test, woken by every change
    test: Option<Waker>,
}

impl Book {
    fn lock(&self) -> MutexGuard<'_, Pages> {
        self.0.lock().expect("no test panics under the lock")
    }

    fn note(&self, change: impl FnOnce(&mut Pages)) {
        let mut pages = self.lock();
        change(&mut pages);
        let test = pages.test.take();
        drop(pages);
        test.into_iter().for_each(Waker::wake);
    }

    fn done(&self) -> Vec<Done> {
        self.lock().done.clone()
    }

    fn items(&self, run: u64) -> Vec<Item> {
        self.lock().items.get(index(run)).cloned().unwrap_or_default()
    }

    fn len(&self, run: u64) -> usize {
        self.lock().items.get(index(run)).map_or(0, Vec::len)
    }

    /// The names of the changes that began, in order.
    fn began(&self) -> Vec<u8> {
        let name = |done: Done| if let Done::Began(_, name) = done { Some(name) } else { None };
        self.done().into_iter().filter_map(name).collect()
    }
}

fn index(run: u64) -> usize {
    usize::try_from(run).expect("few runs") - 1
}

/// The run that the change `name` began as the `number`th.
fn run_id(number: u64, name: u8) -> RunId {
    RunId { record: [name; 16], nonce: number }
}

/// Holds a job at work until it is opened.
#[derive(Clone, Default)]
struct Gate(Arc<Mutex<(bool, Option<Waker>)>>);

impl Gate {
    fn open(&self) {
        let mut gate = self.0.lock().expect("no test panics under the lock");
        gate.0 = true;
        let waker = gate.1.take();
        drop(gate);
        waker.into_iter().for_each(Waker::wake);
    }

    fn poll_open(&self, cx: &Context<'_>) -> Poll<()> {
        let mut gate = self.0.lock().expect("no test panics under the lock");
        gate.1 = Some(cx.waker().clone());
        if gate.0 { Poll::Ready(()) } else { Poll::Pending }
    }
}

/// Runs over a recording that write into a [Book].
struct TestRuns {
    inputs: StoreRuns,
    book: Book,
    name: u8,
    /// The gate, and the items before it
    gate: Option<(Gate, usize)>,
    left: Vec<RunId>,
}

impl Runs for TestRuns {
    type Source = StoreSource;
    type Reader = Held;
    type Writer = Sheet;

    fn tracks(&self) -> Result<Vec<RunTrack>, RunsError> {
        self.inputs.tracks()
    }

    fn inputs(&self) -> Result<Vec<Input>, RunsError> {
        self.inputs.inputs()
    }

    fn source(&self) -> Result<StoreSource, RunsError> {
        self.inputs.source()
    }

    fn reader(&self) -> Result<Held, RunsError> {
        Ok(Held { reader: self.inputs.reader()?, gate: self.gate.clone(), read: 0 })
    }

    fn begin(&self) -> Result<(RunId, Sheet), RunsError> {
        let mut number = 0;
        self.book.note(|pages| {
            pages.items.push(Vec::new());
            number = u64::try_from(pages.items.len()).expect("few runs");
            pages.done.push(Done::Began(number, self.name));
        });
        Ok((run_id(number, self.name), Sheet { number, book: self.book.clone() }))
    }

    fn end(&self, writer: Sheet, how: &HowOwned) -> Result<(), RunsError> {
        self.book.note(|pages| pages.done.push(Done::Ended(writer.number, how.clone())));
        Ok(())
    }

    fn after(&self, done: &[Position]) -> Result<Self, RunsError> {
        Ok(Self {
            inputs: self.inputs.after(done)?,
            book: self.book.clone(),
            name: self.name,
            gate: self.gate.clone(),
            left: self.left.clone(),
        })
    }

    fn replace(&self, old: RunId, new: RunId) -> Result<(), RunsError> {
        self.book.note(|pages| pages.done.push(Done::Replaced(old, new)));
        Ok(())
    }

    fn take_back(&self, run: RunId) -> Result<(), RunsError> {
        self.book.note(|pages| pages.done.push(Done::TakenBack(run)));
        Ok(())
    }

    fn left_over(&self) -> Result<Vec<RunId>, RunsError> {
        Ok(self.left.clone())
    }
}

/// Reads up to the gate, and past it once it is open.
struct Held {
    reader: StoreReader,
    gate: Option<(Gate, usize)>,
    read: usize,
}

impl ReadItems for Held {
    type Error = <StoreReader as ReadItems>::Error;

    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Result<Option<News>, Self::Error>> {
        if let Some((gate, at)) = &self.gate
            && self.read >= *at
        {
            ready!(gate.poll_open(cx));
        }
        let news = ready!(self.reader.poll_next(cx));
        if let Ok(Some(News::Events(batch))) = &news {
            self.read += batch.items.len();
        }
        Poll::Ready(news)
    }
}

/// Writes one run of a [Book].
struct Sheet {
    number: u64,
    book: Book,
}

impl WriteItems for Sheet {
    type Error = std::io::Error;

    fn poll_room(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn define(&mut self, _definition: &DescribeOwned) -> Result<(), Self::Error> {
        Ok(())
    }

    fn restart(&mut self, _track: TrackNum) -> Result<(), Self::Error> {
        Ok(())
    }

    fn begin_track(&mut self, _track: TrackNum, first_item: ItemNum) -> Result<ItemNum, Self::Error> {
        Ok(first_item)
    }

    fn push(&mut self, _track: TrackNum, item: EventRef<'_>) -> Result<(), Self::Error> {
        let item = (item.start.0, item.payload.to_vec());
        self.book
            .note(|pages| pages.items.get_mut(index(self.number)).expect("a run that began").push(item));
        Ok(())
    }

    fn start_samples(&mut self, _track: TrackNum, _grid: SeriesGrid) -> Result<(), Self::Error> {
        Ok(())
    }

    fn push_flagged<T: FeedSample>(&mut self, _track: TrackNum, _values: &[T], _flags: u32) -> Result<(), Self::Error> {
        Ok(())
    }

    fn gap(&mut self, _gap: Gap) -> Result<(), Self::Error> {
        Ok(())
    }

    fn mark(&mut self, _track: TrackNum, _until: Tick) -> Result<(), Self::Error> {
        Ok(())
    }

    fn late(&mut self, _late: Late) -> Result<(), Self::Error> {
        Ok(())
    }

    fn end(&mut self, _track: TrackNum, _how: &HowOwned) -> Result<(), Self::Error> {
        Ok(())
    }
}

/// A clock whose time the test moves.
#[derive(Clone, Default)]
struct Hands(Arc<Mutex<Dial>>);

#[derive(Default)]
struct Dial {
    now: Duration,
    /// How many waits were asked for
    waits: usize,
    wakers: Vec<Waker>,
}

impl Timer for Hands {
    fn now(&self) -> Duration {
        self.lock().now
    }

    fn sleep_until(&self, at: Duration) -> Sleeping {
        let mut dial = self.lock();
        // a job tells its status by the same clock
        if at == dial.now + CHANGE_WAIT {
            dial.waits += 1;
        }
        drop(dial);
        let hands = self.clone();
        Box::pin(poll_fn(move |cx| {
            let mut dial = hands.lock();
            if dial.now >= at {
                return Poll::Ready(());
            }
            dial.wakers.push(cx.waker().clone());
            Poll::Pending
        }))
    }
}

impl Hands {
    fn lock(&self) -> MutexGuard<'_, Dial> {
        self.0.lock().expect("no test panics under the lock")
    }

    fn timer(&self) -> Arc<dyn Timer> {
        Arc::new(self.clone())
    }

    fn waits(&self) -> usize {
        self.lock().waits
    }

    fn advance(&self, millis: u64) {
        let mut dial = self.lock();
        dial.now += Duration::from_millis(millis);
        let wakers = std::mem::take(&mut dial.wakers);
        drop(dial);
        wakers.into_iter().for_each(Waker::wake);
    }
}

/// Starts the program of a file as the list of the person says, and counts how often it was asked to.
struct Installed {
    list: AllowList,
    file: ModuleFile,
    starter: Starter,
    starts: Arc<AtomicUsize>,
}

impl Programs for Installed {
    fn start(&mut self) -> impl Future<Output = Result<PipelineProgram, HostError>> + Send {
        self.starts.fetch_add(1, Ordering::Relaxed);
        let started = PipelineProgram::start(&self.list, &self.file, &self.starter);
        async move { started.await.map_err(|error| HostError::Program(Box::new(error))) }
    }
}

type TestChange = Change<TestRuns, Installed>;
type Work = Pin<Box<dyn Future<Output = Result<Ended, HostError>>>>;

/// A recording, the runs made of it, and a clock.
struct Bench {
    tape: Recording,
    book: Book,
    hands: Hands,
}

impl Bench {
    fn new(count: u16) -> Self {
        let number = |n: u16| (Tick(i64::from(n) * 10), Number { value: n });
        Self {
            tape: Tape::new().items("numbers", (1..=count).map(number)).closed(),
            book: Book::default(),
            hands: Hands::default(),
        }
    }

    fn runs(&self, name: u8) -> TestRuns {
        let nowhere = Store::memory(StoreOptions::deterministic(), MemoryBound::default()).expect("a store in memory");
        TestRuns {
            inputs: self.tape.runs(&Arc::new(nowhere)),
            book: self.book.clone(),
            name,
            gate: None,
            left: Vec::new(),
        }
    }

    /// The change `name` in the app.
    fn change(&self, name: u8, settings: &TrialSettings) -> TestChange {
        Change {
            place: Place::Linked(Arc::new(module())),
            request: job("trial", settings, (&self.tape, &[1, 0]), &[true, false]),
            runs: self.runs(name),
        }
    }

    /// The same with a job that waits after `at` items for its gate.
    fn held(&self, name: u8, at: usize) -> (TestChange, Gate) {
        let gate = Gate::default();
        let change = self.change(name, &TrialSettings::default());
        let runs = TestRuns { gate: Some((gate.clone(), at)), ..change.runs };
        (Change { runs, ..change }, gate)
    }

    fn begin(&self, old: Option<RunId>, first: TestChange) -> (Work, ReplacingHandle<TestRuns, Installed>) {
        // no limit of real time decides a test
        let policy = Policy { patience: None, ..Policy::default() };
        let (replacing, handle) = Replacing::new(old, first, policy);
        (Box::pin(replacing.with_timer(self.hands.timer()).run()), handle)
    }

    /// Works until `is` holds.
    async fn until(&self, work: &mut Work, mut is: impl FnMut() -> bool) {
        poll_fn(|cx| {
            match work.as_mut().poll(cx) {
                Poll::Ready(Ok(ended)) => panic!("it is over too early: {:?}, {:?}", ended.how, self.book.done()),
                Poll::Ready(Err(error)) => panic!("it is over too early: {error}: {error:?}"),
                Poll::Pending => {}
            }
            self.book.lock().test = Some(cx.waker().clone());
            if is() { Poll::Ready(()) } else { Poll::Pending }
        })
        .await;
    }

    /// Works until the change waits for the next one, then lets that wait be over.
    async fn let_begin(&self, work: &mut Work, handle: &ReplacingHandle<TestRuns, Installed>) {
        self.until(work, || handle.view().waits == Some(Waits::More)).await;
        self.hands.advance(300);
    }

    /// The items of a job that nothing disturbs.
    fn whole(&self) -> Vec<Item> {
        let request = job("trial", &TrialSettings::default(), (&self.tape, &[1, 0]), &[true, false]);
        let outcome = linked(&module(), &request, &self.tape).expect("it runs");
        outcome.track("Seen").items.iter().map(|item| (item.span.0, item.payload.clone())).collect()
    }
}

/// Runs a test on a runtime, whose timers and links a job may use.
fn run(test: impl Future<Output = ()>) {
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build();
    runtime.expect("a runtime").block_on(test);
}

fn ended<E: Debug>(ended: Result<Ended, E>) -> (Option<RunId>, HowOwned) {
    let ended = ended.unwrap_or_else(|error| panic!("it does not end: {error:?}"));
    (ended.run, ended.how)
}

fn failed(how: &HowOwned) -> bool {
    matches!(how, HowOwned::Failed(why) if why.contains("the test's failure"))
}

#[test]
fn the_old_result_stands_until_the_new_one_is_whole() {
    run(async {
        let bench = Bench::new(COUNT);
        let (first, _never) = bench.held(1, HELD_AT);
        let (second, gate) = bench.held(2, HELD_AT);
        let (mut work, handle) = bench.begin(None, first);
        bench.until(&mut work, || bench.book.len(1) > 0).await;
        assert_eq!(handle.view().stands, None, "the first is still written");
        handle.change(second).expect("it runs");
        bench.let_begin(&mut work, &handle).await;
        bench.until(&mut work, || bench.book.len(2) > 0).await;
        let (old, new) = (run_id(1, 1), run_id(2, 2));
        let mut done = vec![Done::Began(1, 1), Done::Ended(1, HowOwned::Cancelled), Done::Began(2, 2)];
        assert_eq!(bench.book.done(), done, "the old job ended before the new one began, and its run was not touched");
        assert_eq!(handle.view().stands, Some(old), "the new one is not whole");
        gate.open();
        assert_eq!(ended(work.await), (Some(new), HowOwned::Finished));
        done.extend([Done::Ended(2, HowOwned::Finished), Done::Replaced(old, new)]);
        assert_eq!(bench.book.done(), done, "one call puts the whole one in the place of the old one");
        assert_eq!(handle.view().stands, Some(new));
        assert_eq!(bench.book.items(2), bench.whole(), "it was made from the beginning");
    });
}

#[test]
fn a_new_result_that_breaks_leaves_the_old_one() {
    run(async {
        let bench = Bench::new(COUNT);
        let breaks = TrialSettings { fails_at: 700, ..TrialSettings::default() };
        let (mut work, handle) = bench.begin(Some(OLD), bench.change(1, &breaks));
        bench.let_begin(&mut work, &handle).await;
        let (run, how) = ended(work.await);
        assert_eq!(run, Some(OLD));
        assert!(failed(&how), "it says why: {how:?}");
        assert_eq!(bench.book.done(), [Done::Began(1, 1), Done::Ended(1, how), Done::TakenBack(run_id(1, 1))]);
        assert_eq!(handle.view().stands, Some(OLD));
    });
}

#[test]
fn a_first_result_that_breaks_stands() {
    run(async {
        let bench = Bench::new(COUNT);
        let breaks = TrialSettings { fails_at: 700, ..TrialSettings::default() };
        let (work, _handle) = bench.begin(None, bench.change(1, &breaks));
        let (run, how) = ended(work.await);
        assert_eq!(run, Some(run_id(1, 1)), "nothing else is there to show");
        assert_eq!(bench.book.done(), [Done::Began(1, 1), Done::Ended(1, how)]);
        assert_eq!(bench.hands.waits(), 0, "the first of all waits for nothing");
    });
}

#[test]
fn a_change_midway_takes_the_place_of_the_new_one() {
    run(async {
        let bench = Bench::new(COUNT);
        let (first, _never) = bench.held(1, HELD_AT);
        let (mut work, handle) = bench.begin(Some(OLD), first);
        bench.let_begin(&mut work, &handle).await;
        bench.until(&mut work, || bench.book.len(1) > 0).await;
        handle.change(bench.change(2, &TrialSettings::default())).expect("it runs");
        bench.let_begin(&mut work, &handle).await;
        let (broken, new) = (run_id(1, 1), run_id(2, 2));
        assert_eq!(ended(work.await), (Some(new), HowOwned::Finished));
        let done = [
            Done::Began(1, 1),
            Done::Ended(1, HowOwned::Cancelled),
            Done::TakenBack(broken),
            Done::Began(2, 2),
            Done::Ended(2, HowOwned::Finished),
            Done::Replaced(OLD, new),
        ];
        assert_eq!(bench.book.done(), done, "the old one stands all the time");
    });
}

#[test]
fn a_change_that_its_module_refuses_leaves_the_job_at_work() {
    run(async {
        let bench = Bench::new(COUNT);
        let (first, gate) = bench.held(1, HELD_AT);
        let (mut work, handle) = bench.begin(None, first);
        bench.until(&mut work, || bench.book.len(1) > 0).await;
        // the rebuilt module has the pipeline no more
        let without = Module::new("org.example.trial", "Trial", "2.0.0", "MIT");
        let change = Change {
            place: Place::Linked(Arc::new(without)),
            ..bench.change(2, &TrialSettings::default())
        };
        handle.change(change).expect("it runs");
        bench.let_begin(&mut work, &handle).await;
        bench.until(&mut work, || handle.view().refused.is_some()).await;
        let refused = handle.view().refused.expect("a reason");
        assert!(refused.contains("the module has no such pipeline"), "{refused}");
        gate.open();
        assert_eq!(ended(work.await), (Some(run_id(1, 1)), HowOwned::Finished));
        assert_eq!(bench.book.done(), [Done::Began(1, 1), Done::Ended(1, HowOwned::Finished)]);
        assert_eq!(bench.book.items(1), bench.whole(), "it was not disturbed");
    });
}

#[test]
fn a_first_change_that_is_refused_is_an_error() {
    run(async {
        let bench = Bench::new(COUNT);
        let without = Module::new("org.example.trial", "Trial", "2.0.0", "MIT");
        let change = Change {
            place: Place::Linked(Arc::new(without)),
            ..bench.change(1, &TrialSettings::default())
        };
        let (work, handle) = bench.begin(None, change);
        assert!(matches!(work.await, Err(HostError::Pipeline(_))));
        assert!(bench.book.done().is_empty(), "no run began");
        assert!(handle.view().refused.is_some());
    });
}

/// The module as an installed program that the person allowed.
struct Program {
    folders: [TempDir; 2],
    path: PathBuf,
    list: AllowList,
}

impl Program {
    fn new() -> Self {
        let folder = || tempfile::tempdir().expect("a temporary folder");
        let folders = [folder(), folder()];
        let path = folders[0].path().join(Path::new(PROGRAM.module).file_name().expect("a program has a name"));
        std::fs::copy(PROGRAM.module, &path).expect("a copy of the program");
        let written = Command::new(&path).arg("--shape").status().expect("the program runs");
        assert!(written.success(), "--shape: {written}");
        let mut program = Self { folders, path, list: AllowList::default() };
        program.allow();
        program
    }

    fn file(&self) -> ModuleFile {
        read_module(&self.path).expect("a module")
    }

    /// The person allows the file as it is now.
    fn allow(&mut self) {
        let grants = Grants { unprotected: true, ..Grants::default() };
        let file = self.file();
        self.list.allow(PersonsAct::by_the_person(), &file, grants).expect("the person may allow it");
    }

    /// Another build: the same module in other bytes.
    fn rebuild(&self) {
        let mut bytes = std::fs::read(&self.path).expect("the program");
        bytes.push(0);
        std::fs::write(&self.path, bytes).expect("the new program");
    }

    /// Where started modules get their folders.
    fn work(&self) -> &Path {
        self.folders[1].path()
    }

    fn installed(&self, starts: &Arc<AtomicUsize>) -> Installed {
        let starter = Starter {
            relay: Relay { program: PROGRAM.relay.into(), command: "relay".into() },
            work: self.work().to_owned(),
            memory_default: Bytes::new(1 << 30),
            memory_max: Bytes::new(1 << 30),
            start_max: Starter::START_MAX,
        };
        Installed {
            list: self.list.clone(),
            file: self.file(),
            starter,
            starts: Arc::clone(starts),
        }
    }
}

#[test]
fn a_rebuilt_program_that_is_not_allowed_never_starts() {
    run(async {
        let bench = Bench::new(COUNT);
        let program = Program::new();
        program.rebuild();
        let (first, gate) = bench.held(1, HELD_AT);
        let (mut work, handle) = bench.begin(None, first);
        bench.until(&mut work, || bench.book.len(1) > 0).await;
        let starts = Arc::new(AtomicUsize::new(0));
        let change = Change {
            place: Place::Program(program.installed(&starts)),
            ..bench.change(2, &TrialSettings::default())
        };
        handle.change(change).expect("it runs");
        bench.let_begin(&mut work, &handle).await;
        bench.until(&mut work, || handle.view().refused.is_some()).await;
        let refused = handle.view().refused.expect("a reason");
        assert!(refused.contains("not allowed"), "{refused}");
        let made = std::fs::read_dir(program.work()).expect("the folder").count();
        assert_eq!(made, 0, "not even a copy of it was made");
        gate.open();
        assert_eq!(ended(work.await), (Some(run_id(1, 1)), HowOwned::Finished), "the old job went on");
        assert_eq!(bench.book.done(), [Done::Began(1, 1), Done::Ended(1, HowOwned::Finished)]);
        assert_eq!(starts.load(Ordering::Relaxed), 1, "it was not tried again");
    });
}

#[test]
fn a_rebuilt_program_that_is_allowed_makes_the_result_again() {
    run(async {
        let bench = Bench::new(COUNT);
        let mut program = Program::new();
        program.rebuild();
        program.allow();
        let (first, _never) = bench.held(1, HELD_AT);
        let (mut work, handle) = bench.begin(None, first);
        bench.until(&mut work, || bench.book.len(1) > 0).await;
        let starts = Arc::new(AtomicUsize::new(0));
        let change = Change {
            place: Place::Program(program.installed(&starts)),
            ..bench.change(2, &TrialSettings::default())
        };
        handle.change(change).expect("it runs");
        bench.let_begin(&mut work, &handle).await;
        let (old, new) = (run_id(1, 1), run_id(2, 2));
        assert_eq!(ended(work.await), (Some(new), HowOwned::Finished));
        assert_eq!(bench.book.done().last(), Some(&Done::Replaced(old, new)));
        assert_eq!(bench.book.items(2), bench.whole());
        assert_eq!(starts.load(Ordering::Relaxed), 1, "the program that was checked does the work");
    });
}

/// A job whose program dies at the same number again has left a run for each start.
#[test]
fn the_runs_of_all_starts_go_with_the_result_that_is_replaced() {
    run(async {
        let bench = Bench::new(COUNT);
        let program = Program::new();
        let starts = Arc::new(AtomicUsize::new(0));
        let crashes = TrialSettings { crashes_at: 700, ..TrialSettings::default() };
        let first = Change {
            place: Place::Program(program.installed(&starts)),
            ..bench.change(1, &crashes)
        };
        let (mut work, handle) = bench.begin(None, first);
        bench.until(&mut work, || bench.book.began() == [1]).await;
        // it waits by the clock of the test, so the job comes to its own end first
        handle.change(bench.change(2, &TrialSettings::default())).expect("it runs");
        let is_over = || bench.book.done().iter().any(|done| matches!(done, Done::Ended(2, _)));
        bench.until(&mut work, is_over).await;
        assert_eq!(starts.load(Ordering::Relaxed), 2, "it was started again once");
        let taken = |done: &Done| matches!(done, Done::TakenBack(_));
        assert!(!bench.book.done().iter().any(taken), "nothing whole is there, so all of it stays");
        bench.let_begin(&mut work, &handle).await;
        let new = run_id(3, 2);
        assert_eq!(ended(work.await), (Some(new), HowOwned::Finished));
        let done = [
            Done::Began(3, 2),
            Done::Ended(3, HowOwned::Finished),
            Done::Replaced(run_id(2, 1), new),
            Done::TakenBack(run_id(1, 1)),
        ];
        assert!(bench.book.done().ends_with(&done), "the first start's run goes too: {:?}", bench.book.done());
    });
}

/// The same job beside an older result: none of its runs stays.
#[test]
fn the_runs_of_all_starts_go_where_an_older_result_stands() {
    run(async {
        let bench = Bench::new(COUNT);
        let program = Program::new();
        let starts = Arc::new(AtomicUsize::new(0));
        let crashes = TrialSettings { crashes_at: 700, ..TrialSettings::default() };
        let first = Change {
            place: Place::Program(program.installed(&starts)),
            ..bench.change(1, &crashes)
        };
        let (mut work, handle) = bench.begin(Some(OLD), first);
        bench.let_begin(&mut work, &handle).await;
        let (run, how) = ended(work.await);
        assert_eq!(run, Some(OLD));
        assert!(matches!(how, HowOwned::Failed(_)), "it says why: {how:?}");
        let taken = [Done::TakenBack(run_id(1, 1)), Done::TakenBack(run_id(2, 1))];
        assert!(bench.book.done().ends_with(&taken), "{:?}", bench.book.done());
    });
}

#[test]
fn changes_that_follow_each_other_give_one_run() {
    run(async {
        let bench = Bench::new(COUNT);
        let (first, _never) = bench.held(1, HELD_AT);
        let (mut work, handle) = bench.begin(None, first);
        bench.until(&mut work, || bench.book.len(1) > 0).await;
        for name in 2..=6 {
            handle.change(bench.change(name, &TrialSettings::default())).expect("it runs");
            let waits = usize::from(name) - 1;
            bench.until(&mut work, || bench.hands.waits() == waits).await;
            bench.hands.advance(299);
            // the work sees the new time, which is too early for each of them
            bench.until(&mut work, || true).await;
            assert_eq!(handle.view().waits, Some(Waits::More));
            assert_eq!(bench.book.began(), [1], "change {name} waits for the next");
        }
        bench.hands.advance(1);
        assert_eq!(ended(work.await), (Some(run_id(2, 6)), HowOwned::Finished));
        assert_eq!(bench.book.began(), [1, 6], "one run, of the last change");
    });
}

#[test]
fn a_change_after_much_was_written_does_not_wait() {
    run(async {
        // 20 bytes each: more than 1 MiB before the gate
        let bench = Bench::new(60_000);
        let (first, _never) = bench.held(1, 58_000);
        let (mut work, handle) = bench.begin(None, first);
        bench.until(&mut work, || bench.book.len(1) >= 55_000).await;
        handle.change(bench.change(2, &TrialSettings::default())).expect("it runs");
        assert_eq!(ended(work.await), (Some(run_id(2, 2)), HowOwned::Finished));
        assert_eq!(bench.hands.waits(), 0, "nobody types that slowly");
    });
}

#[test]
fn what_an_earlier_start_left_is_taken_back_first() {
    run(async {
        let bench = Bench::new(COUNT);
        let left = RunId { record: [0xfe; 16], nonce: 8 };
        let change = bench.change(1, &TrialSettings::default());
        let runs = TestRuns { left: vec![OLD, left], ..change.runs };
        let (mut work, handle) = bench.begin(Some(OLD), Change { runs, ..change });
        bench.let_begin(&mut work, &handle).await;
        let new = run_id(1, 1);
        assert_eq!(ended(work.await), (Some(new), HowOwned::Finished));
        let done = [
            Done::TakenBack(left),
            Done::Began(1, 1),
            Done::Ended(1, HowOwned::Finished),
            Done::Replaced(OLD, new),
        ];
        assert_eq!(bench.book.done(), done, "the one that stands is left alone");
    });
}

#[test]
fn a_stop_drops_the_change_that_waits() {
    run(async {
        let bench = Bench::new(COUNT);
        let (first, _never) = bench.held(1, HELD_AT);
        let (mut work, handle) = bench.begin(None, first);
        bench.until(&mut work, || bench.book.len(1) > 0).await;
        handle.change(bench.change(2, &TrialSettings::default())).expect("it runs");
        bench.until(&mut work, || handle.view().waits == Some(Waits::More)).await;
        handle.stop();
        assert_eq!(ended(work.await), (Some(run_id(1, 1)), HowOwned::Cancelled), "what it wrote is kept");
        assert_eq!(bench.book.began(), [1]);
        let late = handle.change(bench.change(3, &TrialSettings::default()));
        assert_eq!(late.expect_err("it is over").0.runs.name, 3, "the change comes back");
    });
}
