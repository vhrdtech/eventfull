//! What a module does to the clock that a key alone means: what was saved by the key of a recording's clock stays on
//! that clock, and no module places it (FEED-7, CORE-235).

use std::path::Path;
use std::sync::Arc;

use eventfull_core::{ClockRef, InputReadOwned, ProjectId, RunId};
use eventfull_feed::WriteItems as _;
use eventfull_feed_api::Input;
use eventfull_feed_store::{ClockRefused, FeedEnd, SinkError, StoreSink};
use eventfull_store::describe::{clock_to_tape, track_def_id};
use eventfull_store::{Aborted, CloseAs, LeftOutWhy, MissingReferences, ProjectOptions, Store, StoreError, StoreOptions};
use eventfull_time::{Clock, ClockError, ClockKey, ClockOrigin, Rate, Tick};
use ww_tape::{ClockNum, DescribeOwned, ItemNum, Magnitude, TrackDefOwned, TrackNum};

use crate::attack::{define_clock, define_map, define_track, end, in_file, items, module_says, recorded};
use crate::made::{begin, begin_of};
use crate::source::{add, clock, instants};

const DEVICE: ClockKey = ClockKey(7);
const HOST: ClockKey = ClockKey(9);

/// Another clock under the key of the device.
fn slow() -> Clock {
    Clock::with_tick_resolution(DEVICE, ClockOrigin::Boot, Rate::new(Magnitude::pow10(6)), "slow".into()).expect("a clock")
}

/// A module's run of one item on clock 1 of `clocks`, with a map from clock 1 to clock 2 `ahead` ticks ahead.
fn module(store: &Store, clocks: &[Clock], ahead: Option<i64>) -> RunId {
    let mut sink = StoreSink::for_module(begin(store, "module"), &[]).expect("a sink");
    let run = sink.writer().id();
    let mut news: Vec<_> = (1..).zip(clocks).map(|(n, c)| define_clock(n, c)).collect();
    news.extend(ahead.map(|a| define_map(1, 2, a)));
    news.extend([define_track(&instants(1, "made")), items(1, 0, &[10], 1), end(1, 1)]);
    module_says(news, &mut sink);
    sink.close(FeedEnd::Finished).expect("closes");
    run
}

/// A run of an app made of the runs `inputs`, with a track on `clock`.
fn made_of(store: &Store, name: &str, inputs: &[RunId], clock: &Clock) -> RunId {
    let input = |run: &RunId| InputReadOwned { run: *run, tracks: vec![], last_close: None };
    let mut writer = begin_of(store, name, inputs.iter().map(input).collect());
    writer.add_clock(clock).expect("a clock");
    add(&mut writer, &instants(1, name)).push(Tick(10), Tick(10), 0, &[1]).expect("an event");
    let run = writer.id();
    writer.close(CloseAs::Closed).expect("closes");
    run
}

fn reopened(store: Arc<Store>, dir: &Path) -> Arc<Store> {
    Arc::into_inner(store).expect("the only one").close().expect("closes");
    in_file(dir, "p.wwt")
}

/// A project that shows a recording of another one, which counts the device at 1 GHz.
fn with_library(dir: &Path) -> (Arc<Store>, ProjectId, RunId) {
    let lib = in_file(dir, "lib.wwt");
    let (run, tracks) = recorded(&lib, "recorder", &[clock(DEVICE.0, "device")], None);
    let id = lib.project().id();
    Arc::into_inner(lib).expect("the only one").close().expect("closes");
    let store = in_file(dir, "p.wwt");
    store.refer(id, "lib.wwt", false).expect("refers");
    let track = tracks.first().expect("a track").id;
    store.put_from(id, run, &[track], None, Aborted::Refuse).expect("shown");
    (store, id, run)
}

/// The recording is removed; a module repeated its clock, as one does that was given the recording.
#[test]
fn a_module_does_not_place_the_clock_of_a_recording_removed_by_a_compact() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = in_file(dir.path(), "p.wwt");
    let (gone, _) = recorded(&store, "recorder", &[clock(DEVICE.0, "device")], None);
    recorded(&store, "host", &[clock(HOST.0, "host")], None);
    let made = module(&store, &[clock(DEVICE.0, "device"), clock(HOST.0, "host")], Some(777_000));
    store.set_current(made).expect("shown");
    let joined = |store: &Store| store.clock_graph().expect("the graph").has_path(DEVICE, HOST);
    assert!(!joined(&store), "both clocks are of recordings");
    store.delete_run(gone).expect("hides");
    assert!(!joined(&store), "hidden");
    store.compact().expect("compacts");
    assert!(!joined(&store), "what was saved on the device's clock is placed by the module");
}

