//! What a block feed carries, and how fast (FEED-10).
//!
//! The module is `module_feed` of `eventfull_module_trial`, a program of its own over its pipes and without a sandbox.
//! `cargo build --release -p eventfull_module_trial --bin module_feed` puts it beside this binary. Four cases, each with
//! what is wanted of it:
//!
//! - **feed-in**: a recorded run of raw complex i16 samples, read from the project file, into the module. The time ends when
//!   the module has said its end, which it does once it read and checked every block. The file is in the page cache.
//! - **call-beside**: a small call every few milliseconds while feed-in runs.
//! - **live-item**: one event at a time into a run that is written, from its push until it came back from the module. The way
//!   back is in it, so the time to the module's author is shorter than what is printed.
//! - **stuck-reader**: a recording at full rate with a feed's source that looked once and never again, and the same without
//!   it, in turns, so a slow spell of the disk meets both.

use std::convert::Infallible;
use std::error::Error;
use std::future::poll_fn;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll, Waker, ready};
use std::time::Duration;

use eventfull_core::TrackId;
use eventfull_feed::{Begin, EventRef, FeedReader, FeedSample, LevelsBatch, Pump, Receiver, Sender, Source as _, WriteItems};
use eventfull_feed_api::{AttachOwned, DELAY_MAX, Gap, HowOwned, Input, Late, Limits, RunId};
use eventfull_feed_store::{StoreSource, StoreTrack};
use eventfull_module_host::client_config;
use eventfull_module_host::feed::{HostCarrier, Links, attach};
use eventfull_module_trial::{FeedTrialClient, feed_link};
use eventfull_module_trial_api::{FEED_CONTRACT, FeedTrialled};
use eventfull_store::describe::track_def_id;
use eventfull_store::{CloseAs, EventsOptions, Pressure, RunOptions, SeriesChain, Store, StoreOptions, StoreWriter, TrackLag};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::{Count, Magnitude};
use tokio::process::{Child, Command};
use tokio::time::{Instant, Sleep};
use wire_weaver::CallContext;
use wire_weaver_client::WwClient as _;
use ww_tape::{Codec, DescribeOwned, Element, ElementDesc, ItemNum, SampleShape, SeriesGrid, TrackNum};

use crate::series_ingest::{def, noise_i16, record};
use crate::store_live::events_def;
use crate::timing::ms;

/// The module's program, as cargo names it.
const PROGRAM: &str = "module_feed";
/// Bytes of samples of a recording: about a second at the rate wanted twice over, so a case ends soon.
const BYTES: usize = 1 << 30;
/// Complex samples a driver hands over at a time.
const BATCH_FRAMES: usize = 16 * 1024;
/// Bytes of a complex i16 sample.
const FRAME_BYTES: usize = 4;
/// How often a case that writes or reads [BYTES] runs.
const ROUNDS: usize = 3;
/// Pairs of rounds of the case stuck-reader: the rate of one round alone moves by more than what the case may cost.
const STUCK_ROUNDS: usize = 9;
/// The time from one call beside the feed to the next: some hundred calls in a case.
const CALL_EVERY: Duration = Duration::from_millis(5);
/// Live items pushed, each alone.
const LIVE_ITEMS: usize = 200;
/// The time between a live item that came back and the next: no part of [DELAY_MAX], so the pushes fall anywhere in it.
const LIVE_PAUSE: Duration = Duration::from_millis(7);
/// Payload bytes of a live item: a CAN frame with its identifier.
const PAYLOAD_BYTES: usize = 12;
/// The longest a start, a call or a live item may take before the bench gives up.
const HANG_MAX: Duration = Duration::from_secs(30);
/// The longest [BYTES] may take to go in: at a tenth of the rate wanted a round still ends.
const ROUND_MAX: Duration = Duration::from_secs(60);

/// Wanted: samples into the module, in MB/s.
const IN_MIN: f64 = 500.0;
/// Wanted: 99 of 100 calls beside a full feed.
const CALL_MAX: Duration = Duration::from_millis(5);
/// Wanted: a live item, on top of [DELAY_MAX].
const LIVE_OVER_MAX: Duration = Duration::from_millis(5);
/// Wanted: the rate beside a stuck reader as a part of the rate without. What is missing to 1 is how far rounds of one
/// case differ on a quiet PC.
const STUCK_MIN: f64 = 0.95;

