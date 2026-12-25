//! The maps of a module's run place the module's own clocks, and never say how two recordings lie (FEED-7).

use std::collections::BTreeSet;

use eventfull_core::{CallOwned, EventsDef, PutMapSegment, RunId, RunOnly};
use eventfull_store::clock_graph::{LeftOutWhy, MapLeftOut};
use eventfull_store::describe::track_def_id;
use eventfull_store::{
    Aborted, ClockGraph, CloseAs, MapSource, MemoryBound, MissingReferences, ProjectOptions, Refused, Store, StoreError, StoreOptions,
    StoreWriter,
};
use eventfull_time::{At, ClockKey, ClockMap, MapSegment, Ratio64, Rounding, Tick};

use crate::common::{self, HOST};
use crate::live::options;

/// Clocks of two devices that a recorder counts.
const ONE: ClockKey = ClockKey(0xd1);
const TWO: ClockKey = ClockKey(0xd2);
/// Clocks a module makes, one below the devices' keys and one above.
const OWN: ClockKey = ClockKey(0);
const OWN2: ClockKey = ClockKey(0xffff);

/// A map given: from, to, and the tick of the second clock at tick 0 of the first.
type Given = (ClockKey, ClockKey, i64);

fn segment(at: i64) -> MapSegment {
    MapSegment::new(Tick(0), None, Tick(at), Ratio64::ONE, 0).expect("not empty")
}

fn map((from, to, at): Given) -> ClockMap {
    ClockMap::new(from, to, vec![segment(at)]).expect("a map")
}

fn memory() -> Store {
    Store::memory(StoreOptions::deterministic(), MemoryBound::default()).expect("a store")
}

/// Run `seed` of a recorder, being written: it defines both devices' clocks and those of `maps`, and gives these.
fn recorder(store: &Store, seed: u64, maps: &[Given]) -> StoreWriter {
    let mut w = store.begin_run(&common::run_record(seed), options(1, 0)).expect("begin");
    let mut clocks = vec![ONE, TWO];
    clocks.extend(maps.iter().flat_map(|(from, to, _)| [*from, *to]));
    clocks.sort_unstable();
    clocks.dedup();
    for clock in clocks {
        w.add_clock(&common::clock(clock, "a clock")).expect("clock");
    }
    for given in maps {
        w.add_map(&map(*given)).expect("the map");
    }
    w
}

/// [recorder], with an item on each device's clock, closed: a file holds the clocks that its tracks are on.
fn recorded(store: &Store, seed: u64) -> RunId {
    let mut w = recorder(store, seed, &[]);
    for clock in [1, 2] {
        let def = common::track(clock, clock, &format!("device.{clock}"), "a", EventsDef::INSTANTS);
        let mut items = w.add_events_track(&def).expect("a track");
        items.push(Tick(1), Tick(1), 0, b"x").expect("an item");
    }
    close(w)
}

/// [recorder], of a module.
fn module(store: &Store, seed: u64, maps: &[Given]) -> StoreWriter {
    let w = recorder(store, seed, maps);
    w.mark_by_module().expect("marks");
    w
}

fn close(mut w: StoreWriter) -> RunId {
    let run = w.id();
    w.close(CloseAs::Closed).expect("closes");
    run
}

/// The tick of `to` at tick 100 of `from`, when the graph joins them.
fn told(graph: &ClockGraph, from: ClockKey, to: ClockKey) -> Option<i64> {
    let at = graph.convert(At::new(from, Tick(100)), to, Rounding::Floor).ok()?;
    Some(at.mapped.at.tick.0)
}

fn graph(store: &Store) -> ClockGraph {
    store.clock_graph().expect("the graph")
}

/// Runs whose maps are left out, and why, in order.
fn left_out(graph: &ClockGraph) -> Vec<(Vec<RunId>, LeftOutWhy)> {
    graph.left_out().iter().map(|MapLeftOut { runs, why, .. }| (runs.clone(), *why)).collect()
}

