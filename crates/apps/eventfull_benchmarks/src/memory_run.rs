//! A self-performance recording kept in memory at a bound (the default, [MEMORY_BYTES_DEFAULT](eventfull_store::MEMORY_BYTES_DEFAULT), or the one given), as
//! the recorder writes it: four series on a 1 ms grid (frame, store, memory, ingest) filled by 60 Hz frames, a flush
//! each second. At self-perf's rate the values barely change and a hitch comes each second; at the high rate every
//! value is random and a hitch comes each frame, so the bound drops pieces about 30 times as often. A reader in the
//! process follows it after each flush (`ChainReader::refresh`, then each series lane's `SeriesTrack::refresh`), each
//! follow timed: those of a second whose bound dropped pieces, of one that started a piece, and the others.
//!
//! Phases: until the bound first drops a piece, with the process's peak resident set; then on, the resident set taken
//! after each drop, until it was flat for [FLAT_DROPS] drops (no new peak) or [DROPS_MAX] drops; then on until a second
//! reader, opened and never refreshed, holds only pieces the bound dropped: what a reader that stops following adds.

use std::time::{Duration, Instant};

use eventfull_core::ProducerOwned;
use eventfull_store::{
    ChainReader, CloseAs, EventsWriter, MemoryBound, MemoryChain, ProjectOptions, ReadMode, RunFile, RunOptions, RunWriter, SeriesChain,
    SeriesWriter,
};
use eventfull_time::Tick;
use eventfull_view::series::SeriesTrack;
use exact_units::{Magnitude, Ratio64};
use shrink_wrap::prelude::UNib32;
use ww_tape::summary::{SeriesStats, SeriesSummarySpec};
use ww_tape::{DimensionOwned, Element, ElementDesc, GridDefOwned, TrackDefOwned, TrackKindOwned};
use ww_version::{FullVersionOwned, VersionOwned};

/// Ticks of the 1 ns clock in a millisecond.
const NS_PER_MS: i64 = 1_000_000;
/// Frames a second, each filling the grid points since the one before.
const FPS: i64 = 60;
/// Drops without a new peak of the resident set that end the second phase.
const FLAT_DROPS: u64 = 256;
/// Most drops of the second phase.
const DROPS_MAX: u64 = 8192;

/// How fast the recording fills its bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rate {
    /// Self-perf's: values that barely change, a hitch a second.
    Perf,
    /// Random values, a hitch a frame.
    High,
}

impl std::str::FromStr for Rate {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "perf" => Ok(Self::Perf),
            "high" => Ok(Self::High),
            _ => Err(format!("rate {s}: perf or high")),
        }
    }
}

/// Values that look random, the same each run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn f32(&mut self) -> f32 {
        (self.next() >> 40) as f32 / 1000.0
    }
}