type Failed = Box<dyn Error + Send + Sync>;

/// Runs the four cases in folder `scratch` with the module's `program`, by default the one beside this binary.
pub(crate) fn run(scratch: &str, program: Option<&str>) -> Result<(), Failed> {
    let program = program.map_or_else(beside, |p| Ok(PathBuf::from(p)))?;
    if !program.is_file() {
        return Err(format!(
            "{} is no program: build {PROGRAM} of eventfull_module_trial with the same profile",
            program.display()
        )
        .into());
    }
    println!("== block feed through {}, {} MiB of complex i16 a round", program.display(), BYTES >> 20);
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    runtime.block_on(async {
        feed_in(scratch, &program).await?;
        Box::pin(live_item(scratch, &program)).await
    })?;
    stuck_reader(scratch)
}

/// The module beside this binary.
fn beside() -> Result<PathBuf, Failed> {
    let mut program = std::env::current_exe()?;
    program.set_file_name(format!("{PROGRAM}{}", std::env::consts::EXE_SUFFIX));
    Ok(program)
}

/// One line of the report: the case, its number, what is wanted and whether that is met.
fn report(case: &str, number: &str, wanted: &str, met: bool) {
    println!("{case:<13} {number:<62} wanted {wanted}: {}", if met { "met" } else { "MISSED" });
}

/// The value of sorted `times` that `percent` of 100 are at most.
fn percentile(times: &[Duration], percent: usize) -> Duration {
    let at = (times.len() * percent).div_ceil(100).saturating_sub(1);
    times.get(at).copied().unwrap_or_default()
}

/// MB/s of [BYTES] in `time`.
fn rate(time: Duration) -> f64 {
    BYTES as f64 / time.as_secs_f64() / 1e6
}

/// The middle one of `rates`.
fn median(mut rates: Vec<f64>) -> f64 {
    rates.sort_by(f64::total_cmp);
    rates.get(rates.len() / 2).copied().unwrap_or_default()
}

/// The module as a program of its own, killed when it drops.
struct Module {
    /// The attaches so far: each has a number of its own
    attaches: u32,
    _child: Child,
    client: Arc<FeedTrialClient>,
}

impl Module {
    async fn start(program: &Path) -> Result<Self, Failed> {
        let mut child = Command::new(program).stdin(Stdio::piped()).stdout(Stdio::piped()).kill_on_drop(true).spawn()?;
        let output = child.stdout.take().ok_or("the module has no output")?;
        let input = child.stdin.take().ok_or("the module has no input")?;
        let config = client_config(FeedTrialClient::default_config(), &FEED_CONTRACT, PROGRAM, output, input, HANG_MAX);
        let client = feed_link(config).await?;
        Ok(Self { attaches: 0, _child: child, client: Arc::new(client) })
    }

    /// Attaches a feed of `track` from its start; `tracks_max` is how many tracks may come back.
    async fn feed(&mut self, store: &Arc<Store>, track: StoreTrack, tracks_max: u32) -> Result<Feed, Failed> {
        let input = Input {
            track: track.number,
            run: RunId { record: track.run.record, nonce: track.run.nonce },
            first_item: track.first_item,
            by_module: false,
        };
        let given = [input.run];
        self.attaches += 1;
        let request = AttachOwned {
            number: self.attaches,
            inputs: vec![input],
            output: RunId { record: [0xfe; 16], nonce: self.attaches.into() },
            go_on: vec![],
            limits: Limits { tracks: Count::new(tracks_max), ..Limits::DEFAULT },
            delay_max: DELAY_MAX,
        };
        let level = FeedTrialled::feed(&*self.client);
        let links = Links {
            input: level.input().await?,
            output_taken: level.output_taken().await?,
            output: level.output(),
            input_taken: level.input_taken(),
        };
        let limits = request.limits;
        let output = request.output;
        let (answer, carrier) = attach(&level, &CallContext::local(), request, links).await?;
        let mut receiver = Receiver::new(limits);
        receiver.begin_output(output, &given);
        let mut sender = Sender::new(StoreSource::new(Arc::clone(store), vec![track], Pressure::Everything));
        sender.begin(&begin(answer.limits))?;
        Ok(Feed {
            sender,
            reader: FeedReader::new(carrier, receiver),
            pump: Pump::default(),
            back: Back::default(),
            started: Instant::now(),
            timer: Box::pin(tokio::time::sleep(Duration::ZERO)),
        })
    }
}

