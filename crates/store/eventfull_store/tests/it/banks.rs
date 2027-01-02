//! Banks of digital signals written through their handle: when a chunk is written, what memory they take, their stream
//! files read by ww_tape's own reader, and that a build which knows no bank refuses the project.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use eventfull_core::{ClockKey, RunId, WIRE_OF_BANKS, WIRE_OF_KEEP_RULES, reads_wire};
use eventfull_store::describe::track_def_id;
use eventfull_store::{
    BankChain, BankOptions, BankRefused, BankWriter, CloseAs, LiveClock, LiveLog, Refused, RunOptions, Store, StoreError, StoreOptions,
    StoreWriter,
};
use eventfull_time::Tick;
use shrink_wrap::prelude::UNib32;
use ww_tape::bank::{LevelsDefOwned, SignalDefOwned, SignalLevels};
use ww_tape::levels::{LevelsReader, LevelsStep, Planes};
use ww_tape::{TrackDefOwned, TrackKindOwned};

use crate::common::{self, project_path};

const BANK: u32 = 1;

/// A bank of `signals` wires.
pub(crate) fn def(signals: usize) -> TrackDefOwned {
    let signal = SignalDefOwned {
        width: UNib32(1),
        levels: SignalLevels::Two,
        type_name: String::new(),
        value_names: UNib32(0),
    };
    let levels = LevelsDefOwned {
        signals: vec![signal; signals],
        scopes: Vec::new(),
        names: Vec::new(),
        value_names: Vec::new(),
        early: 0,
    };
    TrackDefOwned {
        items: ww_tape::ItemsOwned::RawBytes,
        kind: TrackKindOwned::Levels(levels),
        relations: Vec::new(),
        ..common::track(BANK, 1, "bank", "bank", ww_tape::EventsDef { ends: eventfull_core::Ends::Spans, flags: true })
    }
}

/// `n` as what ticks and bytes are counted in.
fn count(n: usize) -> i64 {
    i64::try_from(n).expect("few")
}

fn open(root: &Path) -> Store {
    Store::open(&project_path(root), StoreOptions::deterministic()).expect("a store")
}

pub(crate) fn begin(store: &Store, options: RunOptions) -> StoreWriter {
    let mut w = store.begin_run(&common::run_record(1), options).expect("a run");
    w.add_clock(&common::clock(ClockKey(1), "host")).expect("a clock");
    w
}

pub(crate) fn bank(w: &mut StoreWriter, signals: usize, options: BankOptions) -> BankWriter {
    w.add_bank_track(&def(signals), Tick(0), options).expect("a bank")
}

pub(crate) fn on(chain: BankChain) -> BankOptions {
    BankOptions { chain, ..BankOptions::default() }
}

fn chunks(store: &Store, run: RunId) -> Vec<(i64, i64, u64)> {
    let held = store.read_run(run).expect("the run");
    let bank = held.bank(track_def_id(&def(1))).expect("a bank");
    bank.chunks().iter().map(|c| (c.first_tick, c.latest_end, c.count)).collect()
}

#[test]
fn a_chunk_is_written_once_its_changes_are_old() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    let now = Arc::new(AtomicU64::new(0));
    let pass = |by: Duration| now.fetch_add(u64::try_from(by.as_nanos()).expect("short"), Ordering::Release);
    let live_log = LiveLog {
        latency: Duration::from_millis(50),
        clock: LiveClock::Manual(Arc::clone(&now)),
    };
    let mut w = begin(&store, RunOptions { live_log: Some(live_log), ..RunOptions::deterministic() });
    let mut bank = bank(&mut w, 1, BankOptions::default());
    bank.push_word(0, Tick(0), 0).expect("in order");
    bank.push_word(0, Tick(5), 1).expect("in order");
    bank.advance(Tick(10)).expect("in order");
    pass(Duration::from_millis(900));
    bank.advance(Tick(20)).expect("in order");
    assert_eq!(chunks(&store, w.id()), [], "not a second old");
    pass(Duration::from_millis(100));
    bank.advance(Tick(30)).expect("in order");
    assert_eq!(chunks(&store, w.id()), [(0, 30, 1)]);
    pass(Duration::from_secs(9));
    bank.advance(Tick(40)).expect("in order");
    assert_eq!(chunks(&store, w.id()).len(), 1, "nothing changed: it waits longer");
    pass(Duration::from_secs(1));
    bank.advance(Tick(50)).expect("in order");
    assert_eq!(chunks(&store, w.id()), [(0, 30, 1), (30, 50, 0)], "but not for ever");
}