/// Whatever a module gives, the recorder's map stays; the seeds make either run the one of the lower id.
#[test]
fn a_module_never_moves_two_recordings_against_each_other() {
    let ways: [&[Given]; 5] = [
        // one clock of its own, with a map to each device
        &[(OWN, ONE, 0), (OWN, TWO, 777_000)],
        &[(ONE, OWN2, 0), (OWN2, TWO, 777_000)],
        // the recorder's own pair, either way
        &[(ONE, TWO, 777_000)],
        &[(TWO, ONE, 777_000)],
        // over two clocks of its own
        &[(OWN, ONE, 0), (OWN, OWN2, 777_000), (OWN2, TWO, 0)],
    ];
    for maps in ways {
        for (recorded, made) in [(1, 2), (2, 1)] {
            let store = memory();
            let _recorder = recorder(&store, recorded, &[(ONE, TWO, 1_000)]);
            let before = graph(&store);
            let made = module(&store, made, maps);
            let after = graph(&store);
            assert_eq!(told(&after, ONE, TWO), Some(1_100), "as the recorder measured it, with {maps:?}");
            assert_eq!(after.current(ONE, TWO), before.current(ONE, TWO), "the recorder's own map, with {maps:?}");
            let reported = after.loops().iter().any(|l| l.source == MapSource::Described { run: made.id() })
                || after.left_out().iter().any(|l| l.runs == [made.id()]);
            assert!(reported, "the map left out is told, with {maps:?}: {after:?}");
        }
    }
}

/// Two devices that nothing joins stay apart, whoever knows of the recordings.
#[test]
fn a_module_joins_no_recordings_that_nothing_joins() {
    let ways: [&[Given]; 3] = [
        &[(OWN, ONE, 0), (OWN, TWO, 5)],
        &[(ONE, TWO, 5)],
        &[(OWN, ONE, 0), (OWN, OWN2, 5), (OWN2, TWO, 0)],
    ];
    for maps in ways {
        let store = memory();
        let _recorder = recorder(&store, 1, &[]);
        let made = module(&store, 2, maps);
        let g = graph(&store);
        assert_eq!(told(&g, ONE, TWO), None, "with {maps:?}");
        assert_eq!(left_out(&g), [(vec![made.id()], LeftOutWhy::Foreign)], "with {maps:?}");
        if maps.len() > 1 {
            assert_eq!(told(&g, OWN, ONE), Some(100), "its own clock is placed once, with {maps:?}");
        }
        // a third run, of another module, does no better
        let _third = module(&store, 3, &[(OWN2, ONE, 9), (OWN2, TWO, 9)]);
        assert_eq!(told(&graph(&store), ONE, TWO), None, "with a third run and {maps:?}");
    }
}

/// The recording is in no layer: closed and never put, then deleted, then of an earlier open of the project.
#[test]
fn a_clock_of_a_recording_that_is_not_shown_is_not_the_modules_own() {
    let dir = tempfile::tempdir().expect("scratch");
    let open = || Store::open(&common::project_path(dir.path()), StoreOptions::deterministic()).expect("open");
    let store = open();
    let one = recorded(&store, 1);
    let mut made = module(&store, 2, &[(ONE, TWO, 5)]);
    let apart = |store: &Store, what: &str| assert_eq!(told(&graph(store), ONE, TWO), None, "{what}");
    apart(&store, "closed and not put");
    store.call(CallOwned::DeleteRun(RunOnly { run: one })).expect("deletes");
    apart(&store, "deleted");
    let run = made.id();
    let mut items = made.add_events_track(&common::track(1, 1, "made", "a", EventsDef::INSTANTS)).expect("a track");
    items.push(Tick(1), Tick(1), 0, b"x").expect("an item");
    drop(items);
    close(made);
    store.set_current(run).expect("shown");
    apart(&store, "with the module's run closed");
    store.close().expect("closes");
    drop(store);
    let store = open();
    apart(&store, "opened again");
    assert_eq!(left_out(&graph(&store)), [(vec![run], LeftOutWhy::Foreign)], "opened again, it is told");
}

#[test]
fn an_honest_modules_clock_is_placed() {
    let store = memory();
    let _recorder = recorder(&store, 1, &[(ONE, TWO, 1_000)]);
    // it gives the recorder's map again, as it was told it
    let made = module(&store, 2, &[(ONE, TWO, 1_000), (OWN, ONE, 50), (OWN2, OWN, 7)]);
    let g = graph(&store);
    assert_eq!(told(&g, OWN, TWO), Some(1_150), "through the recorder's map");
    assert_eq!(told(&g, OWN2, ONE), Some(157), "over a clock of its own");
    assert!(left_out(&g).is_empty(), "nothing is left out: {g:?}");
    assert!(g.loops().is_empty() && g.conflicts().is_empty(), "{g:?}");
    let source = MapSource::Described { run: made.id() };
    assert_eq!(g.current(OWN, ONE).map(|m| &m.source), Some(&source), "its own map is taken");
}