/// From the start, to a side that takes `limits`.
fn begin(limits: Limits) -> Begin {
    Begin { go_on: vec![], limits, delay_max: delay_max(), wanted: vec![] }
}

fn delay_max() -> Duration {
    Duration::from_millis(DELAY_MAX.get().into())
}

/// A feed of a store's track through the module, whose items are counted when they are back.
struct Feed {
    sender: Sender<StoreSource>,
    reader: FeedReader<HostCarrier>,
    pump: Pump,
    back: Back,
    started: Instant,
    timer: Pin<Box<Sleep>>,
}

impl Feed {
    /// Feeds until `items` events are back, or to the end of the feed.
    async fn go(&mut self, items: usize) -> Result<(), Failed> {
        poll_fn(|cx| self.poll(cx, items)).await
    }

    fn poll(&mut self, cx: &mut Context<'_>, items: usize) -> Poll<Result<(), Failed>> {
        loop {
            if let Poll::Ready(sent) = self.sender.poll_send(cx, self.started.elapsed(), self.reader.carrier_mut()) {
                sent?;
            }
            if let Poll::Ready(over) = self.pump.poll(cx, &mut self.reader, &mut self.back) {
                return Poll::Ready(over.map_err(Failed::from));
            }
            if self.back.events >= items {
                return Poll::Ready(Ok(()));
            }
            let Some(at) = self.sender.wake_at() else {
                return Poll::Pending;
            };
            self.timer.as_mut().reset(self.started + at);
            ready!(self.timer.as_mut().poll(cx));
        }
    }
}

/// Counts the events that come back and drops them.
#[derive(Debug, Default)]
pub(crate) struct Back {
    events: usize,
}

impl WriteItems for Back {
    type Error = Infallible;

    fn poll_room(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
        Poll::Ready(Ok(()))
    }

    fn define(&mut self, _: &DescribeOwned) -> Result<(), Infallible> {
        Ok(())
    }

    fn restart(&mut self, _: TrackNum) -> Result<(), Infallible> {
        Ok(())
    }

    fn begin_track(&mut self, _: TrackNum, first_item: ItemNum) -> Result<ItemNum, Infallible> {
        Ok(first_item)
    }

    fn push(&mut self, _: TrackNum, _: EventRef<'_>) -> Result<(), Infallible> {
        self.events += 1;
        Ok(())
    }

    fn start_samples(&mut self, _: TrackNum, _: SeriesGrid) -> Result<(), Infallible> {
        Ok(())
    }

    fn push_flagged<T: FeedSample>(&mut self, _: TrackNum, _: &[T], _: u32) -> Result<(), Infallible> {
        Ok(())
    }

    fn push_levels(&mut self, _: &LevelsBatch) -> Result<(), Infallible> {
        Ok(())
    }

    fn gap(&mut self, _: Gap) -> Result<(), Infallible> {
        Ok(())
    }

    fn mark(&mut self, _: TrackNum, _: Tick) -> Result<(), Infallible> {
        Ok(())
    }

    fn late(&mut self, _: Late) -> Result<(), Infallible> {
        Ok(())
    }

    fn end(&mut self, _: TrackNum, _: &HowOwned) -> Result<(), Infallible> {
        Ok(())
    }
}

/// A store in a folder of its own under `scratch`, and a run begun in it with a clock of 1 GHz.
fn store(scratch: &str, options: RunOptions) -> Result<(tempfile::TempDir, Arc<Store>, StoreWriter), Failed> {
    let dir = tempfile::tempdir_in(scratch)?;
    let store = Store::open(&crate::run_file::project_path(dir.path()), StoreOptions::deterministic())?;
    let mut writer = store.begin_run(&record(1), options)?;
    writer.add_clock(&Clock::with_tick_resolution(
        ClockKey(1),
        ClockOrigin::Boot,
        Rate::new(Magnitude::pow10(9)),
        "host".into(),
    )?)?;
    Ok((dir, Arc::new(store), writer))
}