/// The whole bank is refused where its producer forgets `advance`; told so, it goes on with the same call.
#[test]
fn a_bank_without_an_advance_says_so_and_takes_the_call_again() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    let mut w = begin(&store, RunOptions::deterministic());
    let mut bank = bank(&mut w, 2, BankOptions::default());
    const BATCH: i64 = 1 << 20;
    let batch = |n: i64| -> (Vec<i64>, Vec<u64>) { (n * BATCH..(n + 1) * BATCH).map(|t| (t, t as u64 & 1)).unzip() };
    let mut n = 0;
    let (ticks, values) = loop {
        let (ticks, values) = batch(n);
        match bank.push(0, &ticks, Planes::of_value(&values)) {
            Ok(_) => n += 1,
            Err(StoreError::Refused(Refused::Bank { track: BANK, why: BankRefused::OpenFull { .. } })) => break (ticks, values),
            Err(e) => panic!("{e}"),
        }
    };
    assert_eq!(count(bank.open_changes()), n * BATCH - 1, "all of before, nothing of the refused");
    assert_eq!(chunks(&store, w.id()), []);
    bank.advance(Tick(n * BATCH)).expect("in order");
    assert_eq!(chunks(&store, w.id()), [(0, n * BATCH, (n * BATCH - 1) as u64)], "written at once");
    assert_eq!(bank.push(0, &ticks, Planes::of_value(&values)).expect("the same again"), values.len());
}

/// What a bank of `SIGNALS` holds is bounded: little for a signal that is still, and 24 MB of changes before a chunk is due
/// also where many signals changed a few times each.
#[test]
fn many_signals_of_few_changes_stay_within_the_bound() {
    const SIGNALS: usize = 100_000;
    /// The levels in force twice, places, slots, and what the definition takes
    const STILL_BYTES_MAX: i64 = 128;
    const OPEN_BYTES_MAX: i64 = 24 << 20;
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    let mut w = begin(&store, RunOptions::deterministic());
    let start = crate::alloc::live_bytes();
    let mut bank = bank(&mut w, SIGNALS, BankOptions::default());
    for signal in 0..SIGNALS as u32 {
        bank.push_word(signal, Tick(0), 0).expect("in order");
    }
    bank.advance(Tick(1)).expect("in order");
    bank.seal().expect("a chunk");
    let still = crate::alloc::live_bytes() - start;
    assert!(still < count(SIGNALS) * STILL_BYTES_MAX, "{} bytes a still signal", still / count(SIGNALS));

    let (mut peak, mut written) = (0, 0);
    for round in 0..12i64 {
        for signal in 0..SIGNALS as u32 {
            bank.push_word(signal, Tick(1 + round), (round as u64 + 1) & 1).expect("in order");
        }
        peak = peak.max(crate::alloc::live_bytes() - start - still);
        let before = bank.open_changes();
        bank.advance(Tick(2 + round)).expect("in order");
        written += usize::from(bank.open_changes() < before);
    }
    assert!(written >= 2, "bytes made chunks due, long before a Mi changes: {written}");
    // a chunk is due at an advance: up to one round more is open before it
    let round = count(SIGNALS) * 128;
    assert!(peak < OPEN_BYTES_MAX + round, "{peak} bytes of open changes");
}

