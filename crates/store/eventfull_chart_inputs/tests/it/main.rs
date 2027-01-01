//! Tracks of a store read as what charts take: edge times of a made jitter, exchanges like USB PD, I2C and CAN with a
//! known answer time, and frames on a bus.

#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod bus;
mod edges;
mod exchange;
mod steps;

use eventfull_core::{EventsDef, ProducerOwned, RunId, RunRecordOwned, TrackId};
use eventfull_datagen::named::{self, HeldOwned, NamedValueOwned, SheetOwned};
use eventfull_store::{CloseAs, EventsWriter, JoinedRun, RunOptions, Store, StoreOptions};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::Magnitude;
use shrink_wrap::prelude::*;
use ww_tape::{ClockNum, Ends, ItemsOwned, TrackDefOwned, TrackKey, TrackKindOwned, TrackNum, TrackRepeat, TypeRefOwned};
use ww_version::{FullVersionOwned, VersionOwned};

/// A tick is a microsecond.
fn clock() -> Clock {
    Clock::with_tick_resolution(ClockKey(0x5ec), ClockOrigin::Boot, Rate::new(Magnitude::pow10(6)), "host".into()).expect("a clock")
}

fn record() -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: "decoder".into(),
            version: FullVersionOwned::new("test".into(), VersionOwned::new(0, 1, 0)),
            git_sha: String::new(),
        },
        settings: None,
        inputs: Vec::new(),
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    }
}

/// An item of a decoded track: its ticks and its named values.
type Item = ([i64; 2], Vec<(&'static str, HeldOwned)>);

fn text(text: &str) -> HeldOwned {
    HeldOwned::Text(text.into())
}

fn number(value: u32) -> HeldOwned {
    HeldOwned::Number { value: f64::from(value), unit: String::new() }
}

/// The type of the items, under the hash the store checks its bundle by.
fn item_type() -> TypeRefOwned {
    TypeRefOwned {
        bundle: ww_self::signature::api_hash(&named::bundle()).to_vec(),
        ..named::type_ref()
    }
}

fn track_def(key: u64, ends: Ends) -> TrackDefOwned {
    TrackDefOwned {
        number: TrackNum::new(u32::try_from(key).expect("a small key")),
        key: TrackKey(key),
        clock: ClockNum::new(1),
        dimensions: Vec::new(),
        items: ItemsOwned::ShrinkWrap(item_type()),
        label: "bus".into(),
        repeat: TrackRepeat::Stream,
        kind: TrackKindOwned::Events(EventsDef { ends, flags: false }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// Writes `items` to `events`, one that starts before the item before it as a late one: past a sealed chunk.
fn push(events: &mut EventsWriter, items: &[Item]) {
    let mut last = i64::MIN;
    for (row, ([start, end], values)) in items.iter().enumerate() {
        if *start < last {
            events.seal().expect("sealed");
        }
        last = *start;
        let named = |(name, value): &(&str, HeldOwned)| NamedValueOwned { name: (*name).into(), value: value.clone() };
        let sheet = SheetOwned {
            row: u16::try_from(row).expect("few items"),
            values: values.iter().map(named).collect(),
        };
        let bytes = sheet.to_ww_bytes_owned().expect("an item encodes");
        events.push(Tick(*start), Tick(*end), 0, &bytes).expect("pushed");
    }
}

/// A project of one closed run, a track for each list of items.
struct Made {
    _root: tempfile::TempDir,
    store: Store,
    run: RunId,
    tracks: Vec<TrackId>,
}

impl Made {
    fn new(ends: Ends, tracks: &[Vec<Item>]) -> Self {
        let root = tempfile::tempdir().expect("scratch");
        let path = root.path().join("p.wwt");
        let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
        let mut options = RunOptions::deterministic();
        options.bundles.push((item_type().bundle, named::bundle()));
        let mut run = store.begin_run(&record(), options).expect("a run");
        run.add_clock(&clock()).expect("clock");
        let mut ids = Vec::new();
        for (key, items) in (1..).zip(tracks) {
            let def = track_def(key, ends);
            let mut events = run.add_events_track(&def).expect("events");
            push(&mut events, items);
            ids.push(eventfull_store::describe::track_def_id(&def));
        }
        let id = run.id();
        run.close(CloseAs::Closed).expect("closed");
        Self { _root: root, store, run: id, tracks: ids }
    }

    fn joined(&self) -> JoinedRun {
        self.store.read_joined(self.run).expect("read")
    }
}

fn near(got: f64, want: f64) {
    assert!((got - want).abs() < 1e-9, "{got} is not {want}");
}
