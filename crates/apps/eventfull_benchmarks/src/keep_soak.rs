//! One raw i16 series under a keep rule (CORE-277), recorded at a set rate into a project file, a judge beside it that keeps
//! a stretch now and then: a row a minute, then the whole project opened anew and every sample checked.
//!
//! `keep-soak DIR [SECONDS] [--window-on-disk] [--slow-judge]` writes `DIR/p.wwt` (refused where it is there) and reads
//! it back; `keep-soak DIR check` only reads it back, after a stop. Every sample is a function of its number, so a read
//! compares bit for bit. `SECONDS` is of data, paced to the rate. Env: `RATE` (MB/s, 200), `WINDOW_MIB` (2048),
//! `WAIT_MIB` (2048), `KEPT_MIB` (16384), `KEEP_EVERY_S` (60), `ROW_S` (60), `FREE_GB` (60, the disk keeps that much
//! free: the run stops and closes there), `PACE` (0 writes as fast as it goes).
//!
//! The judge reads nothing: it says what to keep and moves its mark behind the writer. A slow one moves at half the rate.
//!
//! A push is put in a class, outside its time: `say` (the project file was synced to say how far the memory goes), `drop`
//! (a `Dropped` entry was made), `say+drop`, `cut` (a new piece and neither), `chunk` (a chunk written and nothing else),
//! `copy` (the samples went into the open chunk). `say` and `drop` are told by the store's state: another
//! thread makes those entries, so the class says what came during the push, not what the push did. A chunk is written every
//! eighth push. With the window on the disk a cut makes the next piece file; in memory it is every fourth chunk, as the piece
//! files of a trial showed (4 MiB pieces).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use eventfull_core::{KeepOnDisk, KeepRule, KeepWindow, RunId, TrackId};
use eventfull_store::{CloseAs, HoleWhy, KeepHoleWhy, ProjectOptions, RunOptions, SeriesChain, Store, StoreOptions};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick, TickSpan};
use exact_units::{Bytes, Magnitude, Ratio64};
use shrink_wrap::prelude::UNib32;
use ww_tape::{Codec, Element, ElementDesc, GridDefOwned, SampleShape, TrackDefOwned, TrackKindOwned};
use ww_tape_summary::{SeriesStats, SeriesSummarySpec};

type Failed = Box<dyn std::error::Error>;

/// Samples a driver hands over at a time: 128 KiB.
const BATCH: usize = 1 << 16;
/// The length of a kept stretch.
const STRETCH: Duration = Duration::from_millis(200);
/// A chunk's sample bytes, the run writer's default.
const CHUNK_BYTES: u64 = 1 << 20;
/// Pushes that fill one chunk.
const PUSHES_PER_CHUNK: u64 = CHUNK_BYTES / (BATCH as u64 * 2);
/// A piece's bytes in memory at most: the store cuts at a 32nd of the window, up to this.
const MEMORY_PIECE_BYTES_MAX: u64 = 4 << 20;

/// What a run is asked to do.
#[derive(Debug, Clone)]
pub(crate) struct Params {
    pub(crate) dir: PathBuf,
    /// How much data is recorded, as time at the rate
    pub(crate) length: Duration,
    /// MB/s of sample bytes
    pub(crate) rate: u64,
    pub(crate) window: u64,
    pub(crate) wait: u64,
    pub(crate) kept: u64,
    pub(crate) keep_every: Duration,
    pub(crate) row: Duration,
    pub(crate) free: u64,
    pub(crate) window_on_disk: bool,
    pub(crate) slow_judge: bool,
    pub(crate) pace: bool,
}

impl Params {
    fn samples_per_sec(&self) -> u64 {
        self.rate * 1_000_000 / 2
    }

    /// Samples in `time` of data.
    fn samples_in(&self, time: Duration) -> u64 {
        u64::try_from(time.as_millis() * u128::from(self.samples_per_sec()) / 1000).unwrap_or(u64::MAX)
    }

    /// Ticks of 1 ns of sample `n`: a sample is `2000 / rate` ns.
    fn tick(&self, n: u64) -> i64 {
        i64::try_from(u128::from(n) * 2000 / u128::from(self.rate)).unwrap_or(i64::MAX)
    }

