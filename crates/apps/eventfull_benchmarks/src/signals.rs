//! Changes read through a joined signal (CORE-274), against a budget of [BUDGET] each.
//!
//! Eight signals of one wire each are joined and all their changes read once: 100 million in the default size
//! (`CHANGES=` sets it). They are held in memory as changes, as series of bits in a project file, or in a bank there (CORE-284). In the case
//! `apart` no two change at one tick, so each is a change of the joined signal; in `together` they share their ticks
//! and several often change at once. A quiet series is read last, by its samples.
//!
//! Each line gives the changes of the parts read, and of each the ns of the thread's CPU time, which other programs on the
//! machine disturb less than the wall time, and the allocations; then the changes of the joined signal, and the ns of the
//! parts read alone.

use std::sync::Arc;

use eventfull_signal::{Alphabet, Levels, MemorySignal, Repeats, SignalInfo, SignalRead, Step, joined};
use eventfull_signal_store::RunSignals;
use eventfull_store::{BankChain, CloseAs, RunOptions, SeriesChain, Store, StoreOptions};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick, TickSpan, Ticks};
use exact_units::{Count, Index, Magnitude, Nanos};
use ww_tape::levels::Planes;
use ww_tape::{Element, ElementDesc, SampleShape, TrackNum};

use crate::allocs;
use crate::series_ingest::{def, record};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// The most a change may cost.
const BUDGET: Nanos<u32> = Nanos::new(25);
/// Signals joined.
const PARTS: usize = 8;
/// Samples written at once.
const BATCH: usize = 1 << 16;
const CLOCK: ClockKey = ClockKey(1);

/// The levels of a signal at samples in a row, each another than the one before in half of all cases.
struct Bits(u64);

impl Bits {
    fn next(&mut self) -> bool {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 >> 63 == 1
    }
}

/// The parts' first ticks and the ticks between samples.
#[derive(Clone, Copy)]
enum Case {
    Apart,
    Together,
}

impl Case {
    fn name(self) -> &'static str {
        match self {
            Self::Apart => "apart",
            Self::Together => "together",
        }
    }

    /// The tick of sample `i` of part `part`: a tick between samples for each part, so those of [Self::Apart] take turns.
    fn tick(self, part: usize, i: usize) -> Res<Tick> {
        let first = match self {
            Self::Apart => part,
            Self::Together => 0,
        };
        Ok(Tick(i64::try_from(first + i * PARTS)?))
    }
}

fn in_memory(case: Case, samples: usize) -> Res<Vec<Arc<dyn SignalRead>>> {
    (0..PARTS)
        .map(|part| {
            let info = SignalInfo {
                width: Count::new(1),
                alphabet: Alphabet::Two,
                clock: CLOCK,
                early: Ticks(0),
            };
            let mut signal = MemorySignal::new(info)?;
            let mut bits = Bits(part as u64 + 1);
            let at = |i| case.tick(part, i);
            let mut level = bits.next();
            signal.start(at(0)?, Levels::of_bits(&[u64::from(level)]))?;
            for i in 1..samples {
                let next = bits.next();
                if next != level {
                    level = next;
                    signal.change(at(i)?, Levels::of_bits(&[u64::from(level)]))?;
                }
            }
            signal.end(Tick(at(samples - 1)?.0 + 1))?;
            Ok(Arc::new(signal) as Arc<dyn SignalRead>)
        })
        .collect()
}

/// Writes a run of series of bits, `fill` giving the samples of each, and opens them as signals.
fn in_store(
    (store, seed): (&Store, u64),
    starts: &[Tick],
    samples: usize,
    fill: impl Fn(usize) -> Box<dyn FnMut() -> bool>,
) -> Res<Vec<Arc<dyn SignalRead>>> {
    let mut run = store.begin_run(&record(seed), RunOptions::deterministic())?;
    let clock = Clock::with_tick_resolution(CLOCK, ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "host".into())?;
    let clock = run.add_clock(&clock)?;
    let mut tracks = Vec::new();
    for (part, start) in starts.iter().enumerate() {
        let mut track = def(SampleShape::scalar(ElementDesc::of(Element::Bool)), true);
        track.number = TrackNum::new(part as u32 + 1);
        track.key = ww_tape::TrackKey(part as u64 + 1);
        track.clock = ww_tape::ClockNum::new(clock);
        let mut series = run.add_series_track(&track, *start, None, SeriesChain::Own)?;
        let mut next = fill(part);
        let mut left = samples;
        while left > 0 {
            let batch: Vec<bool> = (0..left.min(BATCH)).map(|_| next()).collect();
            series.push_samples(&batch)?;
            left -= batch.len();
        }
        tracks.push(eventfull_store::describe::track_def_id(&track));
    }
    let id = run.id();
    run.close(CloseAs::Closed)?;
    let run = RunSignals::open(store, id)?;
    tracks.iter().map(|t| Ok(Arc::new(run.series(store, *t)?) as Arc<dyn SignalRead>)).collect()
}

