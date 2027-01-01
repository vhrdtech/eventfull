//! What a reader sees of a bank while its writer writes a chunk.

use eventfull_core::{ProducerOwned, RunRecordOwned};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use shrink_wrap::prelude::UNib32;
use ww_tape::bank::{LevelsDefOwned, SignalDefOwned, SignalLevels};
use ww_tape::levels::StretchBuf;
use ww_tape::{Magnitude, TrackDefOwned, TrackKindOwned};

use super::{BankOptions, BankReader};
use crate::{MemoryBound, RunOptions, RunReader, Store, StoreOptions};

fn def() -> TrackDefOwned {
    let signal = SignalDefOwned {
        width: UNib32(1),
        levels: SignalLevels::Two,
        type_name: String::new(),
        value_names: UNib32(0),
    };
    TrackDefOwned {
        number: ww_tape::TrackNum::new(1),
        key: ww_tape::track_key(0xba, &[]),
        clock: ww_tape::ClockNum::new(1),
        dimensions: Vec::new(),
        items: ww_tape::ItemsOwned::RawBytes,
        label: "bank".into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Levels(LevelsDefOwned {
            signals: vec![signal],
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

fn record() -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: "bank".into(),
            version: ww_version::FullVersionOwned::new("eventfull_store".into(), ww_version::VersionOwned::new(0, 1, 0)),
            git_sha: String::new(),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    }
}

/// The ticks of every change `bank` tells of, from its chunks and then its open changes.
fn told(run: &RunReader, bank: &BankReader) -> Vec<i64> {
    let (mut ticks, mut buf) = (Vec::new(), StretchBuf::default());
    for i in 0..bank.chunks().len() {
        let chunk = run.bank_chunk(bank, i).expect("it reads").expect("whole");
        for stretch in chunk.stretches(0) {
            chunk.changes(stretch, &mut buf).expect("they unpack");
            ticks.extend_from_slice(buf.ticks());
        }
    }
    if let Some(open) = bank.open() {
        ticks.extend((0..).map_while(|i| open.run(0, i)).flat_map(|r| r.ticks().to_vec()));
    }
    ticks
}

/// A chunk is written before the open changes let go of what it holds. A reader takes the open changes first: with those
/// of before the write and a chain of after it, no change is told twice; with those of after it, none is missing.
#[test]
fn a_reader_tells_each_change_once_whenever_it_looks_at_a_chunk_being_written() {
    let store = Store::memory(StoreOptions::deterministic(), MemoryBound::dropping(1 << 30)).expect("in memory");
    let mut w = store.begin_run(&record(), RunOptions::deterministic()).expect("a run");
    let clock = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "host".into());
    w.add_clock(&clock.expect("a clock")).expect("added");
    let mut bank = w.add_bank_track(&def(), Tick(0), BankOptions::default()).expect("a bank");
    let live = std::sync::Arc::clone(&w.writer.shared().live);
    let mut want = Vec::new();
    bank.push_word(0, Tick(0), 0).expect("in order");
    for chunk in 0..5 {
        for i in 1..=100 {
            let tick = chunk * 1_000 + i * 7;
            bank.push_word(0, Tick(tick), i as u64 & 1).expect("in order");
            want.push(tick);
        }
        bank.advance(Tick((chunk + 1) * 1_000)).expect("in order");
        let before = live.banks_open();
        bank.seal().expect("a chunk");
        let mut held = store.read_run(w.id()).expect("the run");
        assert_eq!(told(&held, &held.bank(bank.id()).expect("a bank")), want, "both of after the write");
        held.set_open_banks(before);
        let reader = held.bank(bank.id()).expect("a bank");
        assert_eq!(told(&held, &reader), want, "the open changes of before it");
        assert_eq!(reader.known_to(), (chunk + 1) * 1_000);
    }
}