    /// The first sample at or after `tick`.
    fn sample_at(&self, tick: i64) -> u64 {
        let n = (u128::from(tick.max(0).unsigned_abs()) * u128::from(self.rate)).div_ceil(2000);
        u64::try_from(n).unwrap_or(u64::MAX)
    }
}

/// The noise every batch is made of: random bytes, which no file system compresses.
struct Noise(Vec<i16>);

impl Noise {
    fn new() -> Self {
        let mut x = 0x9e37_79b9_7f4a_7c15u64;
        Self(
            (0..BATCH)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    (x >> 48).cast_signed_low()
                })
                .collect(),
        )
    }

    /// Batch `k` into `out`: sample `n` of the run is `noise[n % BATCH] ^ key(n / BATCH)`.
    fn batch(&self, k: u64, out: &mut [i16]) {
        let key = (k as i16).wrapping_mul(0x9e37_u16.cast_signed());
        for (o, n) in out.iter_mut().zip(&self.0) {
            *o = n ^ key;
        }
    }

    /// Whether `got`, the samples from number `first` on, are those written.
    fn is_as_written(&self, first: u64, got: &[i16]) -> bool {
        let (mut n, mut left) = (first, got);
        while !left.is_empty() {
            let (k, at) = (n / BATCH as u64, (n % BATCH as u64) as usize);
            let take = (BATCH - at).min(left.len());
            let (now, rest) = left.split_at(take);
            let key = (k as i16).wrapping_mul(0x9e37_u16.cast_signed());
            if !now.iter().zip(&self.0[at..at + take]).all(|(s, n)| *s == n ^ key) {
                return false;
            }
            (n, left) = (n + take as u64, rest);
        }
        true
    }
}

/// `u16` bits as the `i16` of the same bits.
trait LowBits {
    fn cast_signed_low(self) -> i16;
}

impl LowBits for u64 {
    fn cast_signed_low(self) -> i16 {
        (self as u16).cast_signed()
    }
}

