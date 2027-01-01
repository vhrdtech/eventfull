//! Sources: what is opened for them, what they lose, how they end, and that nothing they read is lost by a change.
//!
//! No test waits for a time: the clock of a job is moved by hand, and each step follows something the job said.
#![cfg(unix)]

use std::collections::VecDeque;
use std::future::poll_fn;
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use eventfull_feed::{EventRef, FeedSample, LevelsBatch, RunTrack, Runs, RunsError, WriteItems};
use eventfull_feed_api::{Gap, GapCause, HowOwned, Input, Late, Position, RunId};
use eventfull_feed_store::StoreRuns;
use eventfull_module_kit::{Group, describe, value};
use eventfull_pipeline::{NoSettings, Now};
use eventfull_pipeline_api::{Breach, Lost, OpenedOwned, RequestOwned, What};
use eventfull_pipeline_host::{
    Change, Ended, HostError, Job, JobHandle, Linked, OpenRefused, OpenState, OpenedStream, Opener, Openers, Place, Policy, Programs,
    Replacing, State, ToOpen,
};
use eventfull_pipeline_testkit::{Recording, Tape, held, output, stored};
use eventfull_time::Tick;
use shrink_wrap::prelude::*;
use tokio::task::JoinHandle;
use ww_tape::{DescribeOwned, ItemNum, SeriesGrid, TrackNum};

use eventfull_pipeline_trial::hostile::{Lie, OpenedByLieOwned, UNASKED};
use eventfull_pipeline_trial::source::{OPENER, PAUSE, SourceSettingsOwned, module};
use eventfull_pipeline_trial::{Number, Seen};

use crate::life::{Clock, Hand, Trials, lock, runtime};

/// The module of the sources as a program.
const SOURCE: &str = env!("CARGO_BIN_EXE_trial_source");
const HOSTILE: &str = env!("CARGO_BIN_EXE_hostile_pipeline");
/// The time of day when each test begins.
const TODAY: Duration = Duration::from_hours(500_000);

/// What was written into a run, in order.
#[derive(Debug, Clone, PartialEq)]
enum Note {
    /// The place it came from, 0 for a source that opens nothing, and the number.
    Item(i64, u16, u16),
    Gap(ItemNum, u64, GapCause),
    Mark(Tick),
    /// So many came too late by now.
    Late(u64),
    End(HowOwned),
}

/// The runs that come out, in memory.
#[derive(Clone)]
struct Book {
    inputs: Arc<StoreRuns>,
    pages: Arc<Mutex<Pages>>,
}

#[derive(Default)]
struct Pages {
    runs: Vec<Vec<Note>>,
    ended: Vec<HowOwned>,
    /// Runs that others took the place of, or that were taken back
    gone: Vec<RunId>,
    /// Nothing more is taken
    is_full: bool,
    writers: Vec<Waker>,
    test: Option<Waker>,
}

fn empty() -> Recording {
    Tape::new().closed()
}

impl Book {
    fn new() -> Self {
        Self { inputs: Arc::new(empty().runs(&output())), pages: Arc::default() }
    }

    fn lock(&self) -> MutexGuard<'_, Pages> {
        lock(&self.pages)
    }

    fn note(&self, change: impl FnOnce(&mut Pages)) {
        let mut pages = self.lock();
        change(&mut pages);
        let test = pages.test.take();
        drop(pages);
        test.into_iter().for_each(Waker::wake);
    }

    fn run(&self, run: usize) -> Vec<Note> {
        self.lock().runs.get(run).cloned().unwrap_or_default()
    }

    /// The numbers in the run, in order.
    fn numbers(&self, run: usize) -> Vec<u16> {
        let number = |note: &Note| if let Note::Item(_, _, value) = note { Some(*value) } else { None };
        self.run(run).iter().filter_map(number).collect()
    }

    /// Waits until the pages are so.
    async fn until(&self, mut is_so: impl FnMut(&Pages) -> bool) {
        poll_fn(|cx| {
            let mut pages = self.lock();
            if is_so(&pages) {
                return Poll::Ready(());
            }
            pages.test = Some(cx.waker().clone());
            Poll::Pending
        })
        .await;
    }

    fn make_room(&self) {
        let mut pages = self.lock();
        pages.is_full = false;
        let writers = std::mem::take(&mut pages.writers);
        drop(pages);
        writers.into_iter().for_each(Waker::wake);
    }
}

fn run_id(run: usize) -> RunId {
    RunId { record: [9; 16], nonce: u64::try_from(run).expect("few runs") }
}

impl Runs for Book {
    type Source = <StoreRuns as Runs>::Source;
    type Reader = <StoreRuns as Runs>::Reader;
    type Writer = Page;

    fn tracks(&self) -> Result<Vec<RunTrack>, RunsError> {
        self.inputs.tracks()
    }

    fn inputs(&self) -> Result<Vec<Input>, RunsError> {
        self.inputs.inputs()
    }

    fn source(&self) -> Result<Self::Source, RunsError> {
        self.inputs.source()
    }

