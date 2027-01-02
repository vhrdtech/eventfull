//! What keep rules (CORE-277) cost: a search over many holes, and a push into a project in memory.
//!
//! Holes: runs of 1000 up to 100 000 holes that touch no other, each question's mean time. Pushes: complex i16 samples as
//! [series_ingest](crate::series_ingest) writes them, into a project in memory that drops its oldest pieces. Beside the
//! wall time stands the processor time of every thread, which another program's load changes less.
//!
//! Late items: the bytes that the entries of what went take when a track of late items loses piece after piece, each in an
//! entry of its own.

use std::hint::black_box;
use std::time::{Duration, Instant};

use eventfull_core::{
    Actor, ActorId, CallOwned, DROP_BATCH_TIME, DropWhyOwned, DroppedOwned, DroppedSpan, Ends, EntryRef, EventsDef, FactRef, KeepRule,
    KeepRuleFrom, KeepWindow, KeptSpan, KeptStretchOwned, NamedByOwned, ProjectId, ProjectModel, RunId, SetKeepRule, TrackId, TracksOwned,
};
use eventfull_store::{
    CloseAs, EventsChain, EventsOptions, MemoryBound, ProjectOptions, RunFile, RunOptions, SeriesChain, Store, StoreOptions,
};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick, TickSpan};
use exact_units::{Bytes, Magnitude, Nanos};
use ww_tape::{ClockNum, Codec, Element, ElementDesc, SampleShape};

use crate::series_ingest::{def, noise_i16, record};

/// Questions asked of each number of holes.
const QUESTIONS: u32 = 10_000;
/// Bytes of samples each push case writes.
const BYTES: usize = 2 << 30;
/// Times each push case runs; the fastest counts.
const ROUNDS: usize = 3;
/// Frames a driver hands over at a time.
const BATCH_FRAMES: usize = 16 * 1024;
/// Late items pushed while their entries are counted, 4 KiB each.
const LATE_ITEMS: i64 = 200_000;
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
        self.apply(&CallOwned::Dropped(DroppedOwned {
            run: RUN,
            track: TRACK,
            rule,
            spans: vec![hole(n)?],
            why,
            overview: None,
        }))?;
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
                instead_of: None,
            }))?;
        }
        for n in 0..holes {
            m.drop(n)?;
        }
        Ok(m)
    }
}

/// The mean time of [QUESTIONS] calls of `ask`.
fn mean(mut ask: impl FnMut(u64) -> Result<(), Failed>) -> Result<Duration, Failed> {
    let start = Instant::now();
    for i in 0..u64::from(QUESTIONS) {
        ask(i)?;
    }
    Ok(start.elapsed() / QUESTIONS)
}

fn holes() -> Result<(), Failed> {
    println!("== keep rules, {QUESTIONS} questions each, mean ns");
    for count in [1000_u64, 10_000, 100_000] {
        let mut m = Model::new(count)?;
        let of = |m: &Model| m.model.state.runs.get(&RUN).and_then(|r| r.keep.holes.get(&TRACK)).cloned().ok_or("holes");
        let holes = of(&m)?;
        // spread over all of the run
        let at = |i: u64| Tick((i.wrapping_mul(7919) % (count * 20)).cast_signed());
        let tick = mean(|i| {
            black_box(holes.at_tick(at(i)));
            Ok(())
        })?;
        let item = mean(|i| {
            black_box(holes.at_item(i.wrapping_mul(7919) % (count * 2)));
            Ok(())
        })?;
        let range = mean(|i| {
            let start = at(i);
            let span = TickSpan::new(start, Tick(start.0 + 200)).ok_or("in order")?;
            black_box(holes.ticks_in(span));
            Ok(())
        })?;
        let dropped = mean(|i| m.drop(count + i))?;
        println!(
            "{count:>7} holes: at a tick {:6}, at an item {:6}, ticks of ten holes {:6}, a Dropped with its held check {:6}",
            tick.as_nanos(),
            item.as_nanos(),
            range.as_nanos(),
            dropped.as_nanos()
        );
    }
    Ok(())
}

/// Processor time the process took so far, all its threads.
fn processor_time() -> Result<Duration, Failed> {
    // Linux counts it in hundredths of a second for programs
    const TICKS_PER_SEC: f64 = 100.0;
    let stat = std::fs::read_to_string("/proc/self/stat")?;
    let after = stat.rsplit(')').next().ok_or("a process name")?;
    let fields: Vec<&str> = after.split_whitespace().collect();
    let of = |i: usize| -> Result<f64, Failed> { Ok(fields.get(i).ok_or("a field")?.parse()?) };
    Ok(Duration::from_secs_f64((of(11)? + of(12)?) / TICKS_PER_SEC))
}