fn def(p: &Params) -> Result<TrackDefOwned, Failed> {
    let shape = SampleShape::scalar(ElementDesc::of(Element::I16));
    let period = Ratio64::new(2000, p.rate).ok_or("a period")?;
    Ok(TrackDefOwned {
        number: ww_tape::TrackNum::new(1),
        key: ww_tape::track_key(0x50a6, &[ww_tape::Segment::Name("adc")]),
        clock: ww_tape::ClockNum::new(1),
        dimensions: Vec::new(),
        items: ww_tape::ItemsOwned::Numbers { element: shape.element, unit: None },
        label: "adc".into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Series(GridDefOwned {
            channels: UNib32(shape.channels),
            period,
            scale: Magnitude::ONE,
            summaries: Some(SeriesSummarySpec {
                base_shift: 10,
                stats: SeriesStats::all(shape.element),
                clip: None,
            }),
            media: None,
            axes: Vec::new(),
        }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    })
}

fn rule(p: &Params) -> KeepRule {
    let window = KeepWindow { age: None, bytes: Some(Bytes::new(p.window)) };
    let mut rule = KeepRule::new(window, Bytes::new(p.wait), Bytes::new(p.kept));
    if p.window_on_disk {
        rule.disk = KeepOnDisk::Window;
    }
    rule
}

/// Push waits in µs, by octave and 32 steps in each: percentiles within 3 %.
#[derive(Clone)]
struct Hist {
    bins: Vec<u64>,
    count: u64,
    max: u64,
    sum: u64,
}

impl Default for Hist {
    fn default() -> Self {
        Self { bins: vec![0; 64 * 32], count: 0, max: 0, sum: 0 }
    }
}

impl Hist {
    fn bin(wait: Duration) -> usize {
        let us = u64::try_from(wait.as_micros()).unwrap_or(u64::MAX);
        if us < 32 {
            return us as usize;
        }
        let octave = 63 - us.leading_zeros() as usize;
        (octave - 4) * 32 + ((us >> (octave - 5)) & 31) as usize
    }

    /// The least wait of bin `i`.
    fn low(i: usize) -> u64 {
        if i < 32 {
            return i as u64;
        }
        let octave = i / 32 + 4;
        (32 + (i % 32) as u64) << (octave - 5)
    }

    fn add(&mut self, wait: Duration) {
        let us = u64::try_from(wait.as_micros()).unwrap_or(u64::MAX);
        self.bins[Self::bin(wait)] += 1;
        self.count += 1;
        self.max = self.max.max(us);
        self.sum += us;
    }

    fn merge(&mut self, other: &Self) {
        for (a, b) in self.bins.iter_mut().zip(&other.bins) {
            *a += b;
        }
        self.count += other.count;
        self.max = self.max.max(other.max);
        self.sum += other.sum;
    }

    fn p999(&self) -> u64 {
        let want = self.count - self.count / 1000;
        let mut seen = 0;
        for (i, n) in self.bins.iter().enumerate() {
            seen += n;
            if seen >= want && seen > 0 {
                return Self::low(i);
            }
        }
        0
    }

    /// `count, mean, p99.9, max` in ms.
    fn show(&self) -> String {
        let ms = |us: u64| us as f64 / 1000.0;
        let mean = if self.count == 0 { 0.0 } else { ms(self.sum) / self.count as f64 };
        format!("{} {mean:.2}/{:.1}/{:.1}", self.count, ms(self.p999()), ms(self.max))
    }
}

const CLASSES: [&str; 6] = ["say", "drop", "say+drop", "cut", "chunk", "copy"];

/// What a push did, from what the store says after it.
struct Seen {
    gone: u64,
    said: u64,
    /// Chunks per piece in memory; None with the window on the disk
    piece_chunks: Option<u64>,
    /// The next piece file, in a window on the disk
    next: Option<u64>,
    folder: PathBuf,
}

impl Seen {
    fn new(p: &Params, folder: PathBuf) -> Self {
        let piece_chunks = (!p.window_on_disk).then(|| (p.window / 32).min(MEMORY_PIECE_BYTES_MAX).div_ceil(CHUNK_BYTES).max(1));
        Self { gone: 0, said: 0, piece_chunks, next: None, folder }
    }

    /// The class of push number `k`, just made: an index into [CLASSES].
    fn class(&mut self, store: &Store, at: (RunId, TrackId), k: u64) -> usize {
        let state = store.project().state();
        let (mut gone, mut said) = (0, 0);
        if let Some(keep) = state.runs.get(&at.0).map(|r| &r.keep) {
            gone = keep.holes.get(&at.1).map_or(0, |h| h.iter().map(|h| h.gone.bytes.get()).sum());
            said = keep.in_memory.get(&at.1).map_or(0, |m| m.before);
        }
        let chunk = (k + 1).is_multiple_of(PUSHES_PER_CHUNK).then_some(k / PUSHES_PER_CHUNK);
        let cut = match self.piece_chunks {
            Some(per) => chunk.is_some_and(|c| c.is_multiple_of(per)),
            None => self.new_piece(),
        };
        let class = match (said != self.said, gone != self.gone) {
            (true, false) => 0,
            (false, true) => 1,
            (true, true) => 2,
            _ if cut => 3,
            _ if chunk.is_some() => 4,
            _ => 5,
        };
        (self.gone, self.said) = (gone, said);
        class
    }

    fn new_piece(&mut self) -> bool {
        let next = if let Some(n) = self.next {
            n
        } else {
            let Ok(dir) = std::fs::read_dir(&self.folder) else { return false };
            let seq = dir.filter_map(|e| e.ok()?.file_name().to_str()?.strip_suffix(".wwt")?.parse::<u64>().ok());
            let next = seq.max().map_or(0, |s| s + 1);
            self.next = Some(next);
            next
        };
        let is_there = self.folder.join(format!("{next:08}.wwt")).exists();
        if is_there {
            self.next = Some(next + 1);
        }
        is_there
    }
}

/// VmRSS or VmHWM of this process, bytes.
fn memory(field: &str) -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let line = status.lines().find_map(|l| l.strip_prefix(field));
    let kb = line.and_then(|l| l.split_whitespace().next());
    kb.and_then(|k| k.parse::<u64>().ok()).unwrap_or(0) * 1024
}