    fn reader(&self) -> Result<Self::Reader, RunsError> {
        self.inputs.reader()
    }

    fn begin(&self) -> Result<(RunId, Page), RunsError> {
        let mut run = 0;
        self.note(|pages| {
            run = pages.runs.len();
            pages.runs.push(Vec::new());
        });
        Ok((run_id(run), Page { run, book: self.clone() }))
    }

    fn end(&self, _: Page, how: &HowOwned) -> Result<(), RunsError> {
        self.note(|pages| pages.ended.push(how.clone()));
        Ok(())
    }

    fn after(&self, _: &[Position]) -> Result<Self, RunsError> {
        Ok(self.clone())
    }

    fn replace(&self, old: &[RunId], _: &[RunId]) -> Result<(), RunsError> {
        self.note(|pages| pages.gone.extend(old));
        Ok(())
    }

    fn take_back(&self, run: RunId) -> Result<(), RunsError> {
        self.note(|pages| pages.gone.push(run));
        Ok(())
    }
}

/// Writes one run of a [Book].
struct Page {
    run: usize,
    book: Book,
}

impl Page {
    fn put(&self, note: Note) {
        self.book.note(|pages| pages.runs.get_mut(self.run).expect("a run that began").push(note));
    }
}

impl WriteItems for Page {
    type Error = std::io::Error;

    fn poll_room(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        let mut pages = self.book.lock();
        if pages.is_full {
            pages.writers.push(cx.waker().clone());
            return Poll::Pending;
        }
        Poll::Ready(Ok(()))
    }

    fn define(&mut self, _: &DescribeOwned) -> Result<(), Self::Error> {
        Ok(())
    }

    fn restart(&mut self, _: TrackNum) -> Result<(), Self::Error> {
        Ok(())
    }

    fn begin_track(&mut self, _: TrackNum, first_item: ItemNum) -> Result<ItemNum, Self::Error> {
        Ok(first_item)
    }

    fn push(&mut self, _: TrackNum, item: EventRef<'_>) -> Result<(), Self::Error> {
        let (from, value) = match Seen::from_ww_bytes_owned(item.payload) {
            Ok(seen) => (seen.from, seen.value),
            Err(_) => (0, Number::from_ww_bytes_owned(item.payload).expect("a number").value),
        };
        self.put(Note::Item(item.start.0, from, value));
        Ok(())
    }

    fn start_samples(&mut self, _: TrackNum, _: SeriesGrid) -> Result<(), Self::Error> {
        Ok(())
    }

    fn push_flagged<T: FeedSample>(&mut self, _: TrackNum, _: &[T], _: u32) -> Result<(), Self::Error> {
        Ok(())
    }

    fn push_levels(&mut self, _: &LevelsBatch) -> Result<(), Self::Error> {
        Ok(())
    }

    fn gap(&mut self, gap: Gap) -> Result<(), Self::Error> {
        self.put(Note::Gap(gap.first_item, gap.items, gap.cause));
        Ok(())
    }

    fn mark(&mut self, _: TrackNum, until: Tick) -> Result<(), Self::Error> {
        self.put(Note::Mark(until));
        Ok(())
    }

    fn late(&mut self, late: Late) -> Result<(), Self::Error> {
        self.put(Note::Late(late.items));
        Ok(())
    }

    fn end(&mut self, _: TrackNum, how: &HowOwned) -> Result<(), Self::Error> {
        self.put(Note::End(how.clone()));
        Ok(())
    }
}

/// An opener whose news the test writes down before.
#[derive(Clone, Default)]
struct Wire(Arc<Mutex<Line>>);

#[derive(Default)]
struct Line {
    /// The news of each that is opened, in the order of the opening
    news: Vec<Vec<OpenedOwned>>,
    /// What still comes after a stop, before the end
    rest: Vec<OpenedOwned>,
    /// It does nothing once it is stopped
    is_deaf: bool,
    /// The values and the options that it was asked with
    asked: Vec<(Vec<String>, Vec<u8>)>,
    /// How many news were taken
    taken: usize,
    stopped: usize,
    dropped: usize,
}

struct Strand {
    wire: Wire,
    news: VecDeque<OpenedOwned>,
    waker: Option<Waker>,
}

impl Wire {
    fn new(news: &[&[OpenedOwned]]) -> Self {
        let news = news.iter().map(|news| news.to_vec()).collect();
        Self(Arc::new(Mutex::new(Line { news, ..Line::default() })))
    }

    fn lock(&self) -> MutexGuard<'_, Line> {
        lock(&self.0)
    }
}

impl Opener for Wire {
    fn id(&self) -> &str {
        OPENER
    }

    fn open(&self, values: &[String], options: &[u8]) -> Box<dyn OpenedStream> {
        let mut line = self.lock();
        let news = line.news.get(line.asked.len()).cloned().unwrap_or_default();
        line.asked.push((values.to_vec(), options.to_vec()));
        drop(line);
        Box::new(Strand { wire: self.clone(), news: news.into(), waker: None })
    }
}