crate::common::on_both_layouts! {
/// The stream file of a bank is ww_tape's levels track as its own reader takes it, summaries of all levels with it, over
/// several pieces.
fn ww_tape_reads_the_stream_file_of_a_bank() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    let mut options = RunOptions::deterministic();
    options.cut.bytes = exact_units::Bytes::new(256 << 10);
    let mut w = begin(&store, options);
    let mut bank = bank(&mut w, 3, on(crate::common::own_bank()));
    const CHUNKS: i64 = 600;
    const TICKS: i64 = 1_000;
    let mut want = Vec::new();
    let mut z = 1u64;
    for chunk in 0..CHUNKS {
        // signal 0 changes in every seventh chunk, signal 1 at random ticks, signal 2 never
        if chunk % 7 == 0 {
            bank.push_word(0, Tick(chunk * TICKS + 5), chunk as u64 & 1).expect("in order");
        }
        let (mut ticks, mut values) = (Vec::new(), Vec::new());
        for tick in chunk * TICKS..(chunk + 1) * TICKS {
            z = z.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            if z >> 61 == 0 {
                ticks.push(tick);
                values.push(want.len() as u64 & 1);
                want.push(tick);
            }
        }
        bank.push(1, &ticks, Planes::of_value(&values)).expect("in order");
        bank.advance(Tick((chunk + 1) * TICKS)).expect("in order");
        bank.seal().expect("a chunk");
    }
    drop(bank);
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    let id = track_def_id(&def(3));
    let bytes = common::stream_pieces(root.path(), run, id).concat();
    let tape = ww_tape::TapeReader::open(&bytes[..]).expect("a tape");
    assert!(tape.pieces().len() > 1, "cut: {} pieces of {} bytes", tape.pieces().len(), bytes.len());
    let reader = LevelsReader::open(&tape, ww_tape::TrackId::new(id.0), ww_tape::OwnerId::default()).expect("a bank");
    assert_eq!((count(reader.chunks().len()), reader.known_to()), (CHUNKS, Some(CHUNKS * TICKS)));
    let (mut told, mut stated) = (Vec::new(), 0);
    let read = reader.steps(1, 0..CHUNKS * TICKS, |step| {
        match step {
            LevelsStep::Changes { ticks, .. } => told.extend_from_slice(ticks),
            LevelsStep::Level { .. } => stated += 1,
            LevelsStep::Gap { .. } => {}
        }
        std::ops::ControlFlow::Continue(())
    });
    read.expect("it reads");
    assert_eq!(told.last(), want.last());
    assert_eq!(told.len(), want.iter().filter(|t| **t > 0).count(), "every change");

    // each summary tells of the changes in its ticks
    let mut levels = std::collections::BTreeSet::new();
    let mut buf = Vec::new();
    for (i, part) in reader.summaries().iter().enumerate() {
        levels.insert(part.entry.level);
        let summary = reader.read_summary(i, &mut buf).expect("it reads");
        let (from, to) = (part.entry.first_tick, part.entry.latest_end);
        // a level said at the bank's start is none, one said later is the first
        let in_it = want.iter().filter(|t| **t > 0).filter(|t| (from..to).contains(*t)).count() as u64;
        assert_eq!(summary.signal(1).map_or(0, |s| s.changes), in_it, "ticks {from} to {to}");
        assert!(summary.signal(2).is_none_or(|s| s.changes == 0 && s.gap), "nobody said what it is");
    }
    assert!(levels.len() >= 2, "levels {levels:?}");
}
}

/// Chunks in which nothing changes hold no item: those of a hole are known by their ticks, to its last, and a file a delete left is
/// not read again.
#[test]
fn a_quiet_chunk_at_the_end_of_a_hole_is_not_read_again() {
    let root = tempfile::tempdir().expect("scratch");
    let log = eventfull_store::OpLog::of(root.path());
    log.refuse_deletes(true);
    let store = open(root.path());
    let mut w = begin(&store, RunOptions::deterministic());
    let run = w.id();
    let mut bank = bank(&mut w, 3, on(BankChain::Pieces));
    let track = track_def_id(&def(3));
    let window = eventfull_core::KeepWindow { age: Some(exact_units::Nanos::new(6)), bytes: None };
    let none = exact_units::Bytes::new(1);
    let on_disk = eventfull_core::KeepRule {
        disk: eventfull_core::KeepOnDisk::Window,
        ..eventfull_core::KeepRule::new(window, none, none)
    };
    store.set_keep_rule(None, (run, track), on_disk).expect("a rule");
    bank.push_word(0, Tick(1), 1).expect("in order");
    for n in 1..=100 {
        bank.advance(Tick(4 * n)).expect("in order");
        bank.seal().expect("a chunk");
    }
    drop(bank);
    w.close(CloseAs::Closed).expect("closed");
    store.close().expect("closed");
    let store = open(root.path());
    let holes = store.dropped_by_rules(run, track);
    let end = holes.last().expect("a hole").span.end().0;
    assert!(end > 300, "{holes:?}");
    assert_eq!(chunks(&store, run).first().map(|c| c.0), Some(end), "the first chunk left: {holes:?}");
    assert!(
        common::files_in(&common::project_path(root.path()).with_extension("files")).len() > 50,
        "the files are there"
    );
}

