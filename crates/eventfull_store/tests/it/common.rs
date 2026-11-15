//! A result of three event tracks on two clocks, written from seeded workloads.

use std::path::Path;

use eventfull_core::{Ends, EventsDef, ProducerOwned, RunRecordOwned};
use eventfull_store::{ChainReader, EventItem, ReadMode, ResultFinished, ResultOptions, ResultWriter};
use eventfull_time::{Clock, ClockKey, ClockMap, ClockOrigin, MapSegment, Rate, Tick};
use exact_units::{Magnitude, Ratio64};
use shrink_wrap::prelude::UNib32;
use ww_tape::{DimensionOwned, TrackDefOwned};
use ww_version::{FullVersionOwned, VersionOwned};

pub const HOST: ClockKey = ClockKey(0x4057);
pub const DEV: ClockKey = ClockKey(0xde7);

pub fn run_record(seed: u64) -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: "test".into(),
            version: FullVersionOwned::new("eventfull_store".into(), VersionOwned::new(0, 4, 0)),
            git_sha: format!("{seed:x}"),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
    }
}

/// A 1 GHz clock.
pub fn clock(key: ClockKey, label: &str) -> Clock {
    let rate = Rate::new(Magnitude::pow10(9));
    Clock::with_tick_resolution(key, ClockOrigin::Boot, rate, label.into()).expect("a clock")
}

pub fn track(number: u32, clock: u32, label: &str, input: &str, kind: EventsDef) -> TrackDefOwned {
    TrackDefOwned {
        number: UNib32(number),
        key: ww_tape::track_key(0xabc, &[number]),
        clock: UNib32(clock),
        dimensions: vec![DimensionOwned { name: "input".into(), value: input.into() }],
        api: FullVersionOwned::new("test_api".into(), VersionOwned::new(1, 0, 0)),
        bundle: vec![],
        path: vec![UNib32(number)],
        item: None,
        label: label.into(),
        sticky: false,
        kind: ww_tape::TrackKindOwned::Events(kind),
    }
}

/// One track's items as written.
pub struct Written {
    pub def: TrackDefOwned,
    pub items: Vec<EventItem>,
}

/// The tracks of [write]: bursty instants with flags, spans, periodic instants on the device clock.
pub fn workloads(n: usize, seed: u64) -> Vec<(TrackDefOwned, Vec<EventItem>)> {
    let bursty = eventfull_datagen::bursty(n, seed);
    let spans = eventfull_datagen::bursty_spans(n, seed + 1);
    let periodic = eventfull_datagen::periodic_jitter(n, seed + 2, 1000, 100);
    let items = |w: &eventfull_datagen::Workload, flags: bool| -> Vec<EventItem> {
        w.starts
            .iter()
            .enumerate()
            .map(|(i, s)| EventItem {
                ordinal: i as u64,
                start: *s,
                end: w.ends.as_ref().map_or(*s, |e| e[i]),
                flags: if flags && i % 7 == 0 { 1 << (i % 3) } else { 0 },
                payload: (0..(i % 11)).map(|b| (b * 31 + i) as u8).collect(),
                suspect: false,
            })
            .collect()
    };
    vec![
        (track(1, 1, "rx.frames", "a", EventsDef { ends: Ends::Instants, flags: true }), items(&bursty, true)),
        (
            track(2, 1, "rx.transfers", "a", EventsDef { ends: Ends::Spans, flags: false }),
            items(&spans, false),
        ),
        (track(3, 2, "dev.tick", "b", EventsDef::INSTANTS), items(&periodic, false)),
    ]
}

/// Write the [workloads] as one result under `root`, interleaving the tracks by item.
pub fn write(root: &Path, n: usize, seed: u64, options: ResultOptions) -> (ResultFinished, Vec<Written>) {
    let mut w = start(root, seed, options);
    let written = push_events(&mut w, n, seed);
    (w.finish().expect("finish"), written)
}

/// A result of `run_record(seed)` with the host and device clocks and the map between them.
pub fn start(root: &Path, seed: u64, options: ResultOptions) -> ResultWriter {
    let mut w = ResultWriter::create(root, &run_record(seed), options).expect("create");
    assert_eq!(w.add_clock(&clock(HOST, "host")).expect("clock"), 1);
    assert_eq!(w.add_clock(&clock(DEV, "dev")).expect("clock"), 2);
    let map = ClockMap::new(DEV, HOST, vec![MapSegment::new(Tick(0), None, Tick(500), Ratio64::ONE, 3).expect("segment")]).expect("map");
    w.add_map(&map).expect("map");
    w
}

/// Add the [workloads] as events tracks and push their items, interleaved by item.
pub fn push_events(w: &mut ResultWriter, n: usize, seed: u64) -> Vec<Written> {
    let tracks = workloads(n, seed);
    for (def, _) in &tracks {
        w.add_events_track(def).expect("track");
    }
    for i in 0..n {
        for (def, items) in &tracks {
            let it = &items[i];
            w.push(def.number.0, Tick(it.start), Tick(it.end), it.flags, &it.payload).expect("push");
        }
    }
    tracks.into_iter().map(|(def, items)| Written { def, items }).collect()
}

/// Every item of every written track read back equals what was written.
pub fn assert_items<S: ww_tape::ByteSource>(r: &ChainReader<S>, written: &[Written])
where
    S::Error: Send + Sync + 'static,
{
    for w in written {
        let id = eventfull_store::describe::track_def_id(&w.def);
        assert_eq!(r.items(id, None).expect("items"), w.items, "track {}", w.def.label);
    }
}

pub fn read_dir(dir: &Path) -> ChainReader<std::fs::File> {
    ChainReader::open_dir(dir, ReadMode::Prefix).expect("open")
}