impl OpenedStream for Strand {
    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<OpenedOwned> {
        let Some(news) = self.news.pop_front() else {
            self.waker = Some(cx.waker().clone());
            return Poll::Pending;
        };
        self.wire.lock().taken += 1;
        Poll::Ready(news)
    }

    fn stop(&mut self) {
        let mut line = self.wire.lock();
        line.stopped += 1;
        if !line.is_deaf {
            self.news.extend(line.rest.clone());
            self.news.push_back(OpenedOwned::End { error: None });
        }
        drop(line);
        self.waker.take().into_iter().for_each(Waker::wake);
    }
}

impl Drop for Strand {
    fn drop(&mut self) {
        self.wire.lock().dropped += 1;
    }
}

const OPEN: OpenedOwned = OpenedOwned::Open;
const END: OpenedOwned = OpenedOwned::End { error: None };

fn numbers(values: impl IntoIterator<Item = u16>) -> OpenedOwned {
    OpenedOwned::Bytes(values.into_iter().flat_map(u16::to_le_bytes).collect())
}

fn lost(items: impl Into<Option<u64>>) -> OpenedOwned {
    OpenedOwned::Lost { items: items.into() }
}

fn settings() -> SourceSettingsOwned {
    SourceSettingsOwned {
        what: vec!["one".to_owned(), "two".to_owned()],
        also: "three".to_owned(),
        ..SourceSettingsOwned::default()
    }
}

fn request<G: Group>(id: &str, settings: &G) -> RequestOwned {
    let settings = if G::ID.is_empty() {
        vec![]
    } else {
        vec![value(settings).expect("the settings")]
    };
    RequestOwned {
        pipeline: id.to_owned(),
        settings,
        tracks: vec![],
        on: vec![true],
        wait_max: None,
    }
}

/// The app with `wire`, where the person agrees to what the source of `request` wants opened.
fn openers(wire: &Wire, request: &RequestOwned) -> Openers {
    let openers = Openers::new(vec![Arc::new(wire.clone())], vec![describe::<SourceSettingsOwned>().expect("the group")]);
    let described = module().describe(&request.pipeline, &request.settings).expect("the source");
    let to_open = openers
        .to_open(described.pipelines.first().expect("it"), &request.settings)
        .expect("what is opened");
    openers.agreed(to_open)
}

/// Where a source of the trial runs.
#[derive(Debug, Clone, Copy, PartialEq)]
enum At {
    App,
    Program,
}

const BOTH: [At; 2] = [At::App, At::Program];

fn place(at: At, started: &Arc<Mutex<Vec<String>>>) -> Place<Trials> {
    match at {
        At::App => Place::Linked(Arc::new(module())),
        At::Program => Place::Program(Trials::granted(SOURCE, Arc::clone(started), &[OPENER])),
    }
}

/// A job at work, and all that the test sees and moves.
struct Bench {
    handle: JobHandle,
    working: JoinHandle<Result<Ended, HostError>>,
    clock: Arc<Hand>,
    book: Book,
    started: Arc<Mutex<Vec<String>>>,
}

impl Bench {
    fn begin<P: Programs>(place: Place<P>, request: RequestOwned, openers: Openers, book: Book) -> Self {
        let clock = Arc::new(Hand::default());
        let policy = Policy { delay_max: Duration::ZERO, ..Policy::default() };
        let (job, handle) = Job::new(place, request, book.clone(), policy);
        let job = job.with_openers(openers).with_timer(Arc::new(Clock(Arc::clone(&clock))));
        Self {
            handle,
            working: tokio::spawn(job.run()),
            clock,
            book,
            started: Arc::default(),
        }
    }

    /// The source that listens to `wire`.
    fn listening(at: At, wire: &Wire, settings: &SourceSettingsOwned) -> Self {
        let started = Arc::default();
        let request = request("listening", settings);
        let openers = openers(wire, &request);
        Self {
            started: Arc::clone(&started),
            ..Self::begin(place(at, &started), request, openers, Book::new())
        }
    }

    async fn result(&mut self) -> Result<Ended, HostError> {
        (&mut self.working).await.expect("the job does not panic")
    }

    async fn ended(&mut self) -> Ended {
        self.result().await.unwrap_or_else(|e| panic!("the job runs: {e}: {e:?}"))
    }

    async fn failure(&mut self) -> String {
        match self.ended().await.how {
            HowOwned::Failed(why) => why,
            other => panic!("it ended as {other:?}"),
        }
    }
}

/// The notes without the marks. Losses that follow each other are one, as the link may tell them in one or several.
fn joined(notes: Vec<Note>) -> Vec<Note> {
    let mut all: Vec<Note> = Vec::new();
    for note in notes {
        match (all.last_mut(), &note) {
            (_, Note::Mark(_)) => {}
            (Some(Note::Gap(_, count, cause)), Note::Gap(_, more, same)) if cause == same => *count += more,
            _ => all.push(note),
        }
    }
    all
}