/// Track `id` of the run of `writer`, from its start.
fn track_of(writer: &StoreWriter, id: TrackId) -> StoreTrack {
    StoreTrack {
        number: TrackNum::new(1),
        run: writer.id(),
        id,
        first_item: ItemNum::ZERO,
        known_to: None,
    }
}

/// Records [BYTES] of `batch` again and again as raw samples and closes the run; the time from the first push to the close.
/// `beside` is told the track once it is there, and what it gives is kept until the close.
fn record_iq<K>(mut writer: StoreWriter, batch: &[i16], beside: impl FnOnce(StoreTrack) -> Result<K, Failed>) -> Result<Duration, Failed> {
    let iq = def(SampleShape::scalar(ElementDesc::of(Element::ComplexI16)), false);
    let mut series = writer.add_series_track(&iq, Tick(0), Some(Codec::RAW), SeriesChain::Shared)?;
    let kept = beside(track_of(&writer, track_def_id(&iq)))?;
    let start = Instant::now();
    for _ in 0..BYTES / (BATCH_FRAMES * FRAME_BYTES) {
        series.push_samples(batch)?;
    }
    drop(series);
    writer.close(CloseAs::Closed)?;
    let took = start.elapsed();
    drop(kept);
    Ok(took)
}

/// The cases feed-in and call-beside.
async fn feed_in(scratch: &str, program: &Path) -> Result<(), Failed> {
    let (_dir, store, writer) = store(scratch, RunOptions::deterministic())?;
    let mut recorded = None;
    record_iq(writer, &noise_i16(2 * BATCH_FRAMES), |track| {
        recorded = Some(track);
        Ok(())
    })?;
    let recorded = recorded.ok_or("the recording has no track")?;
    let mut module = Module::start(program).await?;
    let over = Arc::new(AtomicBool::new(false));
    let calls = tokio::spawn(calls(Arc::clone(&module.client), Arc::clone(&over)));
    let mut rates = Vec::with_capacity(ROUNDS);
    for round in 1..=ROUNDS {
        let mut feed = module.feed(&store, recorded, 0).await?;
        let start = Instant::now();
        tokio::time::timeout(ROUND_MAX, feed.go(usize::MAX))
            .await
            .map_err(|e| format!("round {round} of feed-in did not end: {e}"))??;
        rates.push(rate(start.elapsed()));
    }
    over.store(true, Ordering::Relaxed);
    let mut calls = calls.await??;
    calls.sort_unstable();
    let each: Vec<String> = rates.iter().map(|r| format!("{r:.0}")).collect();
    let rate = median(rates);
    let number = format!("{rate:.0} MB/s of samples, checked (rounds {})", each.join(", "));
    report("feed-in", &number, &format!("at least {IN_MIN:.0} MB/s"), rate >= IN_MIN);
    let p99 = percentile(&calls, 99);
    let (middle, most) = (percentile(&calls, 50), percentile(&calls, 100));
    let number = format!("99 % {:.2} ms, 50 % {:.2} ms, most {:.2} ms, {} calls", ms(p99), ms(middle), ms(most), calls.len());
    report("call-beside", &number, &format!("99 % at most {:.0} ms", ms(CALL_MAX)), p99 <= CALL_MAX);
    Ok(())
}

/// How long each call took from the time it was due, one every [CALL_EVERY] until it is `over`.
///
/// A slow call makes the ones after it late, and their wait counts: else one long stop would be a single number.
async fn calls(client: Arc<FeedTrialClient>, over: Arc<AtomicBool>) -> Result<Vec<Duration>, wire_weaver::call::Error> {
    let mut every = tokio::time::interval(CALL_EVERY);
    let mut took = Vec::new();
    while !over.load(Ordering::Relaxed) {
        let due = every.tick().await;
        FeedTrialled::ping(&*client, &CallContext::local(), 1).await?;
        took.push(due.elapsed());
    }
    Ok(took)
}

