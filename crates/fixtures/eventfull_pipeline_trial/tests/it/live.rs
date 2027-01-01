//! Jobs over runs that are still written: silent inputs, gaps, chains, and how soon an item comes out.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use std::time::Duration;

use eventfull_core::{LeftOutCause, ProducerOwned, RunId, RunRecordOwned};
use eventfull_feed::{News, ReadItems as _, RunTrack, Runs, RunsError};
use eventfull_feed_api::{GapCause, HowOwned, Input, Position};
use eventfull_feed_store::{FeedNumbers, StoreOutput, StoreReader, StoreRuns, StoreSource, StoreTrack};
use eventfull_module_api::GroupValueOwned;
use eventfull_pipeline::{
    Cause, Control, Events, Gap, Info, Item as _, Look, Make, Module, Outputs, Planning, Port, Result, Samples, Signals, Tracks, Work,
    samples_of,
};
use eventfull_pipeline_api::{RequestOwned, StatusOwned};
use eventfull_pipeline_host::{HostError, Linked, lag, offered};
use eventfull_store::describe::track_def_id;
use eventfull_store::{
    Behind, CloseAs, EventsChain, EventsOptions, EventsWriter, MemoryBound, Pressure, RunOptions, SeriesChain, SeriesWriter, Store,
    StoreOptions, StoreWriter,
};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::Millis;
use shrink_wrap::prelude::*;
use ww_tape::samples::Scalar;
use ww_tape::{
    ClockNum, ElementDesc, Ends, EventsDef, FullVersionOwned, GridDefOwned, ItemNum, ItemsOwned, Magnitude, Ratio64, Segment,
    TrackDefOwned, TrackKindOwned, TrackNum, TrackRepeat, track_key,
};
use ww_version::VersionOwned;

use eventfull_pipeline_trial::Number;

/// The only input and the only output of each pipeline here.
const PORT: Port = Port(0);
/// The ticks between two samples.
const PERIOD: i64 = 8;

/// Puts out the running sum of its numbers: it differs when one is missing or comes in another order.
#[derive(Clone, Default)]
struct Sum {
    /// The gaps it was told
    gaps: Arc<Mutex<Vec<Gap>>>,
    /// Stops the job at its first number, where there is one
    stops: Arc<Mutex<Option<Control>>>,
}

struct SumAtWork {
    told: Sum,
    sum: u16,
}

impl Make for Sum {
    fn info(&self) -> Info {
        Info::new("sum", "Sum", "Adds its numbers up.")
            .takes::<Number>("numbers", "Numbers")
            .tracks(1, 4)
            .gives::<Number>("sum", "Sum", Look::line("{value}"))
    }

    fn plan(&self, _: &[GroupValueOwned], _: &Tracks, _: &mut Planning) -> Result<()> {
        Ok(())
    }

    fn start(&self, _: &[GroupValueOwned], _: &Tracks) -> Result<Box<dyn Work>> {
        Ok(Box::new(SumAtWork { told: self.clone(), sum: 0 }))
    }
}

impl Work for SumAtWork {
    fn events(&mut self, _: Port, items: Events<'_>, out: &mut Outputs) -> Result<()> {
        for item in items.read::<Number>() {
            self.sum = self.sum.wrapping_add(item.value.value);
            out.put(PORT, item.start, &Number { value: self.sum })?;
        }
        if let Some(control) = self.told.stops.lock().expect("no test panics here").as_ref() {
            control.stop();
        }
        Ok(())
    }

    fn samples(&mut self, _: Port, _: Samples<'_>, _: &mut Outputs) -> Result<()> {
        Ok(())
    }

    fn levels(&mut self, _: Port, _: Signals<'_>, _: &mut Outputs) -> Result<()> {
        Ok(())
    }

    fn gap(&mut self, gap: Gap, _: &mut Outputs) -> Result<()> {
        self.told.gaps.lock().expect("no test panics here").push(gap);
        Ok(())
    }

    fn finish(self: Box<Self>, _: &mut Outputs) -> Result<()> {
        Ok(())
    }
}

/// Puts its samples out again.
struct Pass {
    /// Moves those after a gap up to those before it, so that the output has no hole
    closes_up: bool,
}

struct PassAtWork {
    closes_up: bool,
    /// How many were put out
    count: i64,
}

impl Make for Pass {
    fn info(&self) -> Info {
        Info::new("pass", "Pass", "Puts its samples out again.")
            .takes_samples("in", "In", samples_of(vec![ElementDesc::of_scalar(Scalar::I16, 1)], 1))
            .gives_samples("out", "Out")
    }

    fn plan(&self, _: &[GroupValueOwned], tracks: &Tracks, plan: &mut Planning) -> Result<()> {
        plan.samples::<i16>(PORT, 1, tracks.first(PORT)?.period()?, None)
    }