#[test]
fn what_is_opened_comes_out_and_a_loss_is_a_gap() {
    for at in BOTH {
        runtime().block_on(async {
            let wire = Wire::new(&[&[
                OPEN,
                numbers(1..=3),
                lost(5),
                numbers([4]),
                lost(None),
                lost(None),
                numbers([5]),
                END,
            ]]);
            let mut bench = Bench::listening(at, &wire, &settings());
            bench
                .book
                .until(|pages| pages.runs.first().is_some_and(|run| run.iter().any(|note| matches!(note, Note::Item(5, ..)))))
                .await;
            let view = bench.handle.wait_for(|view| view.opened.iter().all(|one| one.state == OpenState::Over(None))).await;
            assert_eq!(view.opened.len(), 1, "a person sees what is open: {view:?}");
            assert!(view.is_source, "{at:?}");
            bench.handle.stop();
            assert_eq!(bench.ended().await.how, HowOwned::Finished, "{at:?}: a source is whole when it is stopped");

            let told = joined(bench.book.run(0));
            let item = |n: u16| Note::Item(n.into(), 0, n);
            assert_eq!(
                told,
                [
                    item(1),
                    item(2),
                    item(3),
                    Note::Gap(ItemNum::new(3), 5, GapCause::SourceLost),
                    item(4),
                    Note::Gap(ItemNum::new(9), 2, GapCause::SourceLostUncounted),
                    item(5),
                    Note::End(HowOwned::Finished),
                ],
                "{at:?}"
            );
            let line = wire.lock();
            let values = vec!["one".to_owned(), "two".to_owned()];
            assert_eq!(line.asked, [(values, vec![1, 2, 3])], "{at:?}: the person's values and the module's options");
            assert_eq!(line.dropped, 1, "{at:?}: nothing stays open");
        });
    }
}

#[test]
fn the_status_counts_what_was_lost() {
    for at in BOTH {
        runtime().block_on(async {
            let wire = Wire::new(&[&[OPEN, lost(5), lost(None), lost(2), numbers([1])]]);
            let mut bench = Bench::listening(at, &wire, &settings());
            let counted = Lost { items: 7, uncounted: 1 };
            let view = bench.handle.wait_for(|view| view.status.lost == counted).await;
            assert_eq!(view.status.lost, counted, "{at:?}");
            bench.handle.stop();
            bench.ended().await;
        });
    }
}

#[test]
fn a_loss_is_kept_in_the_store() {
    runtime().block_on(async {
        let wire = Wire::new(&[&[OPEN, numbers(1..=3), lost(5), numbers([4]), lost(None), numbers([5])]]);
        let store = output();
        let request = request("listening", &settings());
        let openers = openers(&wire, &request);
        let runs = empty().runs(&store);
        let (job, handle) = Job::new(place(At::Program, &Arc::default()), request, runs, Policy::default());
        let working = tokio::spawn(job.with_openers(openers).run());
        handle.wait_for(|view| view.status.lost.uncounted == 1).await;
        handle.stop();
        let ended = working.await.expect("no panic").expect("it runs");
        let [run] = ended.runs.as_slice() else {
            panic!("one run: {ended:?}")
        };
        let tracks = held(&store, stored(*run));
        let [seen] = tracks.as_slice() else {
            panic!("one track: {tracks:?}")
        };
        let values: Vec<(i64, u16)> = seen.read::<Seen>().iter().map(|((start, _), seen)| (*start, seen.value)).collect();
        assert_eq!(values, [(1, 1), (2, 2), (3, 3), (4, 4), (5, 5)]);
        let gaps = [
            (ItemNum::new(3), 5, GapCause::SourceLost),
            (ItemNum::new(9), 1, GapCause::SourceLostUncounted),
        ];
        assert_eq!(seen.gaps, gaps);
    });
}

#[test]
fn two_things_are_open_at_once() {
    for at in BOTH {
        runtime().block_on(async {
            let wire = Wire::new(&[&[OPEN, numbers([1])], &[OPEN, numbers([1])]]);
            let started = Arc::default();
            let request = request("both", &settings());
            let openers = openers(&wire, &request);
            let mut bench = Bench::begin(place(at, &started), request, openers, Book::new());
            bench
                .book
                .until(|pages| {
                    pages
                        .runs
                        .first()
                        .is_some_and(|run| run.iter().filter(|note| matches!(note, Note::Item(..))).count() == 2)
                })
                .await;
            bench.handle.stop();
            assert_eq!(bench.ended().await.how, HowOwned::Finished, "{at:?}");
            let mut told = bench.book.run(0);
            told.retain(|note| matches!(note, Note::Item(..)));
            // which of the two comes first is not settled
            told.sort_by_key(|note| if let Note::Item(_, from, _) = note { *from } else { 0 });
            assert_eq!(told, [Note::Item(1, 0, 1), Note::Item(1, 1, 1)], "{at:?}: each says where it is from");
            let line = wire.lock();
            assert_eq!(
                line.asked.get(1),
                Some(&(vec!["three".to_owned()], vec![])),
                "{at:?}: options go to their own place alone"
            );
            assert_eq!((line.stopped, line.dropped), (2, 2), "{at:?}");
        });
    }
}