fn track(number: u32, label: &str, kind: TrackKindOwned) -> TrackDefOwned {
    TrackDefOwned {
        number: ww_tape::TrackNum::new(number),
        key: ww_tape::track_key(0xbe9c, &[ww_tape::Segment::Name(label)]),
        clock: ww_tape::ClockNum::new(1),
        dimensions: vec![DimensionOwned { name: "bench".into(), value: label.into() }],
        items: ww_tape::ItemsOwned::WireWeaver {
            api: FullVersionOwned::new("eventfull_benchmarks".into(), VersionOwned::new(1, 0, 0)),
            bundle: vec![],
            path: vec![UNib32(number)],
            keys: vec![],
            item: None,
            wire: Some(ww_tape::WireVersion::new(1, 0)),
        },
        label: label.into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind,
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// A series as the recorder's: `channels` of `element` on a 1 ms grid, summaries from 64 samples a node.
fn series(number: u32, label: &str, channels: u32, element: Element, scale: Magnitude) -> TrackDefOwned {
    let kind = TrackKindOwned::Series(GridDefOwned {
        channels: shrink_wrap::UNib32(channels),
        period: Ratio64::new(1_000_000, 1).expect("positive"),
        scale,
        summaries: Some(SeriesSummarySpec {
            base_shift: 6,
            stats: SeriesStats::all(ElementDesc::of(element)),
            clip: None,
        }),
        media: None,
        axes: Vec::new(),
    });
    TrackDefOwned {
        items: ww_tape::ItemsOwned::Numbers { element: ElementDesc::of(element), unit: None },
        ..track(number, label, kind)
    }
}

/// The recording's writer, its tracks' handles and the time it is at.
struct Recording {
    run: RunFile,
    frame: SeriesWriter,
    store: SeriesWriter,
    memory: SeriesWriter,
    ingest: SeriesWriter,
    hitch: EventsWriter,
    /// Grid points filled so far
    filled: i64,
    rate: Rate,
    rng: Rng,
}

impl Recording {
    fn new(bytes_max: u64, rate: Rate) -> Result<Self, Box<dyn std::error::Error>> {
        let record = eventfull_core::RunRecordOwned {
            producer: ProducerOwned {
                id: "memory-run-bench".into(),
                version: FullVersionOwned::new("eventfull_benchmarks".into(), VersionOwned::new(0, 1, 0)),
                git_sha: String::new(),
            },
            settings: None,
            inputs: vec![],
            covers: None,
            application: None,
            aliases: Vec::new(),
            covers_parts: Vec::new(),
        };
        let options = RunOptions {
            lineage: None,
            sync: ww_tape::SyncPolicy::None,
            ..RunOptions::live()
        };
        let mut run = RunFile::memory(ProjectOptions::deterministic(), MemoryBound::dropping(bytes_max), &record, options)?;
        run.add_clock(&eventfull_selfperf::host::clock()?)?;
        let hitch_kind = TrackKindOwned::Events(eventfull_core::EventsDef { ends: eventfull_core::Ends::Spans, flags: true });
        let hitch = run.add_events_track(&track(1, "hitch", hitch_kind))?;
        let ms = Magnitude::pow10(-3);
        let mut add = |n, label, channels, element, scale| {
            run.add_series_track(&series(n, label, channels, element, scale), Tick(0), None, SeriesChain::Shared)
        };
        let frame = add(2, "frame", 4, Element::F32, ms)?;
        let store = add(3, "store", 2, Element::F32, ms)?;
        let memory = add(4, "memory", 3, Element::U64, Magnitude::pow10(0))?;
        let ingest = add(5, "ingest", 1, Element::F32, Magnitude::pow10(0))?;
        Ok(Self {
            run,
            frame,
            store,
            memory,
            ingest,
            hitch,
            filled: 0,
            rate,
            rng: Rng(0x9e37_79b9_7f4a_7c15),
        })
    }

    /// Closes the recording: drops its handles, then finishes the run.
    fn close(self) -> Result<(), Box<dyn std::error::Error>> {
        let Self { run, frame, store, memory, ingest, hitch, .. } = self;
        drop((frame, store, memory, ingest, hitch));
        run.close(CloseAs::Closed)?;
        Ok(())
    }

    /// One second of frames, then a flush.
    fn second(&mut self, s: i64) -> Result<(), Box<dyn std::error::Error>> {
        for f in 0..FPS {
            let end = (s * FPS + f + 1) * 1000 / FPS;
            let n = usize::try_from(end - self.filled)?;
            if self.rate == Rate::High {
                self.random_frame(n)?;
                self.filled = end;
                continue;
            }
            let hitch = f == 0;
            let cpu = if hitch { 20_000.0 } else { 4_000.0 + (s % 7) as f32 };
            let frame = [cpu, 16_667.0, 2_000.0, 9.0 + (f % 3) as f32];
            self.frame.push_flagged(&frame.repeat(n), 0)?;
            self.store.push_flagged(&[1.5f32 + (f % 5) as f32, 0.25].repeat(n), 0)?;
            let resident = (300u64 << 20) + u64::try_from(s * 4096 + f)?;
            self.memory.push_flagged(&[resident, 64 << 20, 1 << 20].repeat(n), 0)?;
            self.ingest.push_flagged(&[96_000.0f32].repeat(n), 0)?;
            if hitch {
                let at = s * 1000 * NS_PER_MS;
                self.hitch.push(Tick(at), Tick(at + 20 * NS_PER_MS), 1, b"phase.current lane 20 ms over budget")?;
            }
            self.filled = end;
        }
        self.frame.seal()?;
        self.store.seal()?;
        self.memory.seal()?;
        self.ingest.seal()?;
        self.hitch.seal()?;
        Ok(())
    }

    /// A frame of `n` grid points of random values, and a hitch.
    fn random_frame(&mut self, n: usize) -> Result<(), Box<dyn std::error::Error>> {
        let frame: Vec<f32> = (0..n * 4).map(|_| self.rng.f32()).collect();
        let store: Vec<f32> = (0..n * 2).map(|_| self.rng.f32()).collect();
        let memory: Vec<u64> = (0..n * 3).map(|_| self.rng.next()).collect();
        let ingest: Vec<f32> = (0..n).map(|_| self.rng.f32()).collect();
        self.frame.push_flagged(&frame, 0)?;
        self.store.push_flagged(&store, 0)?;
        self.memory.push_flagged(&memory, 0)?;
        self.ingest.push_flagged(&ingest, 0)?;
        let at = self.filled * NS_PER_MS;
        self.hitch.push(Tick(at), Tick(at + 20 * NS_PER_MS), 1, b"phase.current lane 20 ms over budget")?;
        Ok(())
    }
}

/// A reader following the recording as the Live page does: the chain and its series lanes.
struct Follower {
    chain: ChainReader<MemoryChain>,
    lanes: Vec<SeriesTrack>,
}

impl Follower {
    fn new(run: &RunWriter) -> Result<Self, Box<dyn std::error::Error>> {
        let chain = ChainReader::open_as(run.memory_chain()?.ok_or("a run in memory")?, ReadMode::Prefix, run.owner())?;
        let lanes = chain
            .tracks()
            .filter(|(_, d)| d.is_some_and(|d| matches!(d.kind, TrackKindOwned::Series(_))))
            .map(|(t, _)| SeriesTrack::open(&chain, t))
            .collect::<Result<_, _>>()?;
        Ok(Self { chain, lanes })
    }

    /// Follow the chain after a flush: the time of the chain's refresh and of the lanes', and whether the chain
    /// was read again whole.
    fn follow(&mut self) -> Result<Followed, Box<dyn std::error::Error>> {
        let t = Instant::now();
        let r = self.chain.refresh()?;
        let refresh = t.elapsed();
        let t = Instant::now();
        for lane in &mut self.lanes {
            if r.tracks.contains(&lane.track()) {
                lane.refresh(&self.chain)?;
            }
        }
        Ok(Followed {
            refresh,
            lanes: t.elapsed(),
            reopened: r.reopened,
            kind: Kind::Plain,
        })
    }
}

/// What the run did in a second followed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Its pieces stayed.
    Plain,
    /// It started a piece and dropped none.
    Cut,
    /// Its bound dropped pieces.
    Drop,
}

/// One follow, timed.
#[derive(Debug, Clone, Copy)]
struct Followed {
    refresh: Duration,
    lanes: Duration,
    reopened: bool,
    kind: Kind,
}

/// The value of `key` in `/proc/self/status`, kB, as bytes.
pub(crate) fn status_bytes(key: &str) -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with(key))?;
    let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb << 10)
}