/// Bytes this process caused to be written to storage.
fn written() -> u64 {
    let io = std::fs::read_to_string("/proc/self/io").unwrap_or_default();
    let line = io.lines().find_map(|l| l.strip_prefix("write_bytes:"));
    line.and_then(|l| l.trim().parse().ok()).unwrap_or(0)
}

/// Bytes the files under `dir` take on the disk.
fn on_disk(dir: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    entries
        .filter_map(Result::ok)
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => on_disk(&e.path()),
            Ok(m) => m.blocks() * 512,
            Err(_) => 0,
        })
        .sum()
}

fn free(dir: &Path) -> Result<u64, Failed> {
    let s = rustix::fs::statvfs(dir)?;
    Ok(s.f_bavail * s.f_frsize)
}

/// A judge beside the writer: it names a stretch of [STRETCH] every `keep_every` of data and moves its mark after.
fn judge(store: &Store, at: (RunId, TrackId), p: &Params, (pushed, is_done): (&AtomicU64, &AtomicBool)) -> Result<(u64, u64), Failed> {
    let mut judge = store.add_judge(at, "soak")?;
    let (every, len) = (p.samples_in(p.keep_every), p.samples_in(STRETCH));
    let mut next = every / 2;
    let (mut named, mut gone) = (0, 0);
    loop {
        let done = is_done.load(Ordering::Acquire);
        let written = pushed.load(Ordering::Acquire);
        // a slow one has looked at half of what came
        let looked = if p.slow_judge && !done { written / 2 } else { written };
        while next + len <= looked {
            let span = TickSpan::new(Tick(p.tick(next)), Tick(p.tick(next + len))).ok_or("a span")?;
            let kept = judge.keep(span, None, Some("soak"))?;
            named += 1;
            gone += u64::from(!kept.gone.is_empty());
            next += every;
        }
        judge.passed(Tick(p.tick(looked.min(next))))?;
        if done {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    judge.finished();
    Ok((named, gone))
}

pub(crate) fn record(p: &Params) -> Result<(), Failed> {
    let path = p.dir.join("p.wwt");
    if path.exists() {
        return Err(format!("{} is there", path.display()).into());
    }
    std::fs::create_dir_all(&p.dir)?;
    let actor = eventfull_core::Actor { id: eventfull_core::ActorId(1), session: 0 };
    let store = Store::open(&path, StoreOptions::new(ProjectOptions::new(actor, "keep-soak")))?;
    let mut w = store.begin_run(&crate::series_ingest::record(1), RunOptions::live())?;
    let clock = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "adc".into())?;
    w.add_clock(&clock)?;
    let def = def(p)?;
    let mut series = w.add_series_track(&def, Tick(0), Some(Codec::RAW), SeriesChain::Pieces)?;
    let at = (w.id(), eventfull_store::describe::track_def_id(&def));
    store.set_keep_rule(None, at, rule(p))?;
    store.set_current(at.0)?;
    let folder = eventfull_store::layout::stream_folder(&eventfull_store::layout::files_dir(&path), at.0, at.1);
    let noise = Noise::new();
    let mut batch = vec![0_i16; BATCH];
    let total = p.samples_in(p.length) / BATCH as u64;
    let (pushed, is_done) = (AtomicU64::new(0), AtomicBool::new(false));
    println!(
        "# keep-soak: {} MB/s, {} s, window {} MiB {}, wait {} MiB, kept {} MiB, a stretch of {} ms every {} s{}",
        p.rate,
        p.length.as_secs(),
        p.window >> 20,
        if p.window_on_disk { "on disk" } else { "in memory" },
        p.wait >> 20,
        p.kept >> 20,
        STRETCH.as_millis(),
        p.keep_every.as_secs(),
        if p.slow_judge { ", slow judge" } else { "" }
    );
    println!("# waits: count mean/p99.9/max ms per class of push; GB = 1e9 bytes");
    println!("min  MB/s  behind_ms  rss_MiB  disk_GB  written_GB  prj_MiB  holes  kept  {}", CLASSES.join("  "));
    let (all, named) = std::thread::scope(|scope| {
        let worker = scope.spawn(|| judge(&store, at, p, (&pushed, &is_done)).map_err(|e| e.to_string()));
        let run = (|| -> Result<[Hist; 6], Failed> {
            let mut all: [Hist; 6] = Default::default();
            let mut row: [Hist; 6] = Default::default();
            let mut seen = Seen::new(p, folder.clone());
            let row_batches = (p.samples_in(p.row) / BATCH as u64).max(1);
            let start = Instant::now();
            let (mut row_start, mut behind, mut checked) = (Instant::now(), Duration::ZERO, Instant::now());
            for k in 0..total {
                if p.pace {
                    let due = Duration::from_secs_f64((k * BATCH as u64) as f64 / p.samples_per_sec() as f64);
                    let at = start.elapsed();
                    match due.checked_sub(at) {
                        Some(wait) => std::thread::sleep(wait),
                        None => behind = behind.max(at.saturating_sub(due)),
                    }
                }
                noise.batch(k, &mut batch);
                let from = Instant::now();
                series.push_samples(&batch)?;
                let wait = from.elapsed();
                pushed.store((k + 1) * BATCH as u64, Ordering::Release);
                row[seen.class(&store, at, k)].add(wait);
                if checked.elapsed() >= Duration::from_secs(1) {
                    checked = Instant::now();
                    if free(&p.dir)? < p.free {
                        println!("# STOP: less than {} GB free", p.free / 1_000_000_000);
                        break;
                    }
                }
                // what is left after the last whole row counts in the totals alone
                if (k + 1) % row_batches == 0 {
                    let mbps = (row_batches * BATCH as u64 * 2) as f64 / row_start.elapsed().as_secs_f64() / 1e6;
                    let state = store.project().state();
                    let keep = state.runs.get(&at.0).map(|r| &r.keep);
                    let holes = keep.and_then(|k| k.holes.get(&at.1)).map_or(0, |h| h.iter().count());
                    let kept = keep.map_or(0, |k| k.kept.len());
                    println!(
                        "{:>3}  {mbps:>4.0}  {:>9}  {:>7}  {:>7.2}  {:>10.1}  {:>7.2}  {holes:>5}  {kept:>4}  {}",
                        (k + 1) / row_batches,
                        behind.as_millis(),
                        memory("VmRSS:") >> 20,
                        on_disk(&p.dir) as f64 / 1e9,
                        written() as f64 / 1e9,
                        std::fs::metadata(&path)?.len() as f64 / f64::from(1 << 20),
                        row.each_ref().map(Hist::show).join("  ")
                    );
                    for (a, r) in all.iter_mut().zip(&mut row) {
                        a.merge(r);
                        *r = Hist::default();
                    }
                    (row_start, behind) = (Instant::now(), Duration::ZERO);
                }
            }
            for (a, r) in all.iter_mut().zip(&row) {
                a.merge(r);
            }
            Ok(all)
        })();
        is_done.store(true, Ordering::Release);
        let named = worker
            .join()
            .map_err(|_panic| "the judge panicked")
            .and_then(|r| r.map_err(|_e| "the judge failed"));
        (run, named)
    });
    let all = all?;
    let (named, gone) = named?;
    for (name, h) in CLASSES.iter().zip(&all) {
        println!("# all {name}: {}", h.show());
    }
    println!("# judge named {named}, {gone} of them after a part was gone");
    println!("# rss peak {} MiB, written {:.1} GB", memory("VmHWM:") >> 20, written() as f64 / 1e9);
    if let Some(now) = store.keep_now(at) {
        let w = now.waits;
        for (what, of) in [
            ("syncs", w.syncs),
            ("numbers", w.numbers),
            ("drops", w.drops),
            ("a slow disk", w.throttled),
        ] {
            println!("# writer waited for {what}: {} times, longest {:.1} ms", of.times, of.longest.get() as f64 / 1e6);
        }
    }
    drop(series);
    let from = Instant::now();
    w.close(CloseAs::Closed)?;
    println!("# close of the run {:.2} s", from.elapsed().as_secs_f64());
    let from = Instant::now();
    store.close()?;
    println!("# close of the project {:.2} s", from.elapsed().as_secs_f64());
    println!(
        "# project file {} bytes, all files {:.3} GB, written in all {:.1} GB",
        std::fs::metadata(&path)?.len(),
        on_disk(&p.dir) as f64 / 1e9,
        written() as f64 / 1e9
    );
    check(p, Some(total * BATCH as u64))
}

/// Open the project of `p` anew and check every sample: as written, or in a hole of a keep rule that says why. `total` is what
/// was pushed; None after a stop, where the track ends where its holes and samples do.
pub(crate) fn check(p: &Params, total: Option<u64>) -> Result<(), Failed> {
    let from = Instant::now();
    let store = Store::open(&p.dir.join("p.wwt"), StoreOptions::new(ProjectOptions::deterministic()))?;
    println!("# open {:.2} s", from.elapsed().as_secs_f64());
    let from = Instant::now();
    let state = store.project().state();
    let (run, keep) = state.runs.iter().find(|(_, r)| !r.keep.holes.is_empty() || !r.keep.kept.is_empty()).map_or_else(
        || state.runs.iter().next().map(|(id, r)| (*id, r.keep.clone())).ok_or("no run"),
        |(id, r)| Ok((*id, r.keep.clone())),
    )?;
    let track = eventfull_store::describe::track_def_id(&def(p)?);
    let reader = store.read_run(run)?;
    let chain = reader.chain_of(track);
    if !chain.damage().is_empty() {
        return Err(format!("damage: {:?}", chain.damage()).into());
    }
    // every read sample, as ranges that join
    let noise = Noise::new();
    let mut read: Vec<(u64, u64)> = Vec::new();
    let mut wrong = 0_u64;
    let mut buf = Vec::new();
    let visited = chain.visit_samples::<i16>(track, None, &mut buf, |first, values, suspect| {
        if suspect || !noise.is_as_written(first, values) {
            wrong += values.len() as u64;
        }
        let end = first + values.len() as u64;
        match read.last_mut() {
            Some(last) if last.1 == first => last.1 = end,
            _ => read.push((first, end)),
        }
    })?;
    if let Some(damage) = visited.stopped {
        return Err(format!("the read stopped: {damage:?}").into());
    }
    let holes = store.dropped_by_rules(run, track);
    let mut why: BTreeMap<&str, (u64, u64)> = BTreeMap::new();
    for h in &holes {
        let name = match h.why {
            KeepHoleWhy::PastWindow(_) => "past the window",
            KeepHoleWhy::Unjudged(_) => "unjudged",
            KeepHoleWhy::KeptFull(_) => "kept full",
            KeepHoleWhy::LetGo(_) => "let go",
            KeepHoleWhy::NotOnDisk(_) => "not on disk",
            _ => "newer",
        };
        let of = why.entry(name).or_default();
        (of.0, of.1) = (of.0 + 1, of.1 + h.items.1 - h.items.0);
    }
    let timeline = store.timeline()?.track(track)?.holes(None);
    let unnamed: Vec<_> = timeline.iter().filter(|h| !matches!(h.why, HoleWhy::Dropped(_))).collect();
    // what is read and what is a hole cover the samples once
    let mut parts: Vec<(u64, u64, bool)> = read.iter().map(|r| (r.0, r.1, false)).collect();
    parts.extend(holes.iter().map(|h| (h.items.0, h.items.1, true)));
    parts.sort_unstable();
    let mut at = 0;
    let (mut missing, mut double) = (0, 0);
    for (first, end, is_hole) in parts {
        if first > at {
            missing += first - at;
        } else if !is_hole || end > at {
            double += at.saturating_sub(first).min(end - first);
        }
        at = at.max(end);
    }
    // a hole of samples a stop took says the most there can have been
    let short = total.map_or(0, |t| t.abs_diff(at));
    let samples: u64 = read.iter().map(|r| r.1 - r.0).sum();
    println!(
        "# read {samples} samples of {at} in {:.1} s; holes {} {why:?}",
        from.elapsed().as_secs_f64(),
        holes.len()
    );
    // each kept stretch: read whole, or how much of it a hole says
    let (mut whole, mut parted) = (0, Vec::new());
    for stretch in keep.kept.values() {
        for span in stretch.spans.iter().filter(|s| s.track == track) {
            let (a, b) = (p.sample_at(span.span.start().0), p.sample_at(span.span.end().0).min(at));
            let got: u64 = read.iter().map(|r| r.1.min(b).saturating_sub(r.0.max(a))).sum();
            if got == b.saturating_sub(a) {
                whole += 1;
            } else {
                parted.push((a, b, b - a - got));
            }
        }
    }
    println!(
        "# kept stretches {}: {whole} read whole, {} not (first, end, lost samples): {:?}",
        keep.kept.len(),
        parted.len(),
        parted.iter().take(5).collect::<Vec<_>>()
    );
    println!(
        "# wrong {wrong}, missing without a hole {missing}, twice {double}, short of the pushes {short}, holes not of a rule {}",
        unnamed.len()
    );
    store.close()?;
    // a stop may take a stretch of the window, which its hole says; nothing else may
    let lost = total.is_some() && !p.slow_judge && !parted.is_empty();
    if wrong + missing + double + short != 0 || !unnamed.is_empty() || lost {
        return Err("WRONG: see the lines above".into());
    }
    println!("# ok");
    Ok(())
}

fn env(name: &str, default: u64) -> Result<u64, Failed> {
    Ok(std::env::var(name).ok().map(|v| v.parse()).transpose()?.unwrap_or(default))
}

pub(crate) fn run(args: &[String]) -> Result<(), Failed> {
    let flag = |f: &str| args.iter().any(|a| a == f);
    let mut plain = args.iter().filter(|a| !a.starts_with("--"));
    let dir = plain.next().ok_or("keep-soak DIR [SECONDS | check] [--window-on-disk] [--slow-judge]")?;
    let second = plain.next().map(String::as_str);
    let slow = flag("--slow-judge");
    let p = Params {
        dir: dir.into(),
        length: Duration::from_secs(second.filter(|s| *s != "check").map(str::parse).transpose()?.unwrap_or(3600)),
        rate: env("RATE", 200)?,
        window: env("WINDOW_MIB", 2048)? << 20,
        wait: env("WAIT_MIB", 2048)? << 20,
        kept: env("KEPT_MIB", 16384)? << 20,
        keep_every: Duration::from_secs(env("KEEP_EVERY_S", 60)?),
        row: Duration::from_secs(env("ROW_S", 60)?),
        free: env("FREE_GB", 60)? * 1_000_000_000,
        window_on_disk: flag("--window-on-disk"),
        slow_judge: slow,
        pace: env("PACE", 1)? != 0,
    };
    match second {
        Some("check") => check(&p, None),
        _ => record(&p),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A few seconds of data at a low rate, as fast as it goes: the window in memory, then on the disk. No judge is behind so
    /// far that data goes unjudged, so every kept stretch reads whole.
    #[test]
    fn a_short_soak_reads_every_kept_stretch() {
        for window_on_disk in [false, true] {
            let dir = tempfile::tempdir().expect("scratch");
            let p = Params {
                dir: dir.path().join("soak"),
                length: Duration::from_secs(12),
                rate: 2,
                window: 4 << 20,
                wait: 1 << 30,
                kept: 1 << 30,
                keep_every: Duration::from_secs(4),
                row: Duration::from_secs(6),
                free: 0,
                window_on_disk,
                slow_judge: false,
                pace: false,
            };
            record(&p).expect("a run that reads back");
        }
    }

    #[test]
    fn a_wrong_sample_is_told() {
        let noise = Noise::new();
        let mut batch = vec![0; BATCH];
        noise.batch(3, &mut batch);
        assert!(noise.is_as_written(3 * BATCH as u64, &batch));
        batch[17] ^= 1;
        assert!(!noise.is_as_written(3 * BATCH as u64, &batch));
        assert!(!noise.is_as_written(2 * BATCH as u64, &batch));
    }

    #[test]
    fn percentiles_are_within_their_step() {
        let mut h = Hist::default();
        for us in 1..=10_000 {
            h.add(Duration::from_micros(us));
        }
        assert!((9600..=10_000).contains(&h.p999()), "{}", h.p999());
        assert_eq!(h.max, 10_000);
    }
}