    fn start(&self, _: &[GroupValueOwned], _: &Tracks) -> Result<Box<dyn Work>> {
        Ok(Box::new(PassAtWork { closes_up: self.closes_up, count: 0 }))
    }
}

impl Work for PassAtWork {
    fn events(&mut self, _: Port, _: Events<'_>, _: &mut Outputs) -> Result<()> {
        Ok(())
    }

    fn samples(&mut self, _: Port, samples: Samples<'_>, out: &mut Outputs) -> Result<()> {
        let at = if self.closes_up {
            Tick(self.count * PERIOD)
        } else {
            samples.tick(0)?
        };
        self.count += i64::try_from(samples.len()).expect("few samples");
        out.samples(PORT, at, samples.values::<i16>()?)
    }

    fn levels(&mut self, _: Port, _: Signals<'_>, _: &mut Outputs) -> Result<()> {
        Ok(())
    }

    fn gap(&mut self, _: Gap, _: &mut Outputs) -> Result<()> {
        Ok(())
    }

    fn finish(self: Box<Self>, _: &mut Outputs) -> Result<()> {
        Ok(())
    }
}

/// Puts out what goes in, the last of it only once it knows what follows: more, a gap or the end.
struct Tail {
    /// Of samples, else of items
    samples: bool,
}

#[derive(Default)]
struct TailAtWork {
    item: Option<(Tick, u16)>,
    sample: Option<(Tick, i16)>,
}

impl TailAtWork {
    /// Puts out what was kept.
    fn close(&mut self, out: &mut Outputs) -> Result<()> {
        if let Some((at, value)) = self.item.take() {
            out.put(PORT, at, &Number { value })?;
        }
        if let Some((at, value)) = self.sample.take() {
            out.samples(PORT, at, &[value])?;
        }
        Ok(())
    }
}

impl Make for Tail {
    fn info(&self) -> Info {
        let info = Info::new("tail", "Tail", "Puts its input out again, the last of it later.");
        if self.samples {
            info.takes_samples("in", "In", samples_of(vec![ElementDesc::of_scalar(Scalar::I16, 1)], 1))
                .gives_samples("out", "Out")
        } else {
            info.takes::<Number>("in", "In").gives::<Number>("out", "Out", Look::line("{value}"))
        }
    }

    fn plan(&self, _: &[GroupValueOwned], tracks: &Tracks, plan: &mut Planning) -> Result<()> {
        if self.samples {
            plan.samples::<i16>(PORT, 1, tracks.first(PORT)?.period()?, None)?;
        }
        Ok(())
    }

    fn start(&self, _: &[GroupValueOwned], _: &Tracks) -> Result<Box<dyn Work>> {
        Ok(Box::new(TailAtWork::default()))
    }
}

impl Work for TailAtWork {
    fn events(&mut self, _: Port, items: Events<'_>, out: &mut Outputs) -> Result<()> {
        for item in items.read::<Number>() {
            self.close(out)?;
            self.item = Some((item.start, item.value.value));
        }
        self.item.map_or(Ok(()), |(at, _)| out.hold(PORT, at))
    }

    fn samples(&mut self, _: Port, samples: Samples<'_>, out: &mut Outputs) -> Result<()> {
        self.close(out)?;
        if let Some((last, rest)) = samples.values::<i16>()?.split_last() {
            out.samples(PORT, samples.tick(0)?, rest)?;
            self.sample = Some((samples.tick(rest.len())?, *last));
        }
        Ok(())
    }

    fn levels(&mut self, _: Port, _: Signals<'_>, _: &mut Outputs) -> Result<()> {
        Ok(())
    }

    fn gap(&mut self, _: Gap, out: &mut Outputs) -> Result<()> {
        self.close(out)
    }

    fn finish(mut self: Box<Self>, out: &mut Outputs) -> Result<()> {
        self.close(out)
    }
}

fn module(pipeline: impl Make) -> Module {
    Module::new("org.example.live", "Live", "1.0.0", "MIT").made(pipeline)
}

pub(crate) fn memory() -> Arc<Store> {
    Arc::new(Store::memory(StoreOptions::deterministic(), MemoryBound::default()).expect("a store in memory"))
}