/// Start the process's peak resident set again from the resident set now (Linux 4.0 on); false where it can't.
pub(crate) fn reset_peak() -> bool {
    std::fs::write("/proc/self/clear_refs", "5").is_ok()
}

pub(crate) fn mib(bytes: Option<u64>) -> String {
    bytes.map_or_else(|| "?".to_owned(), |b| format!("{:.1} MiB", b as f64 / f64::from(1 << 20)))
}

fn line(what: &str, times: &mut [Duration]) -> String {
    if times.is_empty() {
        return format!("{what}: none");
    }
    times.sort();
    let at = |q: f64| times[((times.len() - 1) as f64 * q) as usize].as_secs_f64() * 1e6;
    format!(
        "{what}: {} follows, median {:.0} us, p99 {:.0} us, max {:.0} us",
        times.len(),
        at(0.5),
        at(0.99),
        at(1.0)
    )
}

/// The pieces the run's bound dropped so far, and the next piece's seq.
fn pieces(run: &RunWriter) -> Result<(u64, u64), Box<dyn std::error::Error>> {
    let held = run.memory_held().ok_or("a run in memory")??;
    Ok((held.dropped_pieces, held.first_piece + held.pieces))
}

/// One more second recorded, and followed when there is a follower.
fn step(rec: &mut Recording, follower: Option<&mut Follower>, s: i64) -> Result<Option<Followed>, Box<dyn std::error::Error>> {
    let before = pieces(&rec.run)?;
    rec.second(s)?;
    let Some(follower) = follower else { return Ok(None) };
    let mut f = follower.follow()?;
    let now = pieces(&rec.run)?;
    f.kind = match (now.0 != before.0, now.1 != before.1) {
        (true, _) => Kind::Drop,
        (false, true) => Kind::Cut,
        (false, false) => Kind::Plain,
    };
    Ok(Some(f))
}

