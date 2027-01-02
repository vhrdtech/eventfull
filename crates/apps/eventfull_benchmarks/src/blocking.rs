//! What a call into the store can block on, and for how long: the latency of every push of an event and of a series
//! batch, of a reader's snapshot and read beside a writer, and of a reader woken for new items.
//!
//! Every push is timed alone, so the seals, syncs, piece cuts and live log writes that happen inside some of them are
//! in the tail. A case prints the 50th, 99th, 99.9th and 99.99th percentile, the longest push, how many took longer
//! than 10 us, 100 us and 1 ms, and the time spent in pushes longer than 10 us. One chunk seals every 4096 events, so
//! the 99.99th percentile of an events case lies among the seals.
//!
//! - Events: one handle of a run begun in a store with a subscriber, live options (the live log, a sync at most every
//!   second), then without syncs, then with pieces of 16 MiB so piece cuts happen; four handles on four threads, which
//!   share the run's chain and its lock.
//! - Series: batches of 32 i16 samples, summaries on, in the shared chain and in a chain of its own.
//! - Reads: a reader thread beside one writer, back to back: a snapshot of the track (it copies the open chunk under
//!   the track's lock) and a read of the newest 2000 items; the writer's pushes timed beside it.
//! - Waits: a writer pushes one item every 50 us; a reader waiting in `Subscription::wait`, and a thread woken by an
//!   `on_change` closure (as an async waker would be), time from the push to the wake. Then the cost a push pays per
//!   subscriber, and per item wait on its track.
//!
//! The scratch folder decides what a sync costs: tmpfs makes it free, a disk shows it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use eventfull_store::{ChunkCache, CloseAs, OpenFiles, RunOptions, SeriesChain, Store, StoreOptions, StoreWriter};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick, TickSpan};
use exact_units::Magnitude;
use ww_tape::{Codec, CutPolicy, Element, SampleShape, SyncPolicy};

use crate::series_ingest;
use crate::store_live::events_def;
use crate::timing::ms;

/// Pushes each case times, unless `N=` says otherwise.
const PUSHES_DEFAULT: usize = 10_000_000;
/// Payload bytes of each event.
const PAYLOAD_BYTES: usize = 16;
/// Samples of each series batch.
const BATCH_SAMPLES: usize = 32;
/// Items a reader reads of the track, the newest.
const READ_ITEMS: i64 = 2000;
/// Items the wait cases push, one every [WAIT_GAP].
const WAIT_ITEMS: usize = 20_000;
const WAIT_GAP: Duration = Duration::from_micros(50);

/// Percentiles and the tail of a list of latencies.
struct Tail {
    n: usize,
    p50: Duration,
    p99: Duration,
    p999: Duration,
    p9999: Duration,
    max: Duration,
    over_10us: usize,
    over_100us: usize,
    over_1ms: usize,
    /// Time spent in calls longer than 10 us
    slow: Duration,
}

impl Tail {
    fn of(mut latencies: Vec<Duration>) -> Self {
        latencies.sort_unstable();
        let l = &latencies;
        let at = |q: f64| l.get(((l.len() as f64 * q) as usize).min(l.len().saturating_sub(1))).copied().unwrap_or_default();
        let over = |t: Duration| l.len() - l.partition_point(|&x| x <= t);
        let from = l.partition_point(|&x| x <= Duration::from_micros(10));
        Self {
            n: l.len(),
            p50: at(0.5),
            p99: at(0.99),
            p999: at(0.999),
            p9999: at(0.9999),
            max: l.last().copied().unwrap_or_default(),
            over_10us: over(Duration::from_micros(10)),
            over_100us: over(Duration::from_micros(100)),
            over_1ms: over(Duration::from_millis(1)),
            slow: l.get(from..).unwrap_or_default().iter().sum(),
        }
    }

    fn print(&self, what: &str) {
        println!(
            "{what:<44} n {:>9}  p50 {:>6} p99 {:>6} p99.9 {:>7} p99.99 {:>8} max {:>9} ns; >10us {:>6} >100us {:>5} >1ms {:>4}; {:>7.1} ms in >10us",
            self.n,
            self.p50.as_nanos(),
            self.p99.as_nanos(),
            self.p999.as_nanos(),
            self.p9999.as_nanos(),
            self.max.as_nanos(),
            self.over_10us,
            self.over_100us,
            self.over_1ms,
            ms(self.slow)
        );
    }
}