fn begin(store: &Store, name: &str) -> StoreWriter {
    // equal records are one run in this store
    let before = store.project().state().runs.len();
    let record = RunRecordOwned {
        producer: ProducerOwned {
            id: name.into(),
            version: FullVersionOwned::new("eventfull_pipeline_trial".into(), VersionOwned::new(0, 1, 0)),
            git_sha: format!("{before:040x}"),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
        aliases: vec![],
        covers_parts: vec![],
    };
    // short chunks, so that a short run has many
    let options = RunOptions {
        chunk_items: 64,
        chunk_bytes: 4096,
        ..RunOptions::deterministic()
    };
    store.begin_run(&record, options).expect("a run begins")
}

fn def(number: u32, name: &str, items: ItemsOwned, kind: TrackKindOwned) -> TrackDefOwned {
    TrackDefOwned {
        number: TrackNum::new(number),
        key: track_key(0xfeed, &[Segment::Name(name)]),
        clock: ClockNum::new(1),
        dimensions: vec![],
        items,
        label: name.into(),
        repeat: TrackRepeat::Stream,
        kind,
        owner: [0; 32],
        relations: vec![],
        defined_twice: false,
    }
}

/// A run while it is written, on one clock of 1 ns.
pub(crate) struct Live {
    pub(crate) store: Arc<Store>,
    pub(crate) writer: StoreWriter,
    pub(crate) tracks: Vec<StoreTrack>,
    numbers: Vec<EventsWriter>,
    samples: Option<SeriesWriter>,
}

impl Live {
    pub(crate) fn new(store: Arc<Store>) -> Self {
        let mut writer = begin(&store, "recorder");
        let clock = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "host".into());
        let number = writer.add_clock(&clock.expect("a clock")).expect("the first clock");
        assert_eq!(number, 1, "the number the tracks name");
        Self { store, writer, tracks: vec![], numbers: vec![], samples: None }
    }

    /// In a store in memory, with a track of numbers for each of `names`.
    fn numbers(names: &[&str]) -> Self {
        Self::new(memory()).with_numbers(names, EventsChain::Shared)
    }

    pub(crate) fn with_numbers(mut self, names: &[&str], chain: EventsChain) -> Self {
        let ty = Number::ty();
        self.writer.add_bundle(ty.hash, ty.bundle).expect("the definition of the items");
        for (number, name) in (1..).zip(names) {
            let kind = TrackKindOwned::Events(EventsDef { ends: Ends::Spans, flags: false });
            let def = def(number, name, ItemsOwned::ShrinkWrap(ty.reference()), kind);
            // the items come in order: each is final at once
            let in_order = EventsOptions { window: Some(0), chain };
            self.numbers.push(self.writer.add_events_track_with(&def, in_order).expect("a track"));
            self.add(&def);
        }
        self
    }

    /// In a store in memory, with a track of samples.
    fn samples() -> Self {
        let mut live = Self::new(memory());
        let grid = GridDefOwned {
            channels: UNib32(1),
            period: Ratio64::new(PERIOD.unsigned_abs(), 1).expect("a period"),
            scale: Magnitude::ONE,
            summaries: None,
            media: None,
            axes: vec![],
        };
        let element = ElementDesc::of_scalar(Scalar::I16, 1);
        let def = def(1, "in", ItemsOwned::Numbers { element, unit: None }, TrackKindOwned::Series(grid));
        let track = live.writer.add_series_track(&def, Tick(0), None, SeriesChain::Shared);
        live.samples = Some(track.expect("a track"));
        live.add(&def);
        live
    }

    pub(crate) fn add(&mut self, def: &TrackDefOwned) {
        self.tracks.push(StoreTrack {
            // another number than in the run
            number: TrackNum::new(def.number.get() + 10),
            run: self.writer.id(),
            id: track_def_id(def),
            first_item: ItemNum::ZERO,
            known_to: None,
        });
    }

    /// Writes `value` at `tick` into the track at `track`.
    pub(crate) fn push(&mut self, track: usize, tick: i64, value: u16) {
        let payload = Number { value }.to_ww_bytes_owned().expect("a number as bytes");
        self.numbers
            .get_mut(track)
            .expect("a track of the test")
            .push(Tick(tick), Tick(tick), 0, &payload)
            .expect("an item");
    }

    pub(crate) fn close(&mut self) {
        self.numbers.clear();
        self.samples = None;
        self.writer.close(CloseAs::Closed).expect("the run closes");
    }

    /// Its tracks as the inputs of a job, whose output goes into `into`.
    pub(crate) fn runs(&self, pressure: Pressure, into: &Arc<Store>) -> StoreRuns {
        runs(&self.store, self.tracks.clone(), pressure, into)
    }
}

fn runs(store: &Arc<Store>, tracks: Vec<StoreTrack>, pressure: Pressure, into: &Arc<Store>) -> StoreRuns {
    let into = Arc::clone(into);
    StoreRuns::new(Arc::clone(store), tracks, pressure, move || Ok(begin(&into, "pipeline")))
}

/// The request for `pipeline`, all tracks of `runs` in its one input.
pub(crate) fn request(pipeline: &str, runs: &impl Runs, wait_max: Option<Millis<u32>>) -> RequestOwned {
    let count = runs.tracks().expect("the tracks").len();
    RequestOwned {
        pipeline: pipeline.to_owned(),
        settings: vec![],
        tracks: offered(runs, &[count]).expect("the tracks fit"),
        on: vec![true],
        wait_max,
    }
}

/// A clock that stands until a test moves it.
#[derive(Clone, Default)]
pub(crate) struct Time(Arc<AtomicU64>);

