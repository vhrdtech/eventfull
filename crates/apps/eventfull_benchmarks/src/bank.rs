//! A simulation as a bank of digital signals (CORE-284): what it costs to write, to keep, to open and to read.
//!
//! 10,000 signals over 1 ms at 1 fs, 60 % of them never changing, about 24 million changes in all: a 100 MHz clock through 64
//! modules, buses of 8 to 32 wires that count or are random, strobes. A chunk's worth of time is pushed signal by signal, as
//! an importer has it.
//!
//! Printed: ns a change and MB written, bits a change; the open of the project to the first signal's columns, and a view of
//! the whole run of 40 signals, the files in the system's cache.

use std::time::Instant;

use eventfull_signal::{ColumnsBuf, SignalRead, column_bounds};
use eventfull_signal_store::RunSignals;
use eventfull_store::{BankChain, BankOptions, BankWriter, CloseAs, RunOptions, Store, StoreOptions, StoreWriter};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick, TickSpan};
use exact_units::{Index, Magnitude};
use shrink_wrap::prelude::UNib32;
use ww_tape::bank::{LevelsDefOwned, SignalDefOwned, SignalLevels};
use ww_tape::levels::Planes;
use ww_tape::{Element, ElementDesc, SampleShape, TrackDefOwned, TrackKindOwned};

use crate::series_ingest::{def, record};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

const SIGNALS: usize = 10_000;
/// The first signals change; the rest are still.
const ACTIVE: usize = 4_000;
const CLOCKS: usize = 64;
const BUSES: usize = 1_500;
/// 10 ns in fs.
const CYCLE: i64 = 10_000_000;
const CYCLES: i64 = 100_000;
/// Cycles between two calls of `advance`.
const BATCH: i64 = 1_000;
/// Signals and columns of a view.
const LANES: usize = 40;
const COLUMNS: u32 = 1_920;

/// A bank of signals of `widths` wires, on clock `clock` of its run.
pub(crate) fn bank_def(clock: u32, widths: &[u32]) -> TrackDefOwned {
    let signal = |width: &u32| SignalDefOwned {
        width: UNib32(*width),
        levels: SignalLevels::Two,
        type_name: String::new(),
        value_names: UNib32(0),
    };
    TrackDefOwned {
        clock: ww_tape::ClockNum::new(clock),
        items: ww_tape::ItemsOwned::RawBytes,
        kind: TrackKindOwned::Levels(LevelsDefOwned {
            signals: widths.iter().map(signal).collect(),
            scopes: Vec::new(),
            names: Vec::new(),
            value_names: Vec::new(),
            early: 0,
        }),
        ..def(SampleShape::scalar(ElementDesc::of(Element::Bool)), false)
    }
}

/// A run of `store` with a bank of `widths` that begins at tick 0.
pub(crate) fn begin((store, seed): (&Store, u64), widths: &[u32], chain: BankChain) -> Res<(StoreWriter, BankWriter)> {
    let mut run = store.begin_run(&record(seed), RunOptions::deterministic())?;
    let clock = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, Rate::new(Magnitude::pow10(15)), "sim".into())?;
    let clock = run.add_clock(&clock)?;
    let bank = run.add_bank_track(&bank_def(clock, widths), Tick(0), BankOptions { chain, ..BankOptions::default() })?;
    Ok((run, bank))
}

fn width(signal: usize) -> u32 {
    match signal {
        s if (CLOCKS..CLOCKS + BUSES).contains(&s) => [8, 16, 32][s % 3],
        _ => 1,
    }
}

