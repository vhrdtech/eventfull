//! What keep rules (CORE-277) cost: a search over many holes, and a push into a project in memory.
//!
//! Holes: runs of 1000 up to 100 000 holes that touch no other, each question's mean time. Pushes: complex i16 samples as
//! [series_ingest](crate::series_ingest) writes them, into a project in memory that drops its oldest pieces. Beside the
//! wall time stands the processor time of every thread, which another program's load changes less.

use std::hint::black_box;
use std::time::Instant;

use eventfull_core::{
    Actor, ActorId, CallOwned, DropWhyOwned, DroppedOwned, DroppedSpan, EntryRef, FactRef, KeepRule, KeepRuleFrom, KeepWindow, KeptSpan,
    KeptStretchOwned, NamedByOwned, ProjectId, ProjectModel, RunId, SetKeepRule, TrackId, TracksOwned,
};
use eventfull_store::{CloseAs, MemoryBound, ProjectOptions, RunFile, RunOptions, SeriesChain};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick, TickSpan};
use exact_units::{Bytes, Magnitude, Nanos};
use ww_tape::{Codec, Element, ElementDesc, SampleShape};

use crate::series_ingest::{def, noise_i16, record};

/// Questions asked of each number of holes.
const QUESTIONS: u32 = 10_000;
/// Bytes of samples each push case writes.
const BYTES: usize = 2 << 30;
/// Times each push case runs; the fastest counts.
const ROUNDS: usize = 3;
/// Frames a driver hands over at a time.
const BATCH_FRAMES: usize = 16 * 1024;
const RUN: RunId = RunId { record: [1; 16], nonce: 0 };
const TRACK: TrackId = TrackId(1);
const ACTOR: Actor = Actor { id: ActorId(1), session: 0 };

type Failed = Box<dyn std::error::Error>;

/// Hole `n`: an item, then one that stays, ten ticks each; every tenth ten holes back in time, as late items are.
fn hole(n: u64) -> Result<DroppedSpan, Failed> {
    let place = if n % 10 == 9 { n.saturating_sub(10) } else { n };
    let start = i64::try_from(place)? * 20;
    let span = TickSpan::new(Tick(start), Tick(start + 10)).ok_or("in order")?;
    Ok(DroppedSpan { span, first: n * 2, end: n * 2 + 1, bytes: Bytes::new(1) })
}

struct Model {
    model: ProjectModel,
    rule: FactRef,
    window: KeepWindow,
}

impl Model {
    fn apply(&mut self, call: &CallOwned) -> Result<EntryRef, Failed> {
        let (at, _) = self.model.apply(Tick(0), ACTOR, call).map_err(|r| format!("{r:?}"))?;
        Ok(at)
    }

    fn drop(&mut self, n: u64) -> Result<(), Failed> {
        let (rule, why) = (self.rule, DropWhyOwned::PastWindow(self.window));
        self.apply(&CallOwned::Dropped(DroppedOwned { run: RUN, track: TRACK, rule, spans: vec![hole(n)?], why }))?;
        Ok(())
    }

    /// A run with `holes` holes, and as many kept stretches as a busy one has.
    fn new(holes: u64) -> Result<Self, Failed> {
        let window = KeepWindow { age: Some(Nanos::new(1)), bytes: None };
        let mut m = Self {
            model: ProjectModel::new(ProjectId([1; 16])),
            rule: FactRef { run: RUN, ordinal: 0 },
            window,
        };
        m.apply(&CallOwned::Began(TracksOwned { run: RUN, tracks: vec![TRACK] }))?;
        let rule = Some(KeepRule::new(window, Bytes::new(1), Bytes::new(1)));
        if let EntryRef::Fact(rule) = m.apply(&CallOwned::SetKeepRule(SetKeepRule { run: RUN, track: TRACK, rule }))? {
            m.rule = rule;
        }
        m.apply(&CallOwned::KeepRuleFrom(KeepRuleFrom { run: RUN, track: TRACK, next: 0 }))?;
        for n in 0..100 {
            // between two holes, so none is refused
            let span = TickSpan::new(Tick(n * 20 + 12), Tick(n * 20 + 18)).ok_or("in order")?;
            let spans = vec![KeptSpan { track: TRACK, span }];
            m.apply(&CallOwned::KeptStretch(KeptStretchOwned {
                run: RUN,
                spans,
                by: NamedByOwned::Hand,
                item: None,
                why: None,
            }))?;
        }
        for n in 0..holes {
            m.drop(n)?;
        }
        Ok(m)
    }
}

fn mean_ns(mut ask: impl FnMut(u64) -> Result<(), Failed>) -> Result<f64, Failed> {
    let start = Instant::now();
    for i in 0..u64::from(QUESTIONS) {
        ask(i)?;
    }
    Ok(start.elapsed().as_secs_f64() * 1e9 / f64::from(QUESTIONS))
}