/// Seconds of wall and of processor time to push [BYTES] into a project in memory of `bound`, one series in `chain`.
/// [SeriesChain::Memory] is a chain beside a project file, any other lies in a project in memory.
fn push(bound: MemoryBound, (chain, rule): (SeriesChain, Option<u64>), summaries: bool, batch: &[i16]) -> Result<(f64, f64), Failed> {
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
    if let Some(bytes) = rule {
        let (run, track) = (w.id(), eventfull_store::describe::track_def_id(&def(shape, summaries)));
        w.project().call(CallOwned::SetKeepRule(SetKeepRule { run, track, rule: Some(window_of(bytes)) }))?;
    }
    let (start, cpu) = (Instant::now(), processor_time()?);
    let mut done = 0;
    while done < BYTES {
        s.push_samples(batch)?;
        done += size_of_val(batch);
    }
    drop(s);
    let took = (start.elapsed().as_secs_f64(), processor_time()?.saturating_sub(cpu).as_secs_f64());
    w.close(CloseAs::Closed)?;
    Ok(took)
}

/// The rule of a window of `bytes`.
fn window_of(bytes: u64) -> KeepRule {
    let window = KeepWindow { age: None, bytes: Some(Bytes::new(bytes)) };
    KeepRule::new(window, Bytes::new(1), Bytes::new(1))
}

/// Entries of late items that go, each of one piece: what they take, and what a day of them takes at one each
/// [DROP_BATCH_TIME]. Pieces that fill faster than that are more to an entry in a large window, and one each in a small one.
fn late() -> Result<(), Failed> {
    let store = Store::memory(StoreOptions::deterministic(), MemoryBound::keeping(4 << 30, 4 << 30))?;
    let mut w = store.begin_run(&record(1), RunOptions::deterministic())?;
    let rate = Rate::new(Magnitude::pow10(9));
    let clock = w.add_clock(&Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, rate, "host".into())?)?;
    let mut def = crate::event_reads::def(1, "late", EventsDef { ends: Ends::Instants, flags: false });
    def.clock = ClockNum::new(clock);
    let track = eventfull_store::describe::track_def_id(&def);
    let mut h = w.add_events_track_with(&def, EventsOptions { window: Some(0), chain: EventsChain::Pieces })?;
    let run = w.id();
    store.call(CallOwned::SetKeepRule(SetKeepRule { run, track, rule: Some(window_of(1 << 20)) }))?;
    // the newest item is far ahead: every other one is late
    h.push(Tick(1 << 40), Tick(1 << 40), 0, &[0; 64])?;
    let held = || -> Result<u64, Failed> { Ok(store.memory_held().ok_or("a memory store")??.bytes) };
    let mut push = |from: i64, to: i64| -> Result<(), Failed> {
        for n in from..to {
            let at = Tick(n * 1000 + (n * 7919) % 100_000);
            h.push(at, at, 0, &[7; 4096])?;
        }
        Ok(())
    };
    let started = 5000;
    push(0, started)?;
    let late = store.project().state().runs.into_iter().find(|(id, r)| *id != run && r.tracks.contains(&track));
    let (late, _) = late.ok_or("a run of late items")?;
    let (before, gone) = (held()?, store.dropped_by_rules(late, track).iter().map(|h| h.items.1).max());
    push(started, started + LATE_ITEMS)?;
    let holes = store.dropped_by_rules(late, track);
    let bytes = held()?.saturating_sub(before);
    let went = holes.iter().map(|h| h.items.1).max().unwrap_or(0) - gone.unwrap_or(0);
    // a piece of the window's least size
    let entries = (went * 4096) >> 20;
    let each = bytes / entries.max(1);
    let a_day = 24 * 3600 / (DROP_BATCH_TIME.get() / 1_000_000_000);
    println!(
        "== late items: {entries} entries, {} holes, {bytes} bytes: {each} bytes an entry, {} KiB a day at one each batch time",
        holes.len(),
        (each * a_day) >> 10
    );
    Ok(())
}

fn pushes() -> Result<(), Failed> {
    println!("== pushes into memory, complex i16 raw, {} MiB a case, best of {ROUNDS}", BYTES >> 20);
    let batch = noise_i16(2 * BATCH_FRAMES);
    let shared = SeriesChain::Shared;
    let cases = [
        ("32 MiB", 32, (shared, None)),
        ("300 MiB", 300, (shared, None)),
        ("300 MiB, own chain", 300, (SeriesChain::Memory, None)),
        ("300 MiB, own pieces", 300, (SeriesChain::Pieces, None)),
        ("1 GiB, rule of 300", 1024, (SeriesChain::Pieces, Some(300 << 20))),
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
                "bound {name:<20} summaries {summaries:<5} {:6.0} MB/s, {:6.0} MB per processor second",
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
        Some("late") => late(),
        None => holes().and_then(|()| late()).and_then(|()| pushes()),
        Some(other) => Err(format!("{other}: holes, late or push").into()),
    }
}