/// Writes a run of one bank with the same signals, a change where a sample differs from the one before.
fn in_bank((store, seed): (&Store, u64), case: Case, samples: usize) -> Res<Vec<Arc<dyn SignalRead>>> {
    let (mut run, mut bank) = crate::bank::begin((store, seed), &[1; PARTS], BankChain::Shared)?;
    let mut bits: Vec<Bits> = (0..PARTS).map(|part| Bits(part as u64 + 1)).collect();
    let (mut ticks, mut values) = (Vec::new(), Vec::new());
    for from in (0..samples).step_by(BATCH) {
        let to = samples.min(from + BATCH);
        for (part, bits) in bits.iter_mut().enumerate() {
            ticks.clear();
            values.clear();
            for i in from..to {
                ticks.push(case.tick(part, i)?.0);
                values.push(u64::from(bits.next()));
            }
            bank.push(part as u32, &ticks, Planes::of_value(&values))?;
        }
        bank.advance(case.tick(0, to)?)?;
    }
    let (id, track) = (run.id(), bank.id());
    drop(bank);
    run.close(CloseAs::Closed)?;
    let bank = RunSignals::open(store, id)?.bank(store, track)?;
    (0..PARTS)
        .map(|part| Ok(Arc::new(bank.signal(Index::new(part as u32))?) as Arc<dyn SignalRead>))
        .collect()
}

/// The CPU time of this thread so far, in ns.
fn cpu_time() -> f64 {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::ThreadCPUTime);
    t.tv_sec as f64 * 1e9 + t.tv_nsec as f64
}

/// Reads every change of `signal`: how many, the ns and the allocations of all.
fn read(signal: &dyn SignalRead) -> Res<(u64, f64, u64)> {
    let range = TickSpan::new(Tick(0), signal.known_to()).ok_or("a signal with levels")?;
    let (mut changes, mut sum, mut failed) = (0, 0, None);
    let start = cpu_time();
    let allocated = allocs::count(|| {
        let mut all = || {
            let mut cursor = signal.changes(range, Repeats::Last)?;
            loop {
                match cursor.next()? {
                    Step::Changes(batch) => {
                        changes += batch.ticks.len() as u64;
                        sum = batch.ticks.iter().zip(batch.value).fold(sum, |s, (t, v)| s ^ *t as u64 ^ v);
                    }
                    Step::End(_) | Step::Held(_) => return Ok::<_, eventfull_signal::ReadError>(()),
                    Step::Start { .. } | Step::Gap { .. } => {}
                }
            }
        };
        failed = all().err();
    });
    let taken = cpu_time() - start;
    std::hint::black_box(sum);
    if let Some(e) = failed {
        return Err(e.into());
    }
    Ok((changes, taken, allocated.count))
}

/// Reads `parts` joined and the first of them alone, and says whether a change cost more than its budget.
fn line(name: &str, parts: &[Arc<dyn SignalRead>]) -> Res<bool> {
    let (mut changes, mut alone) = (0, 0.0);
    for part in parts {
        let (of_part, taken, _) = read(&**part)?;
        changes += of_part;
        alone += taken;
    }
    let (told, taken, allocated) = read(&*joined(parts)?)?;
    let all = changes.max(1) as f64;
    let (each, alone, allocated) = (taken / all, alone / all, allocated as f64 / all);
    println!(
        "{name:>16}: {changes:>11} changes, {each:>5.1} ns and {allocated:.6} allocations each, {told:>11} joined; alone {alone:>5.1} ns"
    );
    Ok(each > f64::from(BUDGET.get()))
}

pub(crate) fn run(scratch: &str) -> Res<()> {
    let changes: usize = std::env::var("CHANGES").ok().and_then(|n| n.parse().ok()).unwrap_or(100_000_000);
    // half the samples of a part change
    let samples = (changes / PARTS * 2).max(2);
    println!(
        "== {PARTS} signals of one wire joined, about {changes} changes of theirs, at most {} ns each",
        BUDGET.get()
    );
    let dir = tempfile::tempdir_in(scratch)?;
    let store = Store::open(&dir.path().join("p.wwt"), StoreOptions::deterministic())?;
    let mut over = 0;
    for (seed, case) in [(1, Case::Apart), (2, Case::Together)] {
        let parts = in_memory(case, samples)?;
        over += usize::from(line(&format!("memory, {}", case.name()), &parts)?);
        drop(parts);
        let starts = (0..PARTS).map(|p| case.tick(p, 0)).collect::<Res<Vec<Tick>>>()?;
        let random = |part: usize| -> Box<dyn FnMut() -> bool> {
            let mut bits = Bits(part as u64 + 1);
            Box::new(move || bits.next())
        };
        let parts = in_store((&store, seed), &starts, samples, random)?;
        over += usize::from(line(&format!("series, {}", case.name()), &parts)?);
        let parts = in_bank((&store, seed + 10), case, samples)?;
        over += usize::from(line(&format!("bank, {}", case.name()), &parts)?);
    }
    let quiet = in_store((&store, 3), &[Tick(0)], changes, |_| Box::new(|| false))?;
    let each = read(&*quiet[0])?.1 / changes as f64;
    println!("{:>16}: {changes:>11} samples without a change, {each:.4} ns each", "series, quiet");
    if over > 0 {
        return Err(format!("{over} reads over budget").into());
    }
    Ok(())
}
