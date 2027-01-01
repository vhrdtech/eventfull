//! Items and samples at the last tick, `i64::MAX`, after which there is none (FEED-7).

use eventfull_core::{Ends, EventsDef, RunId, TrackId};
use eventfull_store::describe::track_def_id;
use eventfull_store::{Catalogue, CloseAs, CodecError, MemoryBound, SeriesChain, Store, StoreError, StoreOptions, StoreWriter};
use eventfull_time::{ClockSpan, Ratio64, Tick, TickSpan};
use ww_tape::{Element, ElementDesc, Magnitude, SampleShape, SeriesError};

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
            store.put(run, &[track], None, eventfull_store::Aborted::Allow).expect("shown while it is written");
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

/// A newer run shown over the last tick alone takes it from the older one, and nothing else.
#[test]
fn the_newer_run_owns_the_last_tick() {
    let dir = tempfile::tempdir().expect("scratch");
    for store in stores(&dir) {
        let def = common::track(1, 1, "link.rx", "a", SPANS);
        // a put without a range would take the place of the one before whole
        let last = ClockSpan { clock: HOST, span: TickSpan::instant(Tick(LAST)) };
        for (seed, written, range) in [
            (1, [(3, 4), (LAST, LAST)].as_slice(), None),
            (2, [(LAST, LAST)].as_slice(), Some(last)),
        ] {
            let mut w = store.begin_run(&common::run_record(seed), options(1, 0)).expect("begin");
            w.add_clock(&common::clock(HOST, "host")).expect("clock");
            let mut items = w.add_events_track(&def).expect("a track");
            for (start, end) in written {
                items.push(Tick(*start), Tick(*end), 0, b"x").expect("taken");
            }
            drop(items);
            let run = w.id();
            w.close(CloseAs::Closed).expect("closes");
            store.put(run, &[track_def_id(&def)], range, eventfull_store::Aborted::Allow).expect("put");
        }
        assert_eq!(read(&store, track_def_id(&def)), [(3, 4), (LAST, LAST)], "one item at the last tick, not two");
        store.close().expect("closes");
    }
}

crate::common::on_both_layouts! {
/// Samples of which one has no tick are refused whole, and the run closes with what it took.
fn samples_past_the_last_tick_are_refused_when_pushed() {
    let shape = SampleShape::scalar(ElementDesc::of(Element::I32));
    let dir = tempfile::tempdir().expect("scratch");
    for store in stores(&dir) {
        for (seed, chain) in [(1, SeriesChain::Shared), (2, crate::common::own_series())] {
            let mut w = store.begin_run(&common::run_record(seed), options(1, 0)).expect("begin");
            w.add_clock(&common::clock(HOST, "host")).expect("clock");
            let def = crate::series::series_track(10, 1, "adc.v", shape, Ratio64::ONE, Magnitude::ONE);
            let mut samples = w.add_series_track(&def, Tick(LAST - 1), None, chain).expect("a series");
            let e = samples.push_samples(&[1i32, 2, 3]).expect_err("the third has no tick");
            assert!(matches!(e, StoreError::Codec(CodecError::Series(SeriesError::TickOverflow { .. }))), "{e:?}");
            samples.push_samples(&[4i32]).expect("nothing of that push was taken");
            samples.push_samples(&[5i32]).expect("at the last tick");
            samples.push_samples(&[6i32]).expect_err("past it");
            drop(samples);
            let run = w.id();
            w.close(CloseAs::Closed).expect("the run closes");
            let r = store.read_run(run).expect("reads");
            let id = track_def_id(&def);
            let held: u64 = r.chain_of(id).chunks(id).expect("chunks").iter().map(|c| c.count).sum();
            assert_eq!(held, 2, "the samples taken");
        }
        store.close().expect("closes");
    }
}
}