/// Whether a build of before banks takes the project at `path`: its check of the wire every piece states.
fn older_takes(path: &Path) -> Vec<bool> {
    let bytes = std::fs::read(path).expect("the project file");
    let pieces = crate::format::pieces(&bytes);
    pieces.iter().map(|p| reads_wire(WIRE_OF_KEEP_RULES, crate::format::wire_of(p))).collect()
}

#[test]
fn an_older_build_refuses_a_project_from_its_first_bank_on() {
    for chain in [BankChain::Shared, crate::common::own_bank()] {
        let root = tempfile::tempdir().expect("scratch");
        let path = project_path(root.path());
        let store = open(root.path());
        let mut w = begin(&store, RunOptions::deterministic());
        store.project().flush().expect("flushed");
        assert_eq!(older_takes(&path), [true], "{chain:?}: a run without a bank");
        let mut bank = bank(&mut w, 2, on(chain));
        // no flush: what a kill right here leaves, before any chunk in any file
        assert_eq!(older_takes(&path), [false], "{chain:?}: the bank is defined");
        bank.push_word(0, Tick(0), 1).expect("in order");
        bank.advance(Tick(10)).expect("in order");
        bank.seal().expect("a chunk");
        drop(bank);
        let run = w.id();
        w.close(CloseAs::Closed).expect("closed");
        store.cut().expect("a cut");
        store.close().expect("closed");

        // the bank removed, its bytes still there; then gone too
        let store = open(root.path());
        store.delete_run(run).expect("removed");
        store.cut().expect("a cut");
        store.project().flush().expect("flushed");
        assert_eq!(older_takes(&path), [false; 3], "{chain:?}: removed");
        store.undo().expect("brought back");
        store.delete_run(run).expect("removed");
        store.close().expect("closed");
        let store = open(root.path());
        store.compact().expect("compacted");
        store.close().expect("closed");
        assert!(older_takes(&path).iter().all(|takes| !takes), "{chain:?}: stated for good");
        let bytes = std::fs::read(&path).expect("the project file");
        assert_eq!(crate::format::wire_of(&bytes), Some(WIRE_OF_BANKS));
    }
}

/// A disk that is full when a chunk of a bank's own file is due: the writer says so, and its changes stay open, so a reader
/// of the process still has every level.
#[cfg(unix)]
#[test]
fn a_full_disk_loses_no_level_of_a_bank() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    let mut w = begin(&store, RunOptions::deterministic());
    let mut bank = bank(&mut w, 1, on(BankChain::Own));
    bank.push_word(0, Tick(3), 1).expect("in order");
    bank.advance(Tick(10)).expect("in order");
    bank.seal().expect("there is room");
    // at uneven ticks, so that they take more room than the file may grow
    let ticks: Vec<i64> = (0..20_000).map(|i| 10 + i * 7 + (i * i) % 5).collect();
    let values: Vec<u64> = (0..).take(ticks.len()).map(|i: u64| i & 1).collect();
    bank.push(0, &ticks, Planes::of_value(&values)).expect("in order");
    bank.advance(Tick(200_000)).expect("in order");

    let path = common::stream_path(root.path(), w.id(), track_def_id(&def(1)));
    let full = eventfull_testfork::FileSizeMax::set(std::fs::metadata(&path).expect("the file").len() + 500);
    for _ in 0..2 {
        bank.seal().expect_err("the disk is full");
    }
    drop(full);
    assert_eq!(chunks(&store, w.id()), [(0, 10, 1)], "none that is not whole");
    let held = store.read_run(w.id()).expect("the run");
    let read = held.bank(track_def_id(&def(1))).expect("a bank");
    let open = read.open().expect("its writer is here");
    assert_eq!((open.start(), read.known_to()), (10, 200_000));
    let (mut open_ticks, mut open_values) = (Vec::new(), Vec::new());
    for run in (0..).map_while(|i| open.run(0, i)) {
        assert_eq!(run.gap(), None, "nothing is missing");
        open_ticks.extend_from_slice(run.ticks());
        open_values.extend_from_slice(run.levels().value);
    }
    assert!(open_ticks == ticks, "{} ticks of {}", open_ticks.len(), ticks.len());
    assert!(open_values == values, "each with its level");
}