/// Modules that know nothing of each other name one clock: it is placed only while they agree.
#[test]
fn a_clock_that_two_modules_share_is_placed_while_they_agree() {
    let store = memory();
    let _recorder = recorder(&store, 1, &[]);
    let first = module(&store, 2, &[(OWN, ONE, 50)]);
    let mut second = module(&store, 3, &[(OWN, ONE, 50)]);
    // it names the clock and gives no map of it, so it has no say
    let mut third = module(&store, 4, &[]);
    third.add_clock(&common::clock(OWN, "a clock")).expect("clock");
    let g = graph(&store);
    assert_eq!((told(&g, OWN, ONE), left_out(&g)), (Some(150), vec![]), "they agree");

    second.add_map(&map((OWN, TWO, 9))).expect("a map more");
    let g = graph(&store);
    assert_eq!((told(&g, OWN, ONE), told(&g, OWN, TWO), told(&g, ONE, TWO)), (None, None, None), "not placed");
    let mut both = vec![first.id(), second.id()];
    both.sort_unstable();
    let why = LeftOutWhy::Contested { clock: OWN };
    assert_eq!(left_out(&g), [(both, why), (vec![second.id()], why)], "each map left out is told");
}

/// A run, its backfill run and its straightened run are one family: they never contest a clock.
#[test]
fn the_runs_made_of_a_modules_run_place_its_clock_as_it_does() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = Store::open(&common::project_path(dir.path()), StoreOptions::deterministic()).expect("open");
    let _recorder = recorder(&store, 1, &[]);
    let mut made = module(&store, 2, &[(OWN, ONE, 50)]);
    let mut items = made.add_events_track(&common::track(1, 1, "made", "a", EventsDef::INSTANTS)).expect("a track");
    for at in [100, 10] {
        items.push(Tick(at), Tick(at), 0, b"x").expect("an item");
    }
    drop(items);
    let run = close(made);
    let straight = store.straighten(run).expect("straightens").expect("there was a late item").run;
    store.set_current(run).expect("shown");
    store.set_current(straight).expect("shown over it");
    let g = graph(&store);
    assert_eq!((told(&g, OWN, ONE), left_out(&g)), (Some(150), vec![]), "one map, given by each");

    let mut again = store.reopen(run, options(1, 0)).expect("reopens");
    // a run taken again has the clocks of its tracks; its producer says the others again
    again.add_clock(&common::clock(ONE, "a clock")).expect("clock");
    again.add_map(&map((OWN, ONE, 60))).expect("another map");
    let g = graph(&store);
    assert!(told(&g, OWN, ONE).is_some(), "the family's clock is still placed");
    assert!(left_out(&g).is_empty(), "nobody contests it: {g:?}");
    assert_eq!(g.conflicts().len(), 1, "the runs differ, as those of a recorder would");
}

#[test]
fn a_map_track_of_a_module_is_left_out() {
    let store = memory();
    let _recorder = recorder(&store, 1, &[]);
    let mut made = module(&store, 2, &[]);
    let mut items = made.add_map_track(&common::clock(ONE, "a clock"), TWO, false).expect("a map track");
    items.push(&segment(777)).expect("an item");
    drop(items);
    let run = close(made);
    store.set_current(run).expect("shown");
    let g = graph(&store);
    assert_eq!(told(&g, ONE, TWO), None, "the devices stay apart");
    let told = left_out(&g);
    let [(runs, LeftOutWhy::Track { .. })] = told.as_slice() else {
        panic!("not told as a map track: {g:?}");
    };
    assert_eq!(*runs, [run], "it is told");
}

/// The person's segment joins clocks that a module's map had joined otherwise.
#[test]
fn a_manual_segment_goes_before_a_modules_map() {
    let store = memory();
    let _recorder = recorder(&store, 1, &[(ONE, TWO, 1_000)]);
    let _made = module(&store, 2, &[(OWN, ONE, 50)]);
    let put = |from, to, at| {
        store.call(CallOwned::PutMapSegment(PutMapSegment {
            from,
            to,
            segment: segment(at),
            one_way: false,
            from_run: None,
            to_run: None,
        }))
    };
    put(OWN, TWO, 2_003).expect("the module's map gives way");
    let g = graph(&store);
    assert_eq!((told(&g, OWN, TWO), told(&g, OWN, ONE)), (Some(2_103), Some(1_103)), "over the devices' map");
    assert_eq!(told(&g, ONE, TWO), Some(1_100), "the recorder's map stays");
    let refused = put(TWO, ONE, 0);
    assert!(
        matches!(refused, Err(StoreError::Refused(Refused::MapLoop { from: TWO, to: ONE }))),
        "a recorder's map does not: {refused:?}"
    );
}