/// The follows of `kind`: their whole time, the refresh's alone, and the lanes'.
fn lines(kind: Kind, all: &[Followed]) -> String {
    let of: Vec<Followed> = all.iter().filter(|f| f.kind == kind).copied().collect();
    let mut total: Vec<Duration> = of.iter().map(|f| f.refresh + f.lanes).collect();
    let mut refresh: Vec<Duration> = of.iter().map(|f| f.refresh).collect();
    let mut lanes: Vec<Duration> = of.iter().map(|f| f.lanes).collect();
    format!(
        "{kind:?}: {}\n    {}\n    {}",
        line("follow", &mut total),
        line("refresh", &mut refresh),
        line("lanes", &mut lanes)
    )
}

/// The run's resident set at bound `bytes_max` and rate `rate`: the run alone when `follow` is false, else with a
/// follower.
pub(crate) fn run(follow: bool, bytes_max: u64, rate: Rate) -> Result<(), Box<dyn std::error::Error>> {
    let mut rec = Recording::new(bytes_max, rate)?;
    rec.second(0)?;
    let mut follower = if follow { Some(Follower::new(&rec.run)?) } else { None };
    let peak = if reset_peak() { "peak" } else { "process peak" };
    let before = status_bytes("VmRSS:");
    let mut follows = Vec::new();
    let mut s = 1;
    // until the bound first drops a piece
    while pieces(&rec.run)?.0 == 0 {
        follows.extend(step(&mut rec, follower.as_mut(), s)?);
        s += 1;
    }
    let who = if follow {
        "a follow after each 1 s flush"
    } else {
        "the writer alone"
    };
    println!("== memory run at {} MiB, {rate:?} rate, self-perf's tracks, {who}", bytes_max >> 20);
    println!(
        "bound reached at {} s: resident {} before, {peak} {} (VmHWM)",
        s,
        mib(before),
        mib(status_bytes("VmHWM:"))
    );
    // on until the resident set stopped making new peaks
    let reached = status_bytes("VmRSS:").unwrap_or(0);
    let (mut high, mut high_at, mut drops) = (reached, 0, 0);
    while drops - high_at < FLAT_DROPS && drops < DROPS_MAX {
        let before = pieces(&rec.run)?.0;
        follows.extend(step(&mut rec, follower.as_mut(), s)?);
        s += 1;
        let now = pieces(&rec.run)?.0;
        if now == before {
            continue;
        }
        drops = now;
        let rss = status_bytes("VmRSS:").unwrap_or(0);
        if rss > high {
            (high, high_at) = (rss, drops);
        }
    }
    let held = rec.run.memory_held().ok_or("a run in memory")??;
    println!(
        "{} s, {} drops ({} dropped): resident {} at the first drop, {} now, highest {} at drop {high_at}; {} held in {} pieces; {} read again whole",
        s,
        held.dropped_pieces,
        mib(Some(held.dropped_bytes)),
        mib(Some(reached)),
        mib(status_bytes("VmRSS:")),
        mib(Some(high)),
        mib(Some(held.bytes)),
        held.pieces,
        follows.iter().filter(|f| f.reopened).count()
    );
    if let Some(follower) = follower.as_mut() {
        for kind in [Kind::Drop, Kind::Cut, Kind::Plain] {
            println!("  {}", lines(kind, &follows));
        }
        // a reader that stops following holds the pieces it found
        let stale = Follower::new(&rec.run)?;
        reset_peak();
        let at = status_bytes("VmRSS:");
        let first = pieces(&rec.run)?.0;
        while pieces(&rec.run)?.0 < first + stale.chain.pieces().len() as u64 {
            step(&mut rec, Some(follower), s)?;
            s += 1;
        }
        println!(
            "until every piece of a reader never refreshed was dropped: resident {} at its open, {peak} {}, it holds {} pieces",
            mib(at),
            mib(status_bytes("VmHWM:")),
            stale.chain.pieces().len()
        );
    }
    rec.close()
}