fn holes() -> Result<(), Failed> {
    println!("== keep rules, {QUESTIONS} questions each, mean ns");
    for count in [1000_u64, 10_000, 100_000] {
        let mut m = Model::new(count)?;
        let of = |m: &Model| m.model.state.runs.get(&RUN).and_then(|r| r.keep.holes.get(&TRACK)).cloned().ok_or("holes");
        let holes = of(&m)?;
        // spread over all of the run
        let at = |i: u64| Tick((i.wrapping_mul(7919) % (count * 20)).cast_signed());
        let tick = mean_ns(|i| {
            black_box(holes.at_tick(at(i)));
            Ok(())
        })?;
        let item = mean_ns(|i| {
            black_box(holes.at_item(i.wrapping_mul(7919) % (count * 2)));
            Ok(())
        })?;
        let range = mean_ns(|i| {
            let start = at(i);
            let span = TickSpan::new(start, Tick(start.0 + 200)).ok_or("in order")?;
            black_box(holes.ticks_in(span));
            Ok(())
        })?;
        let dropped = mean_ns(|i| m.drop(count + i))?;
        println!(
            "{count:>7} holes: at a tick {tick:6.0}, at an item {item:6.0}, ticks of ten holes {range:6.0}, a Dropped with its held check {dropped:6.0}"
        );
    }
    Ok(())
}

/// Seconds of processor time the process took so far, all its threads.
fn cpu_secs() -> Result<f64, Failed> {
    // Linux counts it in hundredths of a second for programs
    const TICKS_PER_SEC: f64 = 100.0;
    let stat = std::fs::read_to_string("/proc/self/stat")?;
    let after = stat.rsplit(')').next().ok_or("a process name")?;
    let fields: Vec<&str> = after.split_whitespace().collect();
    let of = |i: usize| -> Result<f64, Failed> { Ok(fields.get(i).ok_or("a field")?.parse()?) };
    Ok((of(11)? + of(12)?) / TICKS_PER_SEC)
}

/// Seconds of wall and of processor time to push [BYTES] into a project in memory of `bound`, one series in `chain`.
/// [SeriesChain::Memory] is a chain beside a project file, any other lies in a project in memory.
fn push(bound: MemoryBound, chain: SeriesChain, summaries: bool, batch: &[i16]) -> Result<(f64, f64), Failed> {
    let dir = tempfile::tempdir()?;
    let mut w = if chain == SeriesChain::Memory {
        let w = crate::run_file::create(dir.path(), &record(1), RunOptions::deterministic())?;
        w.project().set_memory_tracks_bound(bound)?;
        w
    } else {
        RunFile::memory(ProjectOptions::deterministic(), bound, &record(1), RunOptions::deterministic())?
    };
    let rate = Rate::new(Magnitude::pow10(9));
    w.add_clock(&Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, rate, "host".into())?)?;
    let shape = SampleShape::scalar(ElementDesc::of(Element::ComplexI16));
    let mut s = w.add_series_track(&def(shape, summaries), Tick(0), Some(Codec::RAW), chain)?;
    let (start, cpu) = (Instant::now(), cpu_secs()?);
    let mut done = 0;
    while done < BYTES {
        s.push_samples(batch)?;
        done += size_of_val(batch);
    }
    drop(s);
    let took = (start.elapsed().as_secs_f64(), cpu_secs()? - cpu);
    w.close(CloseAs::Closed)?;
    Ok(took)
}

fn pushes() -> Result<(), Failed> {
    println!("== pushes into memory, complex i16 raw, {} MiB a case, best of {ROUNDS}", BYTES >> 20);
    let batch = noise_i16(2 * BATCH_FRAMES);
    let shared = SeriesChain::Shared;
    let cases = [
        ("32 MiB", 32, shared),
        ("300 MiB", 300, shared),
        ("300 MiB, own chain", 300, SeriesChain::Memory),
    ];
    for (name, bound, chain) in cases {
        for summaries in [false, true] {
            let bound = MemoryBound::dropping(bound << 20);
            let (mut wall, mut cpu) = (f64::MAX, f64::MAX);
            for _ in 0..ROUNDS {
                let took = push(bound, chain, summaries, &batch)?;
                (wall, cpu) = (wall.min(took.0), cpu.min(took.1));
            }
            let mb = |secs: f64| BYTES as f64 / secs / 1e6;
            println!(
                "bound {name:<18} summaries {summaries:<5} {:6.0} MB/s, {:6.0} MB per processor second",
                mb(wall),
                mb(cpu)
            );
        }
    }
    Ok(())
}

pub(crate) fn run(part: Option<&str>) -> Result<(), Failed> {
    match part {
        Some("holes") => holes(),
        Some("push") => pushes(),
        None => holes().and_then(|()| pushes()),
        Some(other) => Err(format!("{other}: holes or push").into()),
    }
}
