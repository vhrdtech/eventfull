//! Items at the last tick, `i64::MAX`, after which there is none (FEED-7).

use eventfull_core::{Ends, EventsDef, RunId, TrackId};
use eventfull_store::describe::track_def_id;
use eventfull_store::{Catalogue, CloseAs, MemoryBound, Store, StoreOptions, StoreWriter};
use eventfull_time::Tick;

use crate::common::{self, HOST};
use crate::live::options;

const LAST: i64 = i64::MAX;
const SPANS: EventsDef = EventsDef { ends: Ends::Spans, flags: false };

/// A store in a file and one in memory.
fn stores(dir: &tempfile::TempDir) -> [Store; 2] {
    [
        Store::open(&common::project_path(dir.path()), StoreOptions::deterministic()).expect("open"),
        Store::memory(StoreOptions::deterministic(), MemoryBound::default()).expect("a store"),
    ]
}

fn begin(store: &Store) -> StoreWriter {
    // a chunk per item, so several chunks end at the last tick
    let mut w = store.begin_run(&common::run_record(1), options(1, 0)).expect("begin");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w
}

/// The start and end of each item the timeline gives of `track`.
fn read(store: &Store, track: TrackId) -> Vec<(i64, i64)> {
    let timeline = store.timeline().expect("a timeline");
    let items = timeline.track(track).expect("the track").items(None).expect("reads").items;
    items.iter().map(|i| (i.start, i.end)).collect()
}

#[test]
fn items_up_to_the_last_tick_read_live_and_closed() {
    let cases: [&[(i64, i64)]; 5] = [
        &[(LAST, LAST)],
        &[(LAST, LAST), (LAST, LAST), (LAST, LAST)],
        &[(5, LAST)],
        &[(5, 6), (7, LAST), (LAST, LAST)],
        &[(0, LAST), (LAST - 1, LAST - 1), (LAST, LAST)],
    ];
    for written in cases {
        let dir = tempfile::tempdir().expect("scratch");
        for store in stores(&dir) {
            let def = common::track(1, 1, "link.rx", "a", SPANS);
            let track = track_def_id(&def);
            let mut w = begin(&store);
            let run: RunId = w.id();
            let mut items = w.add_events_track(&def).expect("a track");
            for (start, end) in written {
                items.push(Tick(*start), Tick(*end), 0, b"x").expect("taken");
            }
            assert_eq!(read(&store, track), written, "while it is written");
            drop(items);
            w.close(CloseAs::Closed).expect("closes");
            store.set_current(run).expect("shown");
            assert_eq!(read(&store, track), written, "once closed");
            assert!(Catalogue::new().refresh(&store, &[]).expect("reads"), "the catalogue has the track");
            store.close().expect("closes");
        }
    }
}

/// A newer run that holds the last tick alone takes it from the older one, and nothing else.
#[test]
fn the_newer_run_owns_the_last_tick() {
    let dir = tempfile::tempdir().expect("scratch");
    for store in stores(&dir) {
        let def = common::track(1, 1, "link.rx", "a", SPANS);
        for (seed, written) in [(1, [(3, 4), (LAST, LAST)].as_slice()), (2, [(LAST, LAST)].as_slice())] {
            let mut w = store.begin_run(&common::run_record(seed), options(1, 0)).expect("begin");
            w.add_clock(&common::clock(HOST, "host")).expect("clock");
            let mut items = w.add_events_track(&def).expect("a track");
            for (start, end) in written {
                items.push(Tick(*start), Tick(*end), 0, b"x").expect("taken");
            }
            drop(items);
            let run = w.id();
            w.close(CloseAs::Closed).expect("closes");
            store.put(run, &[track_def_id(&def)], None, eventfull_store::Aborted::Allow).expect("put");
        }
        assert_eq!(read(&store, track_def_id(&def)), [(3, 4), (LAST, LAST)], "one item at the last tick, not two");
        store.close().expect("closes");
    }
}