#[test]
fn a_refusal_of_the_person_ends_the_job_with_its_reason() {
    for at in BOTH {
        runtime().block_on(async {
            let refused = OpenedOwned::End { error: Some("The password was not given.".to_owned()) };
            let wire = Wire::new(&[&[refused]]);
            let mut bench = Bench::listening(at, &wire, &settings());
            let why = bench.failure().await;
            assert!(why.contains("The password was not given."), "{at:?}: {why}");
            assert!(wire.lock().asked.len() == 1, "{at:?}: nobody is asked twice");
        });
    }
}

#[test]
fn news_that_cannot_be_end_the_job() {
    let huge = [OPEN, lost(u64::MAX)];
    let sum = [OPEN, numbers([1]), lost(u64::MAX - 1), lost(5)];
    let cases: [(&[OpenedOwned], &str); 5] = [
        (&[numbers([1])], "is not open"),
        (&[OPEN, OPEN], "opens it twice"),
        (&[OPEN, OpenedOwned::Bytes(vec![])], "read it wrongly"),
        (&huge, "more than can be counted"),
        (&sum, "more than can be counted"),
    ];
    for at in BOTH {
        for (news, reason) in cases {
            runtime().block_on(async {
                let wire = Wire::new(&[news]);
                let mut bench = Bench::listening(at, &wire, &settings());
                let why = bench.failure().await;
                assert!(why.contains(reason), "{at:?}: {reason}: {why}");
                assert_eq!(wire.lock().dropped, 1, "{at:?}: it is closed");
            });
        }
    }
}

#[test]
fn a_stop_brings_the_rest_first() {
    for at in BOTH {
        runtime().block_on(async {
            let wire = Wire::new(&[&[OPEN, numbers([1])]]);
            wire.lock().rest = vec![numbers([2]), lost(3), numbers([3])];
            let mut bench = Bench::listening(at, &wire, &settings());
            bench
                .book
                .until(|pages| pages.runs.first().is_some_and(|run| run.contains(&Note::Item(1, 0, 1))))
                .await;
            bench.handle.stop();
            assert_eq!(bench.ended().await.how, HowOwned::Finished, "{at:?}");
            assert_eq!(bench.book.numbers(0), [1, 2, 3], "{at:?}");
            assert_eq!(wire.lock().stopped, 1, "{at:?}");
        });
    }
}

#[test]
fn a_stop_does_not_wait_for_ever_for_what_is_open() {
    for at in BOTH {
        runtime().block_on(async {
            let wire = Wire::new(&[&[OPEN, numbers([1])]]);
            wire.lock().is_deaf = true;
            let mut bench = Bench::listening(at, &wire, &settings());
            bench
                .book
                .until(|pages| pages.runs.first().is_some_and(|run| run.contains(&Note::Item(1, 0, 1))))
                .await;
            bench.handle.stop();
            // the program goes by its own clock, the app by that of the test
            let ended = loop {
                tokio::select! {
                    biased;
                    ended = &mut bench.working => break ended,
                    () = bench.clock.pass() => {}
                }
            };
            let ended = ended.expect("no panic").expect("it runs");
            assert!(!matches!(ended.how, HowOwned::Failed(_)), "{at:?}: {ended:?}");
            assert_eq!(bench.book.numbers(0), [1], "{at:?}: what came is kept");
            assert_eq!(wire.lock().dropped, 1, "{at:?}");
        });
    }
}

#[test]
fn a_full_store_takes_nothing_more_of_what_is_open() {
    runtime().block_on(async {
        let news: Vec<OpenedOwned> = [OPEN].into_iter().chain((1..=1000).map(|n| numbers([n]))).collect();
        let wire = Wire::new(&[&news]);
        let book = Book::new();
        book.lock().is_full = true;
        let request = request("listening", &settings());
        let openers = openers(&wire, &request);
        let mut bench = Bench::begin(place(At::App, &Arc::default()), request, openers, book.clone());
        book.until(|pages| !pages.runs.is_empty()).await;
        bench.book.until(|pages| !pages.writers.is_empty()).await;
        assert_eq!(wire.lock().taken, 0, "it waits where it is: the opener counts what it loses meanwhile");
        book.make_room();
        book.until(|pages| pages.runs.first().is_some_and(|run| run.contains(&Note::Item(1000, 0, 1000))))
            .await;
        assert_eq!(book.numbers(0), (1..=1000).collect::<Vec<u16>>(), "and goes on without a hole");
        bench.handle.stop();
        bench.ended().await;
    });
}