impl Time {
    fn set(&self, ms: u64) {
        self.0.store(ms, Ordering::Relaxed);
    }

    pub(crate) fn now(&self) -> impl Fn() -> Duration + Send + Sync + 'static {
        let time = Arc::clone(&self.0);
        move || Duration::from_millis(time.load(Ordering::Relaxed))
    }
}

#[derive(Default)]
pub(crate) struct Woken(pub(crate) AtomicBool);

impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Polls `job` until it is over, or waits for something that no poll brings.
pub(crate) fn settle<R: Runs>(job: &mut Linked<R>) -> Option<HowOwned> {
    let woken = Arc::new(Woken::default());
    let waker = Waker::from(Arc::clone(&woken));
    let mut cx = Context::from_waker(&waker);
    for _ in 0..10_000 {
        woken.0.store(false, Ordering::Relaxed);
        match job.poll_for(&mut cx, Duration::MAX) {
            Poll::Ready(how) => return Some(how.expect("the job runs")),
            Poll::Pending if woken.0.load(Ordering::Relaxed) => {}
            Poll::Pending => return None,
        }
    }
    panic!("the job is always woken and never done");
}

pub(crate) fn run_of<R: Runs>(job: &Linked<R>) -> RunId {
    let run = job.run_id();
    RunId { record: run.record, nonce: run.nonce }
}

/// The tracks that a job put into `run` so far.
fn outputs(store: &Store, run: RunId) -> Vec<StoreTrack> {
    let described = store.described(run).expect("the definitions of the run");
    // the store's own lists of a run are no output
    let own = store.own_tracks(run).expect("the store's own tracks");
    let ids = described.tracks.values().map(track_def_id).filter(|id| !own.contains(id));
    let track = |(number, id)| StoreTrack {
        number: TrackNum::new(number),
        run,
        id,
        first_item: ItemNum::ZERO,
        known_to: None,
    };
    (1..).zip(ids).map(track).collect()
}

/// All news that `run` has now, of the one track in it.
fn news(store: &Arc<Store>, run: RunId) -> Vec<News> {
    let tracks = outputs(store, run);
    if tracks.is_empty() {
        return vec![];
    }
    assert_eq!(tracks.len(), 1, "the pipelines here have one output");
    let mut reader = StoreReader::new(store, &tracks, Pressure::Everything).expect("the run reads");
    let mut cx = Context::from_waker(Waker::noop());
    let next = || match reader.poll_next(&mut cx) {
        Poll::Ready(news) => news.expect("the run reads"),
        Poll::Pending => None,
    };
    std::iter::from_fn(next).collect()
}

/// The start and the number of each item that `run` has now.
fn put_out(store: &Arc<Store>, run: RunId) -> Vec<(i64, u16)> {
    let mut all = vec![];
    for news in news(store, run) {
        if let News::Events(batch) = news {
            let number = |bytes: &[u8]| Number::from_ww_bytes_owned(bytes).expect("a number").value;
            all.extend(batch.items.starts.iter().copied().zip(batch.items.payloads().map(number)));
        }
    }
    all
}

/// The one output in `run`, or its first.
fn first_output(store: &Store, run: RunId) -> eventfull_core::TrackId {
    outputs(store, run).first().expect("an output").id
}

/// The items that the output in `run` lacks, and why.
fn left_out(store: &Store, run: RunId) -> Vec<(LeftOutCause, u64)> {
    let track = first_output(store, run);
    let numbers = FeedNumbers::read(store, run, track).expect("the numbers of the output");
    let missing = numbers.missing().iter().flat_map(|missing| &missing.left_out);
    missing.map(|left_out| (left_out.cause, left_out.items)).collect()
}

/// How many items came too late for the output in `run`, which is closed.
fn too_late(store: &Store, run: RunId) -> Option<String> {
    let track = first_output(store, run);
    let described = store.described(run).expect("the definitions of the run");
    let rows = described.track_origins.get(&track)?;
    rows.iter().find(|(name, _)| name == "late").map(|(_, count)| count.clone())
}