/// The case live-item.
async fn live_item(scratch: &str, program: &Path) -> Result<(), Failed> {
    let (_dir, store, mut writer) = store(scratch, RunOptions::live())?;
    let events = events_def(1);
    // the producer's promise of order: each item is final at once
    let in_order = EventsOptions { window: Some(0), ..EventsOptions::default() };
    let mut handle = writer.add_events_track_with(&events, in_order)?;
    let mut module = Module::start(program).await?;
    let mut feed = module.feed(&store, track_of(&writer, track_def_id(&events)), 1).await?;
    let mut took = Vec::with_capacity(LIVE_ITEMS);
    for i in 0..LIVE_ITEMS {
        tokio::time::sleep(LIVE_PAUSE).await;
        let tick = Tick(i64::try_from(i)? * 1_000_000);
        let start = Instant::now();
        handle.push(tick, tick, 0, &[0x5a; PAYLOAD_BYTES])?;
        tokio::time::timeout(HANG_MAX, feed.go(i + 1))
            .await
            .map_err(|e| format!("live item {i} did not come back: {e}"))??;
        took.push(start.elapsed());
    }
    drop(handle);
    writer.close(CloseAs::Closed)?;
    took.sort_unstable();
    let wanted = delay_max() + LIVE_OVER_MAX;
    let most = percentile(&took, 100);
    let number = format!(
        "most {:.2} ms, 99 % {:.2} ms, 50 % {:.2} ms, there and back",
        ms(most),
        ms(percentile(&took, 99)),
        ms(percentile(&took, 50))
    );
    report("live-item", &number, &format!("at most {:.0} ms", ms(wanted)), most <= wanted);
    Ok(())
}

/// The case stuck-reader.
fn stuck_reader(scratch: &str) -> Result<(), Failed> {
    let batch = noise_i16(2 * BATCH_FRAMES);
    let (mut without, mut with, mut parts) = (Vec::new(), Vec::new(), Vec::new());
    for round in 0..STUCK_ROUNDS {
        // each goes first in turn; its folder is gone before the next begins, so none pays for the other's dirty pages
        let (alone, beside) = if round % 2 == 0 {
            let alone = record_alone(scratch, &batch)?;
            (alone, record_beside_stuck(scratch, &batch)?)
        } else {
            let beside = record_beside_stuck(scratch, &batch)?;
            (record_alone(scratch, &batch)?, beside)
        };
        // a pair ran under one load of the PC, so its two rates are compared with each other
        parts.push(beside / alone);
        without.push(alone);
        with.push(beside);
    }
    let (without, with, part) = (median(without), median(with), median(parts));
    let number = format!("{with:.0} MB/s beside it, {without:.0} MB/s without: {part:.2}");
    report("stuck-reader", &number, &format!("at least {STUCK_MIN:.2}"), part >= STUCK_MIN);
    Ok(())
}

/// The rate of a recording that nobody reads.
fn record_alone(scratch: &str, batch: &[i16]) -> Result<f64, Failed> {
    let (_dir, _store, writer) = store(scratch, RunOptions::deterministic())?;
    Ok(rate(record_iq(writer, batch, |_| Ok(()))?))
}

/// The rate of a recording beside a source that is stuck.
fn record_beside_stuck(scratch: &str, batch: &[i16]) -> Result<f64, Failed> {
    let (_dir, store, writer) = store(scratch, RunOptions::deterministic())?;
    let reads = Arc::clone(&store);
    let mut source = None;
    let took = record_iq(writer, batch, |track| {
        let mut stuck = StoreSource::new(reads, vec![track], Pressure::Everything);
        stuck.begin(&begin(Limits::DEFAULT))?;
        // it looks until it waits for the first samples, as a sender does before its link fills up, and never again
        while let Poll::Ready(first) = stuck.poll_next(&mut Context::from_waker(Waker::noop()), Duration::ZERO) {
            first?;
        }
        source = Some(stuck);
        Ok(())
    })?;
    still_behind(&store, source)?;
    Ok(rate(took))
}

/// Checks that `source` was there for the whole recording and read none of it, else its round shows nothing.
fn still_behind(store: &Store, source: Option<StoreSource>) -> Result<(), Failed> {
    let source = source.ok_or("no source was made")?;
    let behind: u64 = store.readers().iter().flat_map(|r| &r.tracks).map(TrackLag::behind).sum();
    if behind == 0 {
        Err("the stuck reader is not behind".into())
    } else {
        drop(source);
        Ok(())
    }
}
