//! A bank of digital signals (CORE-284): counted, and refused by name where a question has no answer for it.

use std::path::Path;

use eventfull_core::{ProducerOwned, RunRecordOwned};
use eventfull_query::Source;
use eventfull_store::{Aborted, BankChain, BankOptions, CloseAs, RunOptions, Store, StoreOptions};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::Magnitude;
use shrink_wrap::prelude::UNib32;
use ww_tape::bank::{LevelsDefOwned, SignalDefOwned, SignalLevels};
use ww_tape::levels::Planes;
use ww_tape::{TrackDefOwned, TrackKindOwned};

use crate::support::{ask, refused};

fn def(clock: u32) -> TrackDefOwned {
    let signal = SignalDefOwned {
        width: UNib32(1),
        levels: SignalLevels::Two,
        type_name: String::new(),
        value_names: UNib32(0),
    };
    TrackDefOwned {
        number: ww_tape::TrackNum::new(1),
        key: ww_tape::TrackKey(0x2b),
        clock: ww_tape::ClockNum::new(clock),
        dimensions: Vec::new(),
        items: ww_tape::ItemsOwned::RawBytes,
        label: "pins".into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Levels(LevelsDefOwned {
            signals: vec![signal; 3],
            scopes: Vec::new(),
            names: Vec::new(),
            value_names: Vec::new(),
            early: 0,
        }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// A closed run with a bank of 3 signals and 1,000 changes, on a clock of ten to the `digits` ticks a second, in the file at `path`; the project
/// states a need when a tick is shorter than 1 ns.
fn write(path: &Path, chain: BankChain, digits: i8) -> String {
    let mut options = StoreOptions::deterministic();
    options.project.needs_known = eventfull_store::KnownNeeds::named(["fine-clocks"]);
    let store = Store::open(path, options).expect("a store");
    if digits > 9 {
        store.require_need("fine-clocks").expect("stated");
    }
    let record = RunRecordOwned {
        producer: ProducerOwned {
            id: "probe".into(),
            version: ww_version::FullVersionOwned::new("probe".into(), ww_version::VersionOwned::new(0, 1, 0)),
            git_sha: String::new(),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    };
    let mut run = store.begin_run(&record, RunOptions::deterministic()).expect("a run");
    let clock = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, Rate::new(Magnitude::pow10(digits)), "host".into());
    let clock = run.add_clock(&clock.expect("a clock")).expect("added");
    let options = BankOptions { chain, chunk_changes: 100, ..BankOptions::default() };
    let mut bank = run.add_bank_track(&def(clock), Tick(0), options).expect("a bank");
    store.put(run.id(), &[bank.id()], None, Aborted::Allow).expect("a put");
    let ticks: Vec<i64> = (0..=1_000).collect();
    let values: Vec<u64> = ticks.iter().map(|t| t.cast_unsigned() & 1).collect();
    for (ticks, values) in ticks.chunks(50).zip(values.chunks(50)) {
        bank.push(1, ticks, Planes::of_value(values)).expect("in order");
        bank.advance(Tick(ticks[ticks.len() - 1] + 1)).expect("in order");
    }
    drop(bank);
    let [a, b, c, d, ..] = run.id().record;
    let id = format!("{:08x}", u32::from_be_bytes([a, b, c, d]));
    run.close(CloseAs::Closed).expect("closed");
    drop(run);
    store.close().expect("closed");
    id
}

#[test]
fn a_bank_tells_its_changes_and_is_refused_by_name_elsewhere() {
    for chain in [BankChain::Shared, BankChain::Own] {
        let dir = tempfile::tempdir().expect("scratch");
        let path = dir.path().join("p.wwt");
        let run = write(&path, chain, 9);
        let source = Source::open(&path, "eventfull_query tests").expect("it opens");
        // no lane draws it, so the list of tracks leaves it out: its run names it
        let told = ask(&source, &format!(r#"{{"question": "run", "run": "{run}"}}"#));
        assert!(told.to_string().contains("pins"), "{chain:?}: {told}");
        let id = format!("{:016x}", eventfull_store::describe::track_def_id(&def(1)).0);
        let of = |asked: &str| format!(r#"{{"question": "{asked}", "track": "{id}", "run": "{run}"}}"#);
        let track = ask(&source, &of("track"));
        assert!(track.to_string().contains("1000"), "{chain:?}: its changes: {track}");
        ask(&source, &of("storage"));
        for (asked, says) in [("items", "not listed"), ("stats", "changes, not numbers")] {
            let why = refused(&source, &of(asked));
            assert!(why.contains(says), "{chain:?}: {asked}: {why}");
        }
    }
}

/// Every need is known here, as times go by the clock's own rate: 1,001 ticks of 1 fs are about 1 ps.
#[test]
fn a_project_with_a_fine_clock_is_told_by_its_rate() {
    for (digits, tick, length) in [(9, "1 ns", "~1.00 µs"), (15, "1 fs", "~1.00 ps")] {
        let dir = tempfile::tempdir().expect("scratch");
        let path = dir.path().join("p.wwt");
        let run = write(&path, BankChain::Shared, digits);
        let source = Source::open(&path, "eventfull_query tests").expect("it opens whatever it needs");
        let id = format!("{:016x}", eventfull_store::describe::track_def_id(&def(1)).0);
        let told = ask(&source, &format!(r#"{{"question": "track", "track": "{id}", "run": "{run}"}}"#));
        assert_eq!((&told["clock"]["tick"], &told["track"]["span"]["length"]), (&tick.into(), &length.into()));
    }
}