#[test]
fn a_full_store_does_not_hold_a_stop_up() {
    runtime().block_on(async {
        let wire = Wire::new(&[&[OPEN]]);
        let book = Book::new();
        book.lock().is_full = true;
        let request = request("listening", &settings());
        let openers = openers(&wire, &request);
        let mut bench = Bench::begin(place(At::App, &Arc::default()), request, openers, book.clone());
        book.until(|pages| !pages.writers.is_empty()).await;
        bench.handle.stop();
        while !bench.working.is_finished() {
            tokio::select! {
                biased;
                () = bench.clock.pass() => {}
                () = tokio::task::yield_now() => {}
            }
        }
        assert_eq!(bench.ended().await.how, HowOwned::Finished);
        assert_eq!(wire.lock().dropped, 1, "nothing stays open");
    });
}

/// The clocks of a PC, moved by hand.
#[derive(Clone, Default)]
struct Day(Arc<Mutex<(Duration, Duration)>>);

impl Now for Day {
    fn now(&self) -> Duration {
        lock(&self.0).0
    }

    fn utc(&self) -> Option<Duration> {
        Some(lock(&self.0).1)
    }
}

/// The source that counts, for `steps` of its pauses: at each the time of day goes on by what `day` says.
fn ticking(settings: &SourceSettingsOwned, day: impl Fn(u32) -> Duration, steps: u32) -> Vec<Note> {
    let book = Book::new();
    let clock = Day::default();
    lock(&clock.0).1 = day(0);
    let mut job = Linked::begin(&module(), &request("ticking", settings), book.clone(), clock.clone()).expect("it runs");
    let mut cx = Context::from_waker(Waker::noop());
    for step in 0..steps {
        *lock(&clock.0) = (PAUSE * step, day(step));
        assert!(job.poll_for(&mut cx, Duration::ZERO).is_pending());
        while job.poll_for(&mut cx, Duration::from_millis(1)).is_pending() && job.wake_at() != Some(PAUSE * (step + 1)) {}
    }
    job.control().stop();
    while job.poll_for(&mut cx, Duration::from_millis(1)).is_pending() {}
    book.run(0)
}

fn nanos(time: Duration) -> i64 {
    i64::try_from(time.as_nanos()).expect("a time of today")
}

#[test]
fn a_quiet_source_still_says_how_far_it_is() {
    let settings = SourceSettingsOwned { quiet_after: 2, ..settings() };
    let notes = ticking(&settings, |step| TODAY + PAUSE * step, 6);
    let last = notes.iter().rposition(|note| matches!(note, Note::Item(..))).expect("an item");
    let marks: Vec<i64> = notes
        .iter()
        .skip(last)
        .filter_map(|note| if let Note::Mark(until) = note { Some(until.0) } else { None })
        .collect();
    let expected: Vec<i64> = (2..6).map(|step| nanos(TODAY + PAUSE * step)).collect();
    assert!(marks.ends_with(&expected), "{notes:?}");
}

#[test]
fn a_step_back_of_the_day_leaves_the_clock_of_a_source_steady() {
    let back = |step: u32| {
        if step < 3 {
            TODAY + PAUSE * step
        } else {
            TODAY.checked_sub(Duration::from_hours(1)).expect("late enough") + PAUSE * step
        }
    };
    let notes = ticking(&settings(), back, 5);
    let starts: Vec<i64> = notes
        .iter()
        .filter_map(|note| if let Note::Item(at, ..) = note { Some(*at) } else { None })
        .collect();
    let steady: Vec<i64> = (0..5).map(|step| nanos(TODAY + PAUSE * step)).collect();
    assert_eq!(starts, steady);
    assert!(!notes.iter().any(|note| matches!(note, Note::Late(_))), "{notes:?}");
}

#[test]
fn items_that_go_by_the_day_are_counted_as_late_after_a_step_back() {
    let settings = SourceSettingsOwned { is_by_day: true, ..settings() };
    // it steps back by 1.5 pauses at the third number, so that one is late and the next ones are not
    let back = |step: u32| {
        if step < 2 {
            TODAY + PAUSE * step
        } else {
            (TODAY + PAUSE * step).checked_sub(PAUSE * 3 / 2).expect("late enough")
        }
    };
    let notes = ticking(&settings, back, 5);
    let numbers: Vec<u16> = notes
        .iter()
        .filter_map(|note| if let Note::Item(_, _, value) = note { Some(*value) } else { None })
        .collect();
    assert_eq!(numbers, [1, 2, 4, 5], "{notes:?}");
    assert!(notes.contains(&Note::Late(1)), "it is told: {notes:?}");
    let starts: Vec<i64> = notes
        .iter()
        .filter_map(|note| if let Note::Item(at, ..) = note { Some(*at) } else { None })
        .collect();
    assert!(starts.is_sorted(), "{starts:?}");
}