/// What signal `signal` does in the cycles from `from` on.
fn changes(signal: usize, from: i64, (ticks, values): (&mut Vec<i64>, &mut Vec<u64>)) {
    ticks.clear();
    values.clear();
    if signal < CLOCKS {
        for half in from * 2..(from + BATCH) * 2 {
            ticks.push(half * CYCLE / 2);
            values.push(half as u64 & 1);
        }
        return;
    }
    let place = i64::try_from(signal).expect("a few thousand");
    // from every 8th cycle to every 128th, each signal a little behind the edge
    let every = 8 << (signal % 5);
    let delay = 100_000 + place * 37;
    let mask = (1 << width(signal)) - 1;
    for cycle in (from..from + BATCH).filter(|c| (c + place) % every == 0) {
        let n = cycle / every;
        let random = (n as u64 ^ (signal as u64) << 32).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let value = if signal < CLOCKS + BUSES && signal.is_multiple_of(2) {
            random >> 24
        } else {
            n as u64
        };
        ticks.push(cycle * CYCLE + delay);
        values.push(value & mask);
    }
}

fn write(bank: &mut BankWriter) -> Res<(usize, f64)> {
    let (mut told, mut taken) = (0, 0.0);
    let (mut ticks, mut values) = (Vec::new(), Vec::new());
    for signal in 0..SIGNALS {
        bank.push_word(signal as u32, Tick(0), 0)?;
    }
    for from in (0..CYCLES).step_by(BATCH as usize) {
        for signal in 0..ACTIVE {
            changes(signal, from, (&mut ticks, &mut values));
            let start = Instant::now();
            told += bank.push(signal as u32, &ticks, Planes::of_value(&values))?;
            taken += start.elapsed().as_secs_f64();
        }
        let start = Instant::now();
        bank.advance(Tick((from + BATCH) * CYCLE))?;
        taken += start.elapsed().as_secs_f64();
    }
    let start = Instant::now();
    bank.seal()?;
    Ok((told, taken + start.elapsed().as_secs_f64()))
}

pub(crate) fn run(scratch: &str) -> Res<()> {
    println!("== a simulation of {SIGNALS} signals, {ACTIVE} of them changing");
    for chain in [BankChain::Shared, BankChain::Own] {
        let dir = tempfile::tempdir_in(scratch)?;
        let path = dir.path().join("p.wwt");
        let store = Store::open(&path, StoreOptions::deterministic())?;
        let widths: Vec<u32> = (0..SIGNALS).map(width).collect();
        let (mut run, mut bank) = begin((&store, 1), &widths, chain)?;
        let (told, taken) = write(&mut bank)?;
        let (id, track) = (run.id(), bank.id());
        drop(bank);
        run.close(CloseAs::Closed)?;
        drop(run);
        store.close()?;
        let bytes = size(dir.path())?;
        println!(
            "{chain:?}: {told} changes, {:.1} ns each to write; {:.2} MB, {:.2} bits each",
            taken * 1e9 / told as f64,
            bytes as f64 / 1e6,
            bytes as f64 * 8.0 / told as f64
        );

        let whole = TickSpan::new(Tick(0), Tick(CYCLES * CYCLE)).ok_or("in order")?;
        let bounds = column_bounds(whole, COLUMNS);
        for round in ["first", "again"] {
            let start = Instant::now();
            let store = Store::open(&path, StoreOptions::deterministic())?;
            let run = RunSignals::open(&store, id)?;
            let signals = run.bank(&store, track)?;
            let opened = start.elapsed();
            let mut out = ColumnsBuf::default();
            signals.signal(Index::new(1_000))?.columns(&bounds, &mut out)?;
            let lane = start.elapsed();
            for lane in 0..LANES {
                signals.signal(Index::new((lane * SIGNALS / LANES) as u32))?.columns(&bounds, &mut out)?;
            }
            println!(
                "  {round}: open {:.2} ms, to one signal's {COLUMNS} columns of the whole run {:.2} ms, to {LANES} signals' {:.2} ms",
                opened.as_secs_f64() * 1e3,
                lane.as_secs_f64() * 1e3,
                start.elapsed().as_secs_f64() * 1e3
            );
        }
    }
    Ok(())
}

/// Bytes of the files in `folder` and below.
fn size(folder: &std::path::Path) -> std::io::Result<u64> {
    let mut bytes = 0;
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        bytes += if entry.file_type()?.is_dir() {
            size(&entry.path())?
        } else {
            entry.metadata()?.len()
        };
    }
    Ok(bytes)
}