#[test]
fn a_silent_input_holds_the_others_for_the_wait_and_no_longer() {
    let (mut live, into, time) = (Live::numbers(&["a", "b"]), memory(), Time::default());
    let runs = live.runs(Pressure::Everything, &into);
    let request = request("sum", &runs, Some(Millis::new(100)));
    let mut job = Linked::begin(&module(Sum::default()), &request, runs, time.now()).expect("it begins");
    let run = run_of(&job);
    live.push(0, 10, 1);
    live.push(0, 20, 2);
    assert_eq!(settle(&mut job), None);
    assert!(put_out(&into, run).is_empty(), "the other input may bring earlier ones");
    assert_eq!(job.wake_at(), Some(Duration::from_millis(100)), "for an app without timers");

    time.set(99);
    assert_eq!(settle(&mut job), None);
    assert!(put_out(&into, run).is_empty(), "not yet");
    assert_eq!(job.wake_at(), Some(Duration::from_millis(100)), "polls in between do not prolong it");

    time.set(100);
    assert_eq!(settle(&mut job), None);
    assert_eq!(put_out(&into, run), [(10, 1), (20, 3)], "no longer than that");
    assert_eq!(job.control().status().out_of_order, 2, "given before their turn");
    assert_eq!(job.wake_at(), None, "nothing waits any more");

    // the silent input wakes up: its first number is older than what went, and the output is complete up to 20
    live.push(1, 15, 7);
    live.push(1, 30, 9);
    live.push(0, 40, 3);
    live.close();
    assert_eq!(settle(&mut job), Some(HowOwned::Finished), "that is no fault of the pipeline");
    assert_eq!(job.control().status().out_of_order, 3, "the late one counts too");
    assert_eq!(
        put_out(&into, run),
        [(10, 1), (20, 3), (30, 19), (40, 22)],
        "the pipeline saw it, the output is in order"
    );
    assert_eq!(too_late(&into, run).as_deref(), Some("1"), "what came out of it too late is counted");
}

#[test]
fn without_a_limit_items_wait_as_long_as_it_takes() {
    let (mut live, into, time) = (Live::numbers(&["a", "b"]), memory(), Time::default());
    let runs = live.runs(Pressure::Everything, &into);
    let mut job = Linked::begin(&module(Sum::default()), &request("sum", &runs, None), runs, time.now()).expect("it begins");
    let run = run_of(&job);
    live.push(0, 10, 1);
    assert_eq!(settle(&mut job), None);
    time.set(1_000_000_000);
    assert_eq!(settle(&mut job), None);
    assert!(put_out(&into, run).is_empty(), "still held");
    assert_eq!(job.wake_at(), None, "only the input wakes it");
    live.push(1, 5, 7);
    live.close();
    assert_eq!(settle(&mut job), Some(HowOwned::Finished));
    assert_eq!(put_out(&into, run), [(5, 7), (10, 8)], "in order");
    assert_eq!(job.control().status().out_of_order, 0);
}

#[test]
fn a_job_with_a_thread_wakes_itself_for_what_waited() {
    let (mut live, into) = (Live::numbers(&["a", "b"]), memory());
    live.push(0, 10, 1);
    let runs = live.runs(Pressure::Everything, &into);
    let sum = Sum::default();
    // each look at the clock takes 100 µs, so the wait is over after a few of them, however fast the thread is
    let ticks = AtomicU64::new(0);
    let now = move || Duration::from_micros(100 * ticks.fetch_add(1, Ordering::Relaxed));
    let request = request("sum", &runs, Some(Millis::new(1)));
    let job = Linked::begin(&module(sum.clone()), &request, runs, now).expect("it begins");
    *sum.stops.lock().expect("no test panics here") = Some(job.control().clone());
    let run = run_of(&job);
    // the second input says nothing at all, and nothing is written meanwhile
    assert_eq!(job.run().expect("it runs"), HowOwned::Cancelled, "the pipeline stops it at the first number");
    assert_eq!(put_out(&into, run), [(10, 1)]);
}

#[test]
fn keeping_up_gives_a_gap_to_the_pipeline_and_to_the_output() {
    let (mut live, into) = (Live::numbers(&["a"]), memory());
    let runs = live.runs(Pressure::RealTime { behind_max: Behind::Items(20) }, &into);
    let sum = Sum::default();
    let mut job = Linked::begin(&module(sum.clone()), &request("sum", &runs, None), runs, Time::default().now()).expect("it begins");
    let run = run_of(&job);
    (0..5).for_each(|n| live.push(0, n, 1));
    assert_eq!(settle(&mut job), None);
    // the app has no time for the job meanwhile
    (5..500).for_each(|n| live.push(0, n, 1));
    assert_eq!(settle(&mut job), None);
    live.close();
    assert_eq!(settle(&mut job), Some(HowOwned::Finished));

    let gaps = sum.gaps.lock().expect("no test panics here").clone();
    assert!(!gaps.is_empty(), "495 items behind, 20 allowed");
    let is_behind = |gap: &Gap| gap.cause == Cause::Lost(GapCause::FellBehind) && gap.from == PORT;
    assert!(gaps.iter().all(is_behind), "the pipeline sees why: {gaps:?}");
    let told: u64 = gaps.iter().filter_map(|gap| gap.items).sum();
    let left_out = left_out(&into, run);
    assert!(
        left_out.iter().all(|(cause, _)| *cause == LeftOutCause::FellBehind),
        "so does the output: {left_out:?}"
    );
    assert_eq!(left_out.iter().map(|(_, items)| items).sum::<u64>(), told, "with the same number");
    let came = put_out(&into, run);
    assert_eq!(u64::try_from(came.len()).expect("small") + told, 500, "each came or is in a gap");
    assert_eq!(came.last().map(|(start, _)| *start), Some(499), "it goes on at the newest");
}