#[test]
fn a_key_stays_with_a_removed_recording_that_only_a_module_agrees_with() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = in_file(dir.path(), "p.wwt");
    let (gone, _) = recorded(&store, "recorder", &[clock(DEVICE.0, "device")], None);
    module(&store, &[clock(DEVICE.0, "device")], None);
    store.delete_run(gone).expect("hides");
    store.compact().expect("compacts");
    let (later, _) = recorded(&store, "later", &[slow()], None);
    assert_ne!(store.clock_names().name(later, DEVICE), DEVICE, "the key was the 1 GHz clock's");
}

#[test]
fn a_module_takes_no_key_while_a_recording_does_not_read() {
    let dir = tempfile::tempdir().expect("scratch");
    let (store, _, run) = with_library(dir.path());
    let made = module(&store, &[slow()], None);
    let of_module = store.clock_names().saved(store.clock_names().name(made, DEVICE));
    assert_eq!(of_module, ClockRef { key: DEVICE, run: Some(made) }, "the recording keeps the key");
    Arc::into_inner(store).expect("the only one").close().expect("closes");
    let elsewhere = tempfile::tempdir().expect("scratch");
    std::fs::copy(dir.path().join("lib.wwt"), elsewhere.path().join("lib.wwt")).expect("away");
    std::fs::remove_file(dir.path().join("lib.wwt")).expect("away");
    let options = StoreOptions {
        missing_references: MissingReferences::Listed,
        ..StoreOptions::new(ProjectOptions { deterministic: false, ..ProjectOptions::deterministic() })
    };
    let store = Arc::new(Store::open(&dir.path().join("p.wwt"), options).expect("opens without the library"));
    let names = store.clock_names();
    // a comment put on the module's clock now is saved so
    let while_away = names.saved(names.name(made, DEVICE));
    drop(names);
    std::fs::copy(elsewhere.path().join("lib.wwt"), dir.path().join("lib.wwt")).expect("back");
    let store = reopened(store, dir.path());
    let names = store.clock_names();
    assert_eq!(names.name(run, DEVICE), DEVICE);
    assert_eq!(names.resolve(while_away), Some(names.name(made, DEVICE)), "the comment is on the recording's clock");
}

/// The library compacts the recording away; what this project saved on its clock names the key alone.
#[test]
fn a_module_takes_no_key_from_a_recording_its_own_project_removed() {
    let dir = tempfile::tempdir().expect("scratch");
    let (store, _, run) = with_library(dir.path());
    let made = module(&store, &[slow()], None);
    Arc::into_inner(store).expect("the only one").close().expect("closes");
    let lib = in_file(dir.path(), "lib.wwt");
    lib.delete_run(run).expect("hides");
    lib.compact().expect("compacts");
    Arc::into_inner(lib).expect("the only one").close().expect("closes");
    let store = in_file(dir.path(), "p.wwt");
    assert_ne!(store.clock_names().name(made, DEVICE), DEVICE, "the key was the recording's");
}

/// As above, with another recording in the library that agrees with the one removed.
#[test]
fn a_module_takes_no_key_from_a_removed_recording_that_another_agrees_with() {
    let dir = tempfile::tempdir().expect("scratch");
    let (store, _, run) = with_library(dir.path());
    let made = module(&store, &[slow()], None);
    Arc::into_inner(store).expect("the only one").close().expect("closes");
    let lib = in_file(dir.path(), "lib.wwt");
    recorded(&lib, "second", &[clock(DEVICE.0, "device")], None);
    lib.delete_run(run).expect("hides");
    lib.compact().expect("compacts");
    Arc::into_inner(lib).expect("the only one").close().expect("closes");
    let store = in_file(dir.path(), "p.wwt");
    assert_ne!(store.clock_names().name(made, DEVICE), DEVICE, "the key was the recording's");
}

/// An app's run over a module's track, a filter say, defines the clock of that track again, and no module made it.
#[test]
fn a_run_made_of_a_modules_track_takes_no_key_from_a_recording() {
    let dir = tempfile::tempdir().expect("scratch");
    let (store, _, run) = with_library(dir.path());
    module(&store, &[slow()], None);
    assert_eq!(store.clock_names().name(run, DEVICE), DEVICE);
    recorded(&store, "filter of the module's track", &[slow()], None);
    assert_eq!(store.clock_names().name(run, DEVICE), DEVICE, "the recording was there first");
}