#[test]
fn nothing_is_opened_that_nobody_agreed_to() {
    let request = request("listening", &settings());
    let info = module().describe("listening", &request.settings).expect("it").pipelines.pop().expect("it");
    let groups = || vec![describe::<SourceSettingsOwned>().expect("the group")];
    let with = |wire: &Wire| Openers::new(vec![Arc::new(wire.clone())], groups());
    for at in BOTH {
        runtime().block_on(async {
            let refusal = async |openers: Openers, request: &RequestOwned, place: Place<Trials>| {
                let mut bench = Bench::begin(place, request.clone(), openers, Book::new());
                let error = bench.result().await.expect_err("it does not start");
                let HostError::Open(why) = error else { panic!("{at:?}: {error:?}") };
                assert!(bench.book.lock().runs.is_empty() || !bench.book.lock().ended.is_empty(), "no run stays open");
                why
            };
            let place = || place(at, &Arc::default());
            let wire = Wire::default();
            assert_eq!(
                refusal(with(&wire), &request, place()).await,
                OpenRefused::NotAgreed,
                "{at:?}: nothing was agreed to"
            );

            let other = ToOpen {
                opener: OPENER.to_owned(),
                setting: (SourceSettingsOwned::ID.to_owned(), "what".to_owned()),
                values: vec!["one".to_owned()],
            };
            let agreed = with(&wire).agreed(vec![other]);
            assert_eq!(
                refusal(agreed, &request, place()).await,
                OpenRefused::NotAgreed,
                "{at:?}: another value was agreed to"
            );

            let none = Openers::new(vec![], groups());
            assert_eq!(refusal(none, &request, place()).await, OpenRefused::NoOpener(OPENER.to_owned()), "{at:?}");

            let nothing = SourceSettingsOwned { what: vec![], ..settings() };
            let of_nothing = self::request("listening", &nothing);
            let why = refusal(with(&wire), &of_nothing, place()).await;
            assert!(matches!(&why, OpenRefused::Setting { field, .. } if field == "what"), "{at:?}: {why:?}");
            assert!(wire.lock().asked.is_empty(), "{at:?}: the opener was never asked");
        });
    }
    let openers = with(&Wire::default());
    let shown = openers.to_open(&info, &request.settings).expect("what a person reads");
    assert_eq!(shown.first().map(|one| one.values.clone()), Some(settings().what));
}

#[test]
fn a_program_without_the_right_opens_nothing() {
    runtime().block_on(async {
        let wire = Wire::default();
        let request = request("listening", &settings());
        let openers = openers(&wire, &request);
        let place = Place::Program(Trials::of(SOURCE, Arc::default()));
        let mut bench = Bench::begin(place, request, openers, Book::new());
        let error = bench.result().await.expect_err("it does not start");
        assert!(matches!(&error, HostError::Open(OpenRefused::NotGranted(opener)) if opener == OPENER), "{error:?}");
        assert!(wire.lock().asked.is_empty(), "nobody was asked for a password");
    });
}

#[test]
fn what_was_opened_is_not_opened_again_after_a_death() {
    runtime().block_on(async {
        let wire = Wire::new(&[&[OPEN, numbers([1]), numbers([7])], &[OPEN]]);
        let mut bench = Bench::listening(At::Program, &wire, &SourceSettingsOwned { crashes_at: 7, ..settings() });
        let why = bench.failure().await;
        assert!(why.contains("nothing is opened again without the person"), "{why}");
        assert!(why.contains("the test's crash"), "it says how the program died: {why}");
        assert_eq!(lock(&bench.started).len(), 1);
        let line = wire.lock();
        assert_eq!((line.asked.len(), line.dropped), (1, 1), "it is closed, and not opened anew");
    });
}

#[test]
fn a_source_that_dies_goes_on_in_a_run_of_its_own() {
    runtime().block_on(async {
        let started = Arc::default();
        // it dies at once at each start, so the time alone counts the deaths
        let request = request("ticking", &SourceSettingsOwned { crashes_at: 1, ..settings() });
        let mut bench = Bench::begin(place(At::Program, &started), request, Openers::default(), Book::new());
        let ended = bench.ended().await;
        assert!(matches!(&ended.how, HowOwned::Failed(why) if why.contains("the test's crash")), "{ended:?}");
        assert_eq!(lock(&started).len(), 4, "the fourth death within ten minutes ends it");
        assert_eq!(
            ended.runs,
            (0..4).map(run_id).collect::<Vec<RunId>>(),
            "each start is a run, and none is taken back"
        );
        assert_eq!(bench.book.lock().gone, []);
    });
}

#[test]
fn a_source_ends_by_itself() {
    for at in BOTH {
        runtime().block_on(async {
            let request = request("ticking", &SourceSettingsOwned { last: 1, ..settings() });
            let mut bench = Bench::begin(place(at, &Arc::default()), request, Openers::default(), Book::new());
            assert_eq!(bench.ended().await.how, HowOwned::Finished, "{at:?}");
            assert_eq!(bench.book.numbers(0), [1], "{at:?}");
            let view = bench.handle.view();
            assert_eq!(
                (view.state, view.done),
                (State::Over(HowOwned::Finished), None),
                "{at:?}: it has no share of a whole"
            );
        });
    }
}