/// The items left out and why, and the tick and the value of each that came.
type KeptUp = (Vec<(LeftOutCause, u64)>, Vec<(i64, i16)>);

/// Lets `pipeline`, named `name`, keep up with samples, each the number of its place: the items left out, and the tick and
/// the value of each that came.
fn keeps_up_with_samples(name: &str, pipeline: impl Make) -> KeptUp {
    let (mut live, into) = (Live::samples(), memory());
    let runs = live.runs(Pressure::RealTime { behind_max: Behind::Items(20) }, &into);
    let request = request(name, &runs, None);
    let mut job = Linked::begin(&module(pipeline), &request, runs, Time::default().now()).expect("it begins");
    let run = run_of(&job);
    for part in [0..5, 5..500, 500..510] {
        let values: Vec<i16> = part.collect();
        live.samples.as_mut().expect("it is open").push_samples(&values).expect("samples");
        assert_eq!(settle(&mut job), None);
    }
    live.close();
    assert_eq!(settle(&mut job), Some(HowOwned::Finished));
    let mut came = vec![];
    let period = Ratio64::new(PERIOD.unsigned_abs(), 1).expect("a period");
    for news in news(&into, run) {
        if let News::Samples(batch) = news {
            let values = batch.values.get::<i16>().expect("the type of the output");
            for (at, value) in (0..).zip(values) {
                let number = batch.first_item.checked_add(at).expect("small");
                came.push((batch.grid.tick(period, number).expect("a tick"), *value));
            }
        }
    }
    (left_out(&into, run), came)
}

#[test]
fn samples_after_a_gap_keep_their_time_and_their_number() {
    let (left_out, came) = keeps_up_with_samples("pass", Pass { closes_up: false });
    assert!(!left_out.is_empty(), "495 samples behind, 20 allowed");
    assert!(left_out.iter().all(|(cause, _)| *cause == LeftOutCause::FellBehind), "{left_out:?}");
    let lost: u64 = left_out.iter().map(|(_, items)| items).sum();
    assert_eq!(u64::try_from(came.len()).expect("small") + lost, 510, "each came or is in a gap");
    assert!(came.iter().all(|(tick, value)| *tick == i64::from(*value) * PERIOD), "at its own time: {came:?}");
}

#[test]
fn samples_put_out_at_a_gap_lie_before_it() {
    let (left_out, came) = keeps_up_with_samples("tail", Tail { samples: true });
    let lost: u64 = left_out.iter().map(|(_, items)| items).sum();
    assert!(lost > 0, "495 samples behind, 20 allowed, and the output says so");
    assert_eq!(u64::try_from(came.len()).expect("small") + lost, 510, "each came or is in a gap");
    assert!(came.iter().all(|(tick, value)| *tick == i64::from(*value) * PERIOD), "at its own time: {came:?}");
}

#[test]
fn an_item_put_out_at_a_gap_is_numbered_before_it() {
    let (mut live, into) = (Live::numbers(&["a"]), memory());
    let runs = live.runs(Pressure::RealTime { behind_max: Behind::Items(20) }, &into);
    let request = request("tail", &runs, None);
    let mut job = Linked::begin(&module(Tail { samples: false }), &request, runs, Time::default().now()).expect("it begins");
    let run = run_of(&job);
    for part in [0..5, 5..500] {
        part.for_each(|n| live.push(0, n, 1));
        assert_eq!(settle(&mut job), None);
    }
    live.close();
    assert_eq!(settle(&mut job), Some(HowOwned::Finished));

    let came = put_out(&into, run);
    let numbers = FeedNumbers::read(&into, run, first_output(&into, run)).expect("the numbers of the output");
    let missing = numbers.missing();
    assert!(!missing.is_empty(), "495 items behind, 20 allowed");
    for gap in missing {
        let after = usize::try_from(gap.before.get()).expect("small");
        // the items are one tick apart
        let tick = |at: usize| came.get(at).expect("an item on each side of a gap").0;
        let apart = tick(after) - tick(after - 1);
        assert_eq!(
            u64::try_from(apart).expect("in order"),
            gap.items + 1,
            "the gap is where the items are missing: {gap:?}"
        );
    }
}

#[test]
fn samples_that_go_on_without_a_hole_have_no_gap() {
    let (left_out, came) = keeps_up_with_samples("pass", Pass { closes_up: true });
    assert!(left_out.is_empty(), "the output lacks nothing: {left_out:?}");
    assert!(came.len() < 510, "the input did");
    let ticks: Vec<i64> = came.iter().map(|(tick, _)| *tick).collect();
    let expected: Vec<i64> = (0..).step_by(8).take(came.len()).collect();
    assert_eq!(ticks, expected, "one after the other");
}