#[test]
fn a_run_made_of_a_modules_track_leaves_the_modules_map() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = in_file(dir.path(), "p.wwt");
    recorded(&store, "host", &[clock(HOST.0, "host")], None);
    let made = module(&store, &[slow(), clock(HOST.0, "host")], Some(1000));
    store.set_current(made).expect("shown");
    let joined = |store: &Store| store.clock_graph().expect("the graph").has_path(DEVICE, HOST);
    assert!(joined(&store), "the module places its own clock");
    made_of(&store, "filter of the module's track", &[made], &slow());
    assert!(joined(&store), "a filter over the module's track took it off the axis");
}

/// A run made of a module's data and of a recording's is no module's: what it says of a clock may come from the recording.
/// So the clock is no longer the module's own, and the module's map does not place it.
#[test]
fn a_run_made_of_a_module_and_a_recording_is_no_modules() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = in_file(dir.path(), "p.wwt");
    let (host, _) = recorded(&store, "host", &[clock(HOST.0, "host")], None);
    let made = module(&store, &[slow(), clock(HOST.0, "host")], Some(1000));
    store.set_current(made).expect("shown");
    let of_both = made_of(&store, "of both", &[made, host], &slow());
    let of_module = made_of(&store, "of the module's", &[made], &slow());
    let of_that = made_of(&store, "of what is made of it", &[of_module], &slow());
    let marked = |run| store.described(run).expect("the definitions").by_module();
    assert_eq!([of_both, of_module, of_that].map(marked), [false, true, true]);
    let graph = store.clock_graph().expect("the graph");
    assert!(!graph.has_path(DEVICE, HOST), "the clock is not the module's own any more");
    let whys: Vec<_> = graph.left_out().iter().map(|l| l.why).collect();
    assert_eq!(whys, [LeftOutWhy::Foreign], "and the graph says so");
}

/// A comment on a module's clock, whose key nobody else has yet.
#[test]
fn what_is_saved_on_a_modules_clock_stays_on_it_when_a_recording_comes() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = in_file(dir.path(), "p.wwt");
    let made = module(&store, &[slow()], None);
    let saved = store.clock_names().saved(store.clock_names().name(made, DEVICE));
    recorded(&store, "recorder", &[clock(DEVICE.0, "device")], None);
    let names = store.clock_names();
    assert_eq!(names.resolve(saved), Some(names.name(made, DEVICE)), "it moved to the recording's clock");
}

/// No module: a recording of the project's own after one of a library.
#[test]
fn a_later_recording_takes_no_key_from_one_of_a_referenced_project() {
    let dir = tempfile::tempdir().expect("scratch");
    let (store, _, run) = with_library(dir.path());
    assert_eq!(store.clock_names().name(run, DEVICE), DEVICE);
    recorded(&store, "later", &[slow()], None);
    assert_eq!(store.clock_names().name(run, DEVICE), DEVICE, "the recording was there first");
}

/// The name in memory of a second clock is made of its key and run, which a module is given.
#[test]
fn a_module_that_defines_the_name_of_a_clock_as_a_key_changes_no_name() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = in_file(dir.path(), "p.wwt");
    recorded(&store, "first", &[clock(DEVICE.0, "device")], None);
    let (second, _) = recorded(&store, "second", &[slow()], None);
    let name = store.clock_names().name(second, DEVICE);
    module(&store, &[clock(name.0, "guessed")], None);
    assert_eq!(
        store.clock_names().name(second, DEVICE),
        name,
        "a view that holds the name now means the module's clock"
    );
}

/// The module writes in a library where nothing has the name, while the project that shows its run reads on in it.
#[test]
fn a_module_of_a_library_changes_no_name_of_the_project() {
    let dir = tempfile::tempdir().expect("scratch");
    let lib = in_file(dir.path(), "lib.wwt");
    let id = lib.project().id();
    let mut writer = begin(&lib, "module");
    writer.mark_by_module().expect("marks");
    let made = writer.id();
    let mut define = |n: u32, c: &Clock| {
        // a file has the clocks that its tracks are on
        let clock = ClockNum::new(writer.add_clock(c).expect("a clock"));
        let def = TrackDefOwned { clock, ..instants(n, &format!("made.{n}")) };
        add(&mut writer, &def).push(Tick(10), Tick(10), 0, &[1]).expect("an event");
        lib.project().flush().expect("flushes");
    };
    define(1, &clock(HOST.0, "host"));

    let store = in_file(dir.path(), "p.wwt");
    recorded(&store, "first", &[clock(DEVICE.0, "device")], None);
    let (second, _) = recorded(&store, "second", &[slow()], None);
    store.refer(id, "lib.wwt", false).expect("refers");
    let track = track_def_id(&instants(1, "made.1"));
    store.put_from(id, made, &[track], None, Aborted::Allow).expect("shown");
    let name = store.clock_names().name(second, DEVICE);
    assert_ne!(name, DEVICE);

    define(2, &clock(name.0, "guessed"));
    let library = store.referenced(id).expect("found");
    assert!(library.refresh().expect("reads on"));
    let follows = |store: &Store, when: &str| {
        let names = store.clock_names();
        assert_eq!(names.name(second, DEVICE), name, "{when}: the recording's clock");
        let guessed = names.name(made, name);
        assert_ne!(guessed, name, "{when}: the module's clock gives way");
        assert_eq!(names.saved(guessed), ClockRef { key: name, run: Some(made) }, "{when}");
    };
    follows(&store, "read on");
    drop(library);
    let store = reopened(store, dir.path());
    follows(&store, "opened again");
}