fn pushes() -> usize {
    std::env::var("N").ok().and_then(|s| s.parse().ok()).unwrap_or(PUSHES_DEFAULT)
}

/// A store in a new folder under `scratch`, and a run begun in it with `options` and a 1 GHz clock.
fn begin(scratch: &str, options: RunOptions) -> Result<(tempfile::TempDir, Store, StoreWriter), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir_in(scratch)?;
    let store = Store::open(&crate::run_file::project_path(dir.path()), StoreOptions::deterministic())?;
    let mut w = store.begin_run(&series_ingest::record(options.nonce), options)?;
    w.add_clock(&Clock::with_tick_resolution(
        ClockKey(1),
        ClockOrigin::Boot,
        Rate::new(Magnitude::pow10(9)),
        "host".into(),
    )?)?;
    Ok((dir, store, w))
}

/// Live options: the live log, a sync at most every second, pieces of 256 MiB; chunks of 4096 events.
fn live() -> RunOptions {
    RunOptions { chunk_items: 4096, ..RunOptions::live() }
}

/// Push `n` events with ticks 1 ns apart on track `number` of `w`, each timed.
fn push_events(h: &mut eventfull_store::EventsWriter, from: i64, n: usize) -> Result<Vec<Duration>, eventfull_store::StoreError> {
    let payload = [0x5au8; PAYLOAD_BYTES];
    let mut lat = Vec::with_capacity(n);
    for i in 0..(n as u64).cast_signed() {
        let t = Tick(from + i);
        let t0 = Instant::now();
        h.push(t, t, 0, &payload)?;
        lat.push(t0.elapsed());
    }
    Ok(lat)
}

/// One handle, `n` events, a subscriber present.
fn events_one(scratch: &str, what: &str, options: RunOptions, n: usize) -> Result<(), Box<dyn std::error::Error>> {
    let (_dir, store, mut w) = begin(scratch, options)?;
    let _sub = store.subscribe();
    let mut h = w.add_events_track(&events_def(1))?;
    let lat = push_events(&mut h, 0, n)?;
    drop(h);
    let t0 = Instant::now();
    w.close(CloseAs::Closed)?;
    let finish_ms = ms(t0.elapsed());
    Tail::of(lat).print(what);
    println!("{:<44} finish {finish_ms:.1} ms", "");
    Ok(())
}

/// `writers` handles on their own threads, `n` events in all.
fn events_many(scratch: &str, writers: u32, n: usize) -> Result<(), Box<dyn std::error::Error>> {
    let (_dir, store, mut w) = begin(scratch, live())?;
    let _sub = store.subscribe();
    let mut handles = Vec::new();
    for k in 1..=writers {
        handles.push(w.add_events_track(&events_def(k))?);
    }
    let each = n / writers as usize;
    let threads: Vec<_> = handles.into_iter().map(|mut h| std::thread::spawn(move || push_events(&mut h, 0, each))).collect();
    let mut lat = Vec::with_capacity(n);
    for t in threads {
        lat.extend(t.join().map_err(|_e| "a writer panicked")??);
    }
    w.close(CloseAs::Closed)?;
    Tail::of(lat).print(&format!("events, {writers} handles on {writers} threads, live"));
    Ok(())
}

/// One series of i16, batches of [BATCH_SAMPLES], `n` batches, in `chain`.
fn series_one(scratch: &str, chain: SeriesChain, n: usize) -> Result<(), Box<dyn std::error::Error>> {
    let (_dir, _store, mut w) = begin(scratch, live())?;
    let shape = SampleShape::scalar(ww_tape::ElementDesc::of(Element::I16));
    let mut s = w.add_series_track(&series_ingest::def(shape, true), Tick(0), Some(Codec::DELTA), chain)?;
    let batch = series_ingest::noise_i16(BATCH_SAMPLES);
    let mut lat = Vec::with_capacity(n);
    for _ in 0..n {
        let t0 = Instant::now();
        s.push_samples(&batch)?;
        lat.push(t0.elapsed());
    }
    drop(s);
    w.close(CloseAs::Closed)?;
    Tail::of(lat).print(&format!("series i16 x {BATCH_SAMPLES}, summaries, {chain:?} chain, live"));
    Ok(())
}