#[test]
fn removed_items_are_a_gap_that_says_so() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = Store::open(&dir.path().join("runs"), StoreOptions::deterministic()).expect("a project file");
    let mut live = Live::new(Arc::new(store)).with_numbers(&["a", "b"], EventsChain::Own);
    for n in 0..100 {
        live.push(0, n * 10, 1);
        live.push(1, n * 10 + 5, 2);
    }
    live.close();
    let gone = *live.tracks.first().expect("a track");
    live.store.prune_track(gone.run, gone.id).expect("pruned");

    let into = memory();
    let runs = live.runs(Pressure::Everything, &into);
    let sum = Sum::default();
    let mut job = Linked::begin(&module(sum.clone()), &request("sum", &runs, None), runs, Time::default().now()).expect("it begins");
    let run = run_of(&job);
    assert_eq!(settle(&mut job), Some(HowOwned::Finished));
    let gap = Gap {
        from: PORT,
        track: gone.number,
        items: Some(100),
        cause: Cause::Lost(GapCause::Removed),
    };
    assert_eq!(*sum.gaps.lock().expect("no test panics here"), [gap], "the pipeline sees which cause it was");
    assert_eq!(left_out(&into, run), [(LeftOutCause::Removed, 100)], "and so does who reads the output");
    let expected: Vec<(i64, u16)> = (1..=100).map(|n| (i64::from(n) * 10 - 5, n * 2)).collect();
    assert_eq!(put_out(&into, run), expected, "the other track is whole");
}

/// Writes the numbers of step `n` into both tracks.
fn step(live: &mut Live, n: u16) {
    live.push(0, i64::from(n) * 10, n);
    live.push(1, i64::from(n) * 10 + 5, 3);
}

/// The items of `run` with every byte.
fn bits(store: &Arc<Store>, run: RunId) -> Vec<(i64, i64, Vec<u8>)> {
    let mut all = vec![];
    for news in news(store, run) {
        if let News::Events(batch) = news {
            let times = batch.items.starts.iter().copied().zip(batch.items.ends.iter().copied());
            all.extend(times.zip(batch.items.payloads()).map(|((start, end), payload)| (start, end, payload.to_vec())));
        }
    }
    all
}

/// Begins a job over the output of the job that writes `run`, and puts its own into the same store.
fn chained(store: &Arc<Store>, run: RunId) -> Linked<StoreRuns> {
    let runs = runs(store, outputs(store, run), Pressure::Everything, store);
    Linked::begin(&module(Sum::default()), &request("sum", &runs, None), runs, Time::default().now()).expect("it begins")
}

fn first_of_chain(live: &Live, into: &Arc<Store>) -> Linked<StoreRuns> {
    let runs = live.runs(Pressure::Everything, into);
    Linked::begin(&module(Sum::default()), &request("sum", &runs, None), runs, Time::default().now()).expect("it begins")
}

#[test]
fn two_chained_jobs_over_a_live_run_end_as_over_the_closed_one() {
    const STEPS: u16 = 200;
    let (mut live, into) = (Live::numbers(&["a", "b"]), memory());
    let mut first = first_of_chain(&live, &into);
    step(&mut live, 0);
    assert_eq!(settle(&mut first), None);
    let mut second = chained(&into, run_of(&first));
    for n in 1..STEPS {
        step(&mut live, n);
        // now one of them falls behind, now the other
        if n % 3 != 0 {
            assert_eq!(settle(&mut first), None);
        }
        if n % 7 != 0 {
            assert_eq!(settle(&mut second), None);
        }
    }
    let came = bits(&into, run_of(&second)).len();
    assert!(came > 0, "the second works while the first does");
    live.close();
    assert_eq!(settle(&mut first), Some(HowOwned::Finished));
    assert_eq!(settle(&mut second), Some(HowOwned::Finished), "it ends with the run of the first");
    let over_live = bits(&into, run_of(&second));

    let (mut closed, into) = (Live::numbers(&["a", "b"]), memory());
    (0..STEPS).for_each(|n| step(&mut closed, n));
    closed.close();
    let first = first_of_chain(&closed, &into);
    let run = run_of(&first);
    assert_eq!(first.run().expect("it runs"), HowOwned::Finished);
    let second = chained(&into, run);
    let run = run_of(&second);
    assert_eq!(second.run().expect("it runs"), HowOwned::Finished);
    let over_closed = bits(&into, run);
    assert_eq!(over_closed.len(), 2 * usize::from(STEPS));
    assert_eq!(over_live, over_closed, "bit for bit");
}

#[test]
fn an_item_comes_out_in_the_poll_after_it_is_final() {
    let (mut live, into) = (Live::numbers(&["a"]), memory());
    let mut job = first_of_chain(&live, &into);
    let run = run_of(&job);
    let mut cx = Context::from_waker(Waker::noop());
    for n in 0..10 {
        live.push(0, n, 1);
        assert!(job.poll_for(&mut cx, Duration::MAX).is_pending(), "the run is still written");
        let came = put_out(&into, run);
        assert_eq!(came.last().map(|(start, _)| *start), Some(n), "one poll is enough");
    }
}