#[test]
fn a_clock_is_the_senders_or_an_inputs_and_counts_time() {
    let store = crate::made::memory();
    let (other, _) = recorded(&store, "recorder", &[clock(DEVICE.0, "device")], None);
    let mut sink = StoreSink::for_module(begin(&store, "module"), &[]).expect("a sink");
    let own = sink.writer().id();
    let mut def = clock_to_tape(1, &slow());
    for owner in [other.to_tape().0, [0xff; 32], [1; 32]] {
        def.owner = owner;
        let said = sink.define(&DescribeOwned::Clock(def.clone()));
        assert!(matches!(said, Err(SinkError::Clock { .. })), "{said:?}");
    }
    def.owner = [0; 32];
    let mut places = clock_to_tape(1, &Clock::places(DEVICE, "rows".to_owned()));
    let said = sink.define(&DescribeOwned::Clock(places.clone()));
    assert!(matches!(said, Err(SinkError::Clock { why: ClockRefused::Places, .. })), "{said:?}");
    places.rate = def.rate;
    let said = sink.define(&DescribeOwned::Clock(places));
    assert!(matches!(said, Err(SinkError::Store(StoreError::Clock(ClockError::PlacesRate)))), "{said:?}");
    def.origin = ww_tape::ClockOrigin::Boot;
    def.owner = own.to_tape().0;
    sink.define(&DescribeOwned::Clock(def)).expect("its own, by name");
    assert_eq!(store.clock_names().name(other, DEVICE), DEVICE);
    assert_ne!(store.clock_names().name(own, DEVICE), DEVICE);
}

/// A clock that no run defines, as that of the wall time, and a mark on it. A module defines its key, and a map from it.
#[test]
#[ignore = "CORE-235: a key nobody defines goes to who defines it"]
fn a_module_does_not_place_a_clock_that_no_run_defines_and_a_mark_is_on() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = in_file(dir.path(), "p.wwt");
    recorded(&store, "host", &[clock(HOST.0, "host")], None);
    // how a comment on the clock is saved now
    let saved = store.clock_names().saved(DEVICE);
    let made = module(&store, &[slow(), clock(HOST.0, "host")], Some(1000));
    store.set_current(made).expect("shown");
    let on = store.clock_names().resolve(saved);
    let graph = store.clock_graph().expect("the graph");
    assert!(on.is_none_or(|clock| !graph.has_path(clock, HOST)), "the module places the mark");
}

/// An app writes a run of a recording and of a module's data, which is marked as a module's: the clock that comes from the
/// recording is a recording's still.
#[test]
#[ignore = "CORE-235: one module input marks the whole run"]
fn a_module_does_not_place_a_recordings_clock_that_an_app_copied_with_a_modules_data() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = in_file(dir.path(), "p.wwt");
    recorded(&store, "host", &[clock(HOST.0, "host")], None);
    let input = |track, by_module| Input {
        track: TrackNum::new(track),
        run: eventfull_feed_api::RunId { record: [u8::try_from(track).expect("small"); 16], nonce: 0 },
        first_item: ItemNum::new(0),
        by_module,
    };
    let device = clock(DEVICE.0, "device");
    let mut copy = StoreSink::for_app(begin(&store, "copy"), &[input(1, false), input(2, true)]).expect("a sink");
    module_says(
        vec![
            define_clock(1, &device),
            define_track(&instants(1, "copied")),
            items(1, 0, &[10], 1),
            end(1, 1),
        ],
        &mut copy,
    );
    copy.close(FeedEnd::Finished).expect("closes");
    let made = module(&store, &[device, clock(HOST.0, "host")], Some(1000));
    store.set_current(made).expect("shown");
    let graph = store.clock_graph().expect("the graph");
    assert!(!graph.has_path(DEVICE, HOST), "another module places it");
}