/// One writer of `n` events and a reader beside it, back to back: snapshot, then a read of the newest items.
fn reads(scratch: &str, n: usize) -> Result<(), Box<dyn std::error::Error>> {
    let (_dir, store, mut w) = begin(scratch, live())?;
    let mut h = w.add_events_track(&events_def(1))?;
    let track = h.live();
    let cache = ChunkCache::new(64 << 20, OpenFiles::new(std::num::NonZeroUsize::new(16).ok_or("16")?));
    let cold = ChunkCache::new(0, OpenFiles::new(std::num::NonZeroUsize::new(16).ok_or("16")?));
    let newest = Arc::new(AtomicU64::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let reader = {
        let (newest, stop) = (Arc::clone(&newest), Arc::clone(&stop));
        std::thread::spawn(move || -> Result<_, eventfull_store::StoreError> {
            let (mut snaps, mut warm, mut cold_reads) = (Vec::new(), Vec::new(), Vec::new());
            while !stop.load(Ordering::Relaxed) {
                // the newest item before the snapshot, so the snapshot holds the range read
                let end = (newest.load(Ordering::Acquire)).cast_signed();
                let t0 = Instant::now();
                let snap = track.snapshot();
                snaps.push(t0.elapsed());
                if let Some(span) = TickSpan::new(Tick(end - READ_ITEMS), Tick(end + 1)) {
                    let c = if snaps.len().is_multiple_of(2) { &cache } else { &cold };
                    let t0 = Instant::now();
                    std::hint::black_box(snap.items(Some(span), c)?.items.len());
                    let took = t0.elapsed();
                    if snaps.len().is_multiple_of(2) {
                        warm.push(took);
                    } else {
                        cold_reads.push(took);
                    }
                }
            }
            Ok((snaps, warm, cold_reads))
        })
    };
    let payload = [0x5au8; PAYLOAD_BYTES];
    let mut lat = Vec::with_capacity(n);
    for i in 0..(n as u64).cast_signed() {
        let t0 = Instant::now();
        h.push(Tick(i), Tick(i), 0, &payload)?;
        lat.push(t0.elapsed());
        newest.store(i as u64, Ordering::Release);
    }
    stop.store(true, Ordering::Relaxed);
    let (snaps, warm, cold_reads) = reader.join().map_err(|_e| "the reader panicked")??;
    drop(h);
    w.close(CloseAs::Closed)?;
    drop(store);
    Tail::of(lat).print("events push, a reader beside, back to back");
    Tail::of(snaps).print("  reader: snapshot of the track");
    Tail::of(warm).print("  reader: newest 2000 items, chunk cache 64 MiB");
    Tail::of(cold_reads).print("  reader: newest 2000 items, no chunk cache");
    Ok(())
}

/// Nanoseconds since `base`, as the atomics between the threads hold them.
fn since(base: Instant) -> u64 {
    base.elapsed().as_nanos() as u64
}

/// A writer pushes [WAIT_ITEMS] items [WAIT_GAP] apart; a reader in `Subscription::wait` and a thread parked until an
/// `on_change` closure unparks it each time how long after the push they woke.
fn waits(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    let (_dir, store, mut w) = begin(scratch, live())?;
    let mut h = w.add_events_track(&events_def(1))?;
    let base = Instant::now();
    let pushed = Arc::new(AtomicU64::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let mut sub = store.subscribe();
    sub.take();
    let waiter = {
        let (pushed, stop) = (Arc::clone(&pushed), Arc::clone(&stop));
        std::thread::spawn(move || {
            let mut lat = Vec::new();
            while !stop.load(Ordering::Relaxed) {
                if !sub.wait(Duration::from_millis(100)).is_empty() {
                    lat.push(Duration::from_nanos(since(base).saturating_sub(pushed.load(Ordering::Acquire))));
                }
            }
            lat
        })
    };
    let parked = {
        let (pushed, stop) = (Arc::clone(&pushed), Arc::clone(&stop));
        let mut sub = store.subscribe();
        // a new subscriber's flag starts raised: the closure runs from the first raise after a look
        sub.take();
        std::thread::spawn(move || {
            let me = std::thread::current();
            let raised = Arc::new(AtomicBool::new(false));
            let r = Arc::clone(&raised);
            sub.on_change(move || {
                r.store(true, Ordering::Release);
                me.unpark();
            });
            let mut lat = Vec::new();
            while !stop.load(Ordering::Relaxed) {
                std::thread::park_timeout(Duration::from_millis(100));
                if raised.swap(false, Ordering::AcqRel) {
                    lat.push(Duration::from_nanos(since(base).saturating_sub(pushed.load(Ordering::Acquire))));
                    // the signal is raised again only after a look
                    sub.take();
                }
            }
            lat
        })
    };
    std::thread::sleep(Duration::from_millis(50));
    let payload = [0x5au8; PAYLOAD_BYTES];
    let mut push_times = Vec::with_capacity(WAIT_ITEMS);
    for i in 0..(WAIT_ITEMS as u64).cast_signed() {
        let next = Instant::now() + WAIT_GAP;
        let t0 = since(base);
        pushed.store(t0, Ordering::Release);
        h.push(Tick(i), Tick(i), 0, &payload)?;
        push_times.push(Duration::from_nanos(since(base) - t0));
        while Instant::now() < next {
            std::hint::spin_loop();
        }
    }
    stop.store(true, Ordering::Relaxed);
    let waited = waiter.join().map_err(|_e| "the waiter panicked")?;
    let woken = parked.join().map_err(|_e| "the parked thread panicked")?;
    drop(h);
    w.close(CloseAs::Closed)?;
    Tail::of(push_times).print("events push, 1 every 50 us, 2 subscribers");
    Tail::of(waited).print("  push to Subscription::wait returning");
    Tail::of(woken).print("  push to on_change closure's thread awake");
    Ok(())
}

/// What a push pays per subscriber: 1M events with 0, 1, 16 and 256 subscribers, each with an `on_change` closure.
fn per_subscriber(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    for subs in [0usize, 1, 16, 256] {
        let (_dir, store, mut w) = begin(scratch, RunOptions { sync: SyncPolicy::None, ..live() })?;
        let hits = Arc::new(AtomicU64::new(0));
        let kept: Vec<_> = (0..subs)
            .map(|_| {
                let s = store.subscribe();
                let hits = Arc::clone(&hits);
                s.on_change(move || {
                    hits.fetch_add(1, Ordering::Relaxed);
                });
                s
            })
            .collect();
        let mut h = w.add_events_track(&events_def(1))?;
        let lat = push_events(&mut h, 0, 1_000_000)?;
        drop((h, kept));
        w.close(CloseAs::Closed)?;
        Tail::of(lat).print(&format!("events push, {subs} subscribers never looking"));
    }
    Ok(())
}

/// What a push pays per item wait on its track: 1M events with 0, 1 and 1000 subscriptions each waiting for a count
/// never reached.
fn per_item_wait(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    for waits in [0usize, 1, 1000] {
        let (_dir, store, mut w) = begin(scratch, RunOptions { sync: SyncPolicy::None, ..live() })?;
        let mut h = w.add_events_track(&events_def(1))?;
        let (run, track) = (w.id(), h.id());
        let mut subs: Vec<_> = (0..waits).map(|_| store.subscribe()).collect();
        let cx = &mut std::task::Context::from_waker(std::task::Waker::noop());
        for s in &mut subs {
            assert!(s.poll_items(run, track, u64::MAX, eventfull_store::Count::Stable, cx).is_pending(), "never reached");
        }
        let lat = push_events(&mut h, 0, 1_000_000)?;
        drop((h, subs));
        w.close(CloseAs::Closed)?;
        Tail::of(lat).print(&format!("events push, {waits} item waits on its track"));
    }
    Ok(())
}

/// The machine's own tail: `n` timed calls that do nothing, so preemption and timer cost show apart from the store.
fn baseline(n: usize) {
    let mut lat = Vec::with_capacity(n);
    for i in 0..n {
        let t0 = Instant::now();
        std::hint::black_box(i);
        lat.push(t0.elapsed());
    }
    Tail::of(lat).print("baseline: a timed call that does nothing");
}

pub(crate) fn run(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    let n = pushes();
    println!("== blocking: every call timed alone, {n} pushes a case, scratch {scratch}");
    baseline(n);
    events_one(scratch, "events, one handle, live", live(), n)?;
    events_one(scratch, "events, one handle, live, no sync", RunOptions { sync: SyncPolicy::None, ..live() }, n)?;
    let cuts = CutPolicy {
        bytes: exact_units::Bytes::new(16 << 20),
        chunks: exact_units::Count::new(0),
        interval: None,
        carry_multiple: 0,
    };
    events_one(scratch, "events, one handle, live, pieces of 16 MiB", RunOptions { cut: cuts, ..live() }, n)?;
    events_many(scratch, 4, n)?;
    series_one(scratch, SeriesChain::Shared, n)?;
    series_one(scratch, SeriesChain::Own, n)?;
    reads(scratch, n)?;
    waits(scratch)?;
    per_subscriber(scratch)?;
    per_item_wait(scratch)
}
