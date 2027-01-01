//! Maps that take the place of another between the same two clocks: one is held, each file ends with the newest, and
//! what they take has a limit (FEED-7).

use eventfull_core::EventsDef;
use eventfull_store::describe::{Described, track_def_id};
use eventfull_store::{CloseAs, MemoryBound, Refused, RunOptions, Store, StoreError, StoreOptions, StoreWriter};
use eventfull_time::{ClockKey, ClockMap, MapSegment, Ratio64, Tick};
use ww_tape::{Element, ElementDesc, Magnitude, SampleShape};

use crate::common::{self, DEV, HOST};
use crate::live::options;

/// Ticks of the device clock read as `at` more on the host's.
fn map(from: ClockKey, at: i64) -> ClockMap {
    let segment = MapSegment::new(Tick(0), None, Tick(at), Ratio64::ONE, 0).expect("not empty");
    ClockMap::new(from, HOST, vec![segment]).expect("a map")
}

fn begin(store: &Store, options: RunOptions) -> StoreWriter {
    let mut w = store.begin_run(&common::run_record(1), options).expect("begin");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_clock(&common::clock(DEV, "dev")).expect("clock");
    w
}

fn maps(d: &Described) -> Vec<ClockMap> {
    d.maps.values().cloned().collect()
}

crate::common::on_both_layouts! {
/// A series with a stream file of its own takes no item between the changes, so it learns of them once, with the sample after them. A
/// file holds the maps from the clocks that its tracks are on.
fn a_map_changed_thousands_of_times_ends_as_the_last_one_in_every_file() {
    const CHANGES: i64 = 5_000;
    let dir = tempfile::tempdir().expect("scratch");
    let path = common::project_path(dir.path());
    let store = Store::open(&path, StoreOptions::deterministic()).expect("open");
    let mut w = begin(&store, options(4, 0));
    let run = w.id();
    let shape = SampleShape::scalar(ElementDesc::of(Element::I32));
    let slow = crate::series::series_track(10, 2, "adc.v", shape, Ratio64::ONE, Magnitude::ONE);
    let mut samples = w.add_series_track(&slow, Tick(0), None, crate::common::own_series()).expect("a series");
    samples.push_samples(&[1i32, 2, 3]).expect("taken");
    samples.seal().expect("seals");
    let quick = common::track(1, 2, "link.rx", "a", EventsDef::INSTANTS);
    let mut items = w.add_events_track(&quick).expect("a track");
    for at in 1..=CHANGES {
        w.add_map(&map(DEV, at)).expect("replaces the one before");
        if at % 500 == 0 {
            items.push(Tick(at), Tick(at), 0, b"x").expect("taken");
        }
    }
    let last = [map(DEV, CHANGES)];
    assert_eq!(maps(&store.described(run).expect("reads")), last, "one is held while the run is written");
    // a file says a changed map before the next data that needs it
    samples.push_samples(&[4i32]).expect("taken");
    drop((items, samples));
    w.close(CloseAs::Closed).expect("closes");
    drop(w);
    store.close().expect("closes");
    drop(store);

    let r = common::run_reader(dir.path(), run);
    assert_eq!(maps(r.events.described()), last, "in the project file");
    let own = r.streams.get(&track_def_id(&slow)).expect("the stream file");
    assert_eq!(maps(own.described()), last, "in the file that took no item meanwhile");
}
}

#[test]
fn the_maps_that_replace_others_are_refused_past_their_limit() {
    let limited = RunOptions { replaced_maps_bytes_max: 0, ..options(4, 0) };
    let store = Store::memory(StoreOptions::deterministic(), MemoryBound::default()).expect("a store");
    let mut w = begin(&store, limited);
    w.add_map(&map(DEV, 1)).expect("the first of its clocks takes no place");
    for _ in 0..3 {
        w.add_map(&map(DEV, 1)).expect("the map held costs nothing");
    }
    let other = ClockKey(0xb007);
    w.add_clock(&common::clock(other, "other")).expect("clock");
    w.add_map(&map(other, 7)).expect("other clocks, no place taken");
    let e = w.add_map(&map(DEV, 2)).expect_err("past the limit");
    assert!(matches!(e, StoreError::Refused(Refused::MapsReplacedMax { max: 0 })), "{e:?}");
    let held = maps(&store.described(w.id()).expect("reads"));
    assert!(held.contains(&map(DEV, 1)) && held.len() == 2, "the map before stays: {held:?}");
    w.close(CloseAs::Closed).expect("the run goes on and closes");
}