/// Runs that know their newest items.
struct Known {
    runs: StoreRuns,
    newest: Vec<(TrackNum, Tick)>,
}

impl Runs for Known {
    type Source = StoreSource;
    type Reader = StoreReader;
    type Writer = StoreOutput;

    fn tracks(&self) -> Result<Vec<RunTrack>, RunsError> {
        self.runs.tracks()
    }

    fn inputs(&self) -> Result<Vec<Input>, RunsError> {
        self.runs.inputs()
    }

    fn source(&self) -> Result<StoreSource, RunsError> {
        self.runs.source()
    }

    fn reader(&self) -> Result<StoreReader, RunsError> {
        self.runs.reader()
    }

    fn begin(&self) -> Result<(eventfull_feed_api::RunId, StoreOutput), RunsError> {
        self.runs.begin()
    }

    fn end(&self, writer: StoreOutput, how: &HowOwned) -> Result<(), RunsError> {
        self.runs.end(writer, how)
    }

    fn after(&self, done: &[Position]) -> Result<Self, RunsError> {
        let runs = self.runs.after(done)?;
        Ok(Self { runs, newest: self.newest.clone() })
    }

    fn newest(&self) -> Result<Vec<(TrackNum, Tick)>, RunsError> {
        Ok(self.newest.clone())
    }
}

#[test]
fn a_job_is_behind_by_the_time_from_its_next_item_to_the_newest() {
    const MS: i64 = 1_000_000;
    let (mut live, into) = (Live::numbers(&["a"]), memory());
    (0..10).for_each(|n| live.push(0, n * MS, 1));
    let known = |newest| Known { runs: live.runs(Pressure::Everything, &into), newest };
    let runs = known(vec![(live.tracks.first().expect("a track").number, Tick(9 * MS))]);
    let behind = |status: &StatusOwned| lag(&runs, status).expect("the runs read");
    let ms = |time| Some(Duration::from_millis(time));
    assert_eq!(behind(&StatusOwned::idle()), ms(9), "nothing is worked off");

    let linked = live.runs(Pressure::Everything, &into);
    let job = Linked::begin(&module(Sum::default()), &request("sum", &linked, None), linked, Time::default().now());
    let mut job = job.expect("it begins").with_batch_max(4, 1);
    let mut cx = Context::from_waker(Waker::noop());
    let done = |status: &StatusOwned| status.done.first().map(|done| done.next_item.get());
    let mut status = job.control().status();
    for _ in 0..100 {
        if done(&status).is_some_and(|items| items > 0) {
            break;
        }
        assert!(job.poll_for(&mut cx, Duration::ZERO).is_pending(), "one batch at a time");
        status = job.control().status();
    }
    assert_eq!(done(&status), Some(4), "one batch is done");
    assert_eq!(behind(&status), ms(5), "from the item at 4 ms to that at 9 ms");
    assert_eq!(settle(&mut job), None);
    assert_eq!(behind(&job.control().status()), ms(0), "it kept up");
    assert_eq!(lag(&known(vec![]), &status).expect("the runs read"), None, "nobody knows the newest");
}

#[test]
fn a_track_whose_newest_item_is_not_known_does_not_hide_the_lag() {
    const MS: i64 = 1_000_000;
    let (mut live, into) = (Live::numbers(&["b", "a"]), memory());
    (10..=20).for_each(|n| live.push(1, n * MS, 1));
    // the first item of this one came after the newest ones were asked for, and it is the older one
    live.push(0, 5 * MS, 1);
    let runs = Known {
        runs: live.runs(Pressure::Everything, &into),
        newest: vec![(live.tracks.get(1).expect("a second track").number, Tick(20 * MS))],
    };
    let behind = lag(&runs, &StatusOwned::idle()).expect("the runs read");
    assert_eq!(behind, Some(Duration::from_millis(10)), "from its first item to its newest");
}

#[test]
fn a_job_that_cannot_keep_its_looks_leaves_no_run() {
    let (live, into) = (Live::numbers(&["a"]), memory());
    let full = live.runs(Pressure::Everything, &into).with_output(Arc::clone(&into)).with_room(|_| false);
    let request = request("sum", &full, None);
    let refused = Linked::begin(&module(Sum::default()), &request, full, Time::default().now()).err();
    assert!(matches!(refused, Some(HostError::Items(_))), "there is no room for the looks: {refused:?}");
    let state = into.project().state();
    let begun: Vec<_> = state.runs.values().map(|run| (run.is_closed(), run.hidden)).collect();
    assert_eq!(begun, [(true, true)], "the run that began is closed and out of view");
}