#[test]
fn only_the_inputs_are_asked_whether_a_clock_differs() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = Store::open(&common::project_path(dir.path()), StoreOptions::deterministic()).expect("open");
    let hidden = recorded(&store, 1);
    store.call(CallOwned::DeleteRun(RunOnly { run: hidden })).expect("deletes");
    let w = store.begin_run(&common::run_record(2), options(1, 0)).expect("begin");
    let given = BTreeSet::from([hidden]);
    let differs = |clock: ClockKey, label: &str, inputs: &BTreeSet<RunId>| w.clock_differs(&common::clock(clock, label), inputs);
    assert!(!differs(ONE, "a clock", &given), "defined alike");
    assert!(differs(ONE, "another", &given), "by an input that is hidden");
    assert!(!differs(ONE, "another", &BTreeSet::new()), "a run that is no input has clocks of its own");
    assert!(!differs(HOST, "host", &given), "by no input");
    let mut live = store.begin_run(&common::run_record(3), options(1, 0)).expect("begin");
    live.add_clock(&common::clock(HOST, "host")).expect("clock");
    assert!(differs(HOST, "another", &BTreeSet::from([live.id()])), "by an input being written");
}

#[test]
fn a_clock_as_an_input_defines_it_differs_from_none() {
    let store = memory();
    let defined = |seed, label: &str| {
        let mut w = store.begin_run(&common::run_record(seed), options(1, 0)).expect("begin");
        w.add_clock(&common::clock(ONE, label)).expect("clock");
        w
    };
    let (input, other) = (defined(1, "device"), defined(2, "device, renamed"));
    let w = store.begin_run(&common::run_record(3), options(1, 0)).expect("begin");
    let differs = |label: &str, inputs: &[&StoreWriter]| {
        let inputs = inputs.iter().map(|i| i.id()).collect();
        w.clock_differs(&common::clock(ONE, label), &inputs)
    };
    assert!(!differs("device", &[]) && !differs("a third name", &[]), "without inputs it is the run's own");
    assert!(!differs("device", &[&input]), "as the input defines it");
    assert!(!differs("device", &[&other, &input]), "one of the inputs is enough");
    assert!(differs("device", &[&other]), "the input defines it otherwise");
    assert!(differs("a third name", &[&input, &other]), "no input defines it so");
}

/// The library that has a run is gone when the project opens: the run does not read, those being written know their clocks.
#[test]
fn a_run_that_does_not_read_says_nothing_of_a_clock() {
    let dir = tempfile::tempdir().expect("scratch");
    let (path, lib) = (common::project_path(dir.path()), dir.path().join("lib.wwt"));
    // each project has an id of its own
    let of_its_own = ProjectOptions { deterministic: false, ..ProjectOptions::deterministic() };
    let options_of = StoreOptions {
        missing_references: MissingReferences::Listed,
        ..StoreOptions::new(of_its_own)
    };
    let open = |path| Store::open(path, options_of.clone()).expect("open");
    let library = open(&lib);
    let run = recorded(&library, 1);
    let id = library.project().id();
    library.close().expect("closes");
    let store = open(&path);
    store.refer(id, "lib.wwt", false).expect("refers");
    let track = track_def_id(&common::track(1, 1, "device.1", "a", EventsDef::INSTANTS));
    store.put_from(id, run, &[track], None, Aborted::Refuse).expect("shown");
    store.close().expect("closes");

    std::fs::remove_file(&lib).expect("the library is there");
    let store = open(&path);
    let w = store.begin_run(&common::run_record(2), options(1, 0)).expect("begin");
    store.read_run(run).map(|_| ()).expect_err("the run does not read");
    let differs = |label: &str, inputs: &[RunId]| {
        let inputs = inputs.iter().copied().collect();
        w.clock_differs(&common::clock(ONE, label), &inputs)
    };
    assert!(!differs("a clock", &[run]) && !differs("another", &[run]), "nothing is known of it");
    let other = recorder(&store, 3, &[]);
    assert!(differs("another", &[run, other.id()]), "an input that reads still counts");
}