#[test]
fn a_change_leaves_what_a_source_read() {
    runtime().block_on(async {
        let wire = Wire::new(&[&[OPEN, numbers([1, 2])], &[OPEN, numbers([3])]]);
        let book = Book::new();
        let change = |settings: &SourceSettingsOwned| {
            let request = request("listening", settings);
            let openers = openers(&wire, &request);
            Change {
                place: place(At::App, &Arc::default()),
                request,
                runs: book.clone(),
                openers,
            }
        };
        let before = RunId { record: [1; 16], nonce: 1 };
        let clock = Arc::new(Hand::default());
        let (replacing, handle) = Replacing::new(vec![before], change(&settings()), Policy::default());
        let working = tokio::spawn(replacing.with_timer(Arc::new(Clock(Arc::clone(&clock)))).run());
        let wait = async |run: usize, last: Note| {
            let there = book.until(|pages| pages.runs.get(run).is_some_and(|run| run.contains(&last)));
            tokio::pin!(there);
            loop {
                tokio::select! {
                    biased;
                    () = &mut there => break,
                    () = clock.pass() => {}
                }
            }
        };
        wait(0, Note::Item(2, 0, 2)).await;
        let other = SourceSettingsOwned { what: vec!["four".to_owned()], ..settings() };
        assert!(handle.change(change(&other)).is_ok(), "it runs");
        wait(1, Note::Item(3, 0, 3)).await;
        assert!(book.lock().gone.is_empty(), "the change took nothing away");
        assert_eq!(book.lock().ended, [HowOwned::Finished], "the first one is whole");
        assert_eq!(handle.view().stands, [before, run_id(0)], "it stays in view while the next one records");
        handle.stop();
        let ended = working.await.expect("no panic").expect("it runs");
        assert_eq!(ended.runs, [before, run_id(0), run_id(1)]);
        assert!(book.lock().gone.is_empty(), "nor did the end");
        assert_eq!(book.numbers(0), [1, 2]);
    });
}

/// What a job of the source that does `lie` comes to. The clock goes on until then.
async fn lying(lie: Lie) -> (Result<Ended, HostError>, Book) {
    let request = request(lie.id(), &NoSettings {});
    let request = RequestOwned { on: vec![true, true], ..request };
    let mut bench = Bench::begin(Place::Program(Trials::of(HOSTILE, Arc::default())), request, Openers::default(), Book::new());
    if lie == Lie::NeverEnds {
        bench
            .book
            .until(|pages| pages.runs.first().is_some_and(|run| run.iter().any(|note| matches!(note, Note::Item(..)))))
            .await;
        bench.handle.stop();
    }
    loop {
        tokio::select! {
            biased;
            ended = &mut bench.working => return (ended.expect("no panic"), bench.book),
            () = bench.clock.pass(), if lie == Lie::NeverEnds => {}
        }
    }
}

#[test]
fn a_source_that_breaks_the_contract_is_ended() {
    runtime().block_on(async {
        let (twice, _) = lying(Lie::ClockTwice).await;
        assert!(matches!(twice, Err(HostError::Module(Breach::Twice(What::Clock)))), "{twice:?}");
        let (unplanned, _) = lying(Lie::ClockNotPlanned).await;
        assert!(unplanned.is_err(), "a clock comes that nobody planned: {unplanned:?}");
        let (huge, book) = lying(Lie::LostTooMany).await;
        assert!(huge.is_err() || matches!(&huge, Ok(Ended { how: HowOwned::Failed(_), .. })), "{huge:?}");
        assert!(!book.run(0).iter().any(|note| matches!(note, Note::Gap(..))), "no such gap is written");
        let (forced, book) = lying(Lie::NeverEnds).await;
        assert_eq!(forced.expect("it is ended by force").how, HowOwned::Cancelled);
        assert!(!book.numbers(0).is_empty(), "what came is kept");
    });
}

#[test]
fn an_opener_that_the_shape_does_not_ask_for_is_never_granted() {
    /// It must not be asked.
    struct Never;
    impl Opener for Never {
        fn id(&self) -> &str {
            UNASKED
        }

        fn open(&self, _: &[String], _: &[u8]) -> Box<dyn OpenedStream> {
            panic!("nobody granted it")
        }
    }
    runtime().block_on(async {
        let request = request(Lie::OpensUnasked.id(), &OpenedByLieOwned { what: "all".to_owned() });
        let request = RequestOwned { on: vec![true, true], ..request };
        let what = ToOpen {
            opener: UNASKED.to_owned(),
            setting: (OpenedByLieOwned::ID.to_owned(), "what".to_owned()),
            values: vec!["all".to_owned()],
        };
        let groups = vec![describe::<OpenedByLieOwned>().expect("the group")];
        // even where somebody agreed to it
        let openers = Openers::new(vec![Arc::new(Never)], groups).agreed(vec![what]);
        // the person allows what is asked, and this is not
        let place = Place::Program(Trials::granted(HOSTILE, Arc::default(), &[UNASKED]));
        let mut bench = Bench::begin(place, request, openers, Book::new());
        let error = bench.result().await.expect_err("it does not start");
        assert!(matches!(&error, HostError::Open(OpenRefused::NotGranted(_))), "{error:?}");
    });
}
