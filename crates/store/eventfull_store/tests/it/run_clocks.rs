//! Every run reads its own clocks and maps, whatever other runs of the file define under the same keys: written one
//! after the other or at once, reopened, recovered, compacted, cut and copied; a key that runs define as different
//! clocks is two clocks, each named for itself; a file of an older build, whose runs share one clock per key (CORE-235).

use std::collections::BTreeSet;
use std::convert::Infallible;
use std::path::Path;

use eventfull_core::{
    Actor, ActorId, AnchorOwned, CallOwned, ClockRef, ClockSpan, EventsDef, OnOwned, Pin, Place, PutMapSegment, RunDescribeOwned, RunId,
    TypedItemOwned, UserItemOwned, WIRE_OF_OWNED_CLOCKS, WIRE_WITHOUT_BLOBS, WireVersion,
};
use eventfull_store::describe::clock_to_tape;
use eventfull_store::{
    Aborted, ClockGraph, CloseAs, Described, Refused, RunOptions, RunRefused, Storage, Store, StoreError, StoreOptions, StoreWriter,
    TrackOwner,
};
use eventfull_time::{At, Clock, ClockKey, ClockMap, ClockOrigin, MapSegment, Rate, Ratio64, Rounding, Tick, TickSpan};
use shrink_wrap::prelude::*;
use ww_tape::{ClockSpec, DescribeOwned, Items, Magnitude, TrackKind, TrackRepeat, TrackSpec};

use crate::common::{self, HOST};
use crate::live::{options, track_id};
use crate::references::own_id;

/// The clock that the runs define differently.
const DEVICE: ClockKey = ClockKey(0xd1);
/// Another device's clock.
const OTHER: ClockKey = ClockKey(0xd2);

/// What a run says of the device: the power of ten of its rate, and the host's tick at the device's tick 0.
type Says = (i8, i64);
const FIRST: Says = (9, 1_000);
const SECOND: Says = (6, 5_000);

fn device(exponent: i8) -> Clock {
    let rate = Rate::new(Magnitude::pow10(exponent));
    Clock::with_tick_resolution(DEVICE, ClockOrigin::Boot, rate, "device".into()).expect("a clock")
}

fn segment(at: i64) -> MapSegment {
    MapSegment::new(Tick(0), None, Tick(at), Ratio64::ONE, 0).expect("not empty")
}

fn map(from: ClockKey, to: ClockKey, at: i64) -> ClockMap {
    ClockMap::new(from, to, vec![segment(at)]).expect("a map")
}

fn begin(store: &Store, seed: u64) -> StoreWriter {
    store.begin_run(&common::run_record(seed), options(1, 0)).expect("begin")
}

/// Define the device's clock as number 1, the host's as number 2 and the map between them.
fn define(w: &mut StoreWriter, (exponent, at): Says) {
    assert_eq!(w.add_clock(&device(exponent)).expect("the device's clock"), 1);
    assert_eq!(w.add_clock(&common::clock(HOST, "host")).expect("the host's clock"), 2);
    w.add_map(&map(DEVICE, HOST, at)).expect("the map");
}

/// Add track `number` on clock `clock` of the run, with an item.
fn add_track(w: &mut StoreWriter, number: u32, clock: u32) {
    let def = common::track(number, clock, &format!("track.{number}"), "a", EventsDef::INSTANTS);
    let mut items = w.add_events_track(&def).expect("a track");
    items.push(Tick(10), Tick(10), 0, b"x").expect("an item");
}

/// A track on each of the two clocks of [define]: a file holds the clocks its tracks are on.
fn fill(w: &mut StoreWriter) {
    add_track(w, 1, 1);
    add_track(w, 2, 2);
}

fn close(mut w: StoreWriter) -> RunId {
    let run = w.id();
    w.close(CloseAs::Closed).expect("closes");
    run
}

fn written(store: &Store, seed: u64, says: Says) -> RunId {
    let mut w = begin(store, seed);
    define(&mut w, says);
    fill(&mut w);
    close(w)
}

fn open(path: &Path) -> Store {
    Store::open(path, own_id()).expect("open")
}

/// Assert that the definitions of `run` say `says`, once, and that its tracks are on its own clocks.
fn assert_says(store: &Store, run: RunId, says: Says, when: &str) {
    let d = store.described(run).expect("the definitions");
    let rates: Vec<Rate> = d.clocks.values().filter(|c| c.key() == DEVICE).filter_map(Clock::rate).collect();
    assert_eq!(rates, [device(says.0).rate().expect("a rate")], "{when}: the device's rate");
    let maps: Vec<_> = d.maps.values().map(|m| (m.from(), m.to(), m.segments().to_vec())).collect();
    assert_eq!(maps, [(DEVICE, HOST, vec![segment(says.1)])], "{when}: the map");
    assert!(!d.tracks.is_empty(), "{when}: the run has tracks");
    for t in d.tracks.values() {
        assert!(d.clocks.contains_key(&t.clock.get()), "{when}: {} is on a clock of the run", t.label);
    }
}

/// Assert that both runs of the project at `path` say what they said, in the store that is open and in the next one.
fn assert_both(store: Store, path: &Path, [first, second]: [RunId; 2], when: &str) {
    assert_says(&store, first, FIRST, when);
    assert_says(&store, second, SECOND, when);
    store.close().expect("closes");
    drop(store);
    let store = open(path);
    assert_says(&store, first, FIRST, &format!("{when}, opened again"));
    assert_says(&store, second, SECOND, &format!("{when}, opened again"));
    store.close().expect("closes");
}

#[test]
fn a_run_after_another_changes_nothing_of_it() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("p.wwt");
    let store = open(&path);
    let runs = [written(&store, 1, FIRST), written(&store, 2, SECOND)];
    assert_both(store, &path, runs, "one after the other");
}

#[test]
fn a_run_reopened_after_another_goes_on_with_its_own_clocks() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("p.wwt");
    let store = open(&path);
    let runs = [written(&store, 1, FIRST), written(&store, 2, SECOND)];
    let mut w = store.reopen(runs[0], options(1, 0)).expect("reopens");
    let clock = w.clock_number(&device(FIRST.0)).expect("the run has the clock it had");
    assert_eq!(w.clock_number(&device(SECOND.0)), None, "and none of the other run's");
    add_track(&mut w, 3, clock);
    close(w);
    assert_eq!(store.described(runs[0]).expect("definitions").tracks.len(), 3, "a track more");
    assert_both(store, &path, runs, "reopened");
}

/// Both runs are open, and the first writes before the second defines or after it.
#[test]
fn runs_written_at_once_keep_their_own_clocks() {
    for first_writes_first in [true, false] {
        let dir = tempfile::tempdir().expect("scratch");
        let path = dir.path().join("p.wwt");
        let store = open(&path);
        let (mut one, mut two) = (begin(&store, 1), begin(&store, 2));
        define(&mut one, FIRST);
        if first_writes_first {
            fill(&mut one);
        }
        define(&mut two, SECOND);
        fill(&mut two);
        if !first_writes_first {
            fill(&mut one);
        }
        let runs = [one.id(), two.id()];
        assert_says(&store, runs[0], FIRST, "while written");
        assert_says(&store, runs[1], SECOND, "while written");
        let runs = [close(one), close(two)];
        assert_both(store, &path, runs, &format!("at once, the first writes first: {first_writes_first}"));
    }
}

#[test]
fn a_cut_carries_the_clocks_of_every_run() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("p.wwt");
    let store = open(&path);
    let (mut one, mut two) = (begin(&store, 1), begin(&store, 2));
    define(&mut one, FIRST);
    define(&mut two, SECOND);
    fill(&mut one);
    fill(&mut two);
    store.cut().expect("cuts");
    // both go on in the new piece
    add_track(&mut one, 3, 1);
    add_track(&mut two, 3, 1);
    let runs = [close(one), close(two)];
    store.cut().expect("cuts");
    assert_both(store, &path, runs, "cut");
}

/// The writers stop without a close: the next open recovers both runs.
#[test]
fn a_recovery_keeps_the_clocks_of_every_run() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("p.wwt");
    let store = open(&path);
    let (mut one, mut two) = (begin(&store, 1), begin(&store, 2));
    define(&mut one, FIRST);
    define(&mut two, SECOND);
    fill(&mut one);
    fill(&mut two);
    let runs = [one.id(), two.id()];
    drop((one, two));
    drop(store);
    let store = open(&path);
    assert!(store.project().state().runs[&runs[0]].recovered, "the run was left open");
    assert_both(store, &path, runs, "recovered");
}

#[test]
fn a_compact_keeps_the_clocks_of_the_runs_it_keeps() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("p.wwt");
    let store = open(&path);
    let runs = [written(&store, 1, FIRST), written(&store, 2, SECOND)];
    let gone = written(&store, 3, (3, 9_000));
    store.delete_run(gone).expect("hides");
    store.compact().expect("compacts");
    assert_both(store, &path, runs, "compacted");
}

/// The key alone goes on naming the clock of the run that is gone: what was saved by it never moves to another clock.
#[test]
fn a_key_never_moves_to_another_clock_by_a_compact() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("p.wwt");
    let store = open(&path);
    let [first, second] = [written(&store, 1, FIRST), written(&store, 2, SECOND)];
    let name = store.clock_names().name(second, DEVICE);
    assert_ne!(name, DEVICE, "the first run keeps the key");
    store.delete_run(first).expect("hides");
    store.compact().expect("compacts");
    let of_second = ClockRef { key: DEVICE, run: Some(second) };
    assert_eq!(store.clock_names().resolve(of_second), Some(name));
    store.close().expect("closes");
    let store = open(&path);
    let names = store.clock_names();
    assert_eq!(names.resolve(of_second), Some(name), "opened again");
    assert_eq!(names.resolve(DEVICE.into()), Some(DEVICE), "the key alone is not the second run's clock");
    assert_says(&store, second, SECOND, "the run left");
}

/// Two runs of one track, each with its own map from the device to the host: the second is shown over the first, since its
/// own map places it, though nothing showed the run before. One without a map stays refused.
#[test]
fn a_closed_run_is_shown_over_another_by_its_own_map() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = open(&dir.path().join("p.wwt"));
    let [first, second] = [written(&store, 1, FIRST), written(&store, 2, SECOND)];
    let mut w = begin(&store, 3);
    w.add_clock(&device(3)).expect("a third rate");
    add_track(&mut w, 1, 1);
    let unmapped = close(w);
    store.set_current(first).expect("shown");
    store.set_current(second).expect("placed by its own map");
    let track = eventfull_store::describe::track_def_id(&common::track(1, 1, "track.1", "a", EventsDef::INSTANTS));
    let read = store.timeline().expect("timeline").track(track).expect("the track");
    assert_eq!(
        read.clock,
        Some(store.clock_names().name(second, DEVICE)),
        "it counts the clock of the run shown last"
    );
    let refused = store.set_current(unmapped).expect_err("nothing places it");
    assert!(matches!(refused, StoreError::Runs(RunRefused::OtherClock { .. })), "{refused:?}");
}

/// An unsaved run counts its entries by itself: what it defines never takes the key from a run recorded before it, nor
/// once it is saved.
#[test]
fn an_unsaved_run_takes_no_key_from_a_recording() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = open(&dir.path().join("p.wwt"));
    let recorded = [written(&store, 1, FIRST), written(&store, 2, FIRST)];
    let o = RunOptions { storage: Storage::unsaved(), ..options(1, 0) };
    let mut w = store.begin_run(&common::run_record(3), o).expect("begin");
    define(&mut w, SECOND);
    fill(&mut w);
    let assert_keys = |when: &str| {
        let names = store.clock_names();
        assert_eq!(recorded.map(|r| names.name(r, DEVICE)), [DEVICE; 2], "{when}: the recordings keep the key");
        assert_ne!(names.name(w.id(), DEVICE), DEVICE, "{when}: the unsaved run's clock is another");
    };
    assert_keys("unsaved");
    store.save_run(w.id()).expect("saves");
    assert_keys("saved");
}

#[test]
fn copies_of_a_project_keep_the_clocks_of_every_run() {
    let dir = tempfile::tempdir().expect("scratch");
    std::fs::create_dir(dir.path().join("lib")).expect("a folder");
    let lib_path = dir.path().join("lib/x.wwt");
    let lib = open(&lib_path);
    let runs = [written(&lib, 1, FIRST), written(&lib, 2, SECOND)];
    let id = lib.project().id();
    let track = eventfull_store::describe::track_def_id(&common::track(1, 1, "track.1", "a", EventsDef::INSTANTS));
    let copy = dir.path().join("copy.wwt");
    lib.copy_runs(id, &BTreeSet::from(runs), &copy).expect("copies the runs");
    lib.close().expect("closes");

    let path = dir.path().join("p.wwt");
    let store = open(&path);
    // the project's own run has the key too
    let own = written(&store, 3, SECOND);
    store.refer(id, "lib/x.wwt", false).expect("refers");
    for run in runs {
        store.put_from(id, run, &[track], None, Aborted::Refuse).expect("shown");
    }
    store.self_contain().expect("copies the library");
    store.close().expect("closes");
    std::fs::remove_dir_all(dir.path().join("lib")).expect("the original is gone");
    let store = open(&path);
    assert_says(&store, own, SECOND, "the project's own run");
    let moved = dir.path().join("away.wwt");
    store.transfer(&moved).expect("transfers");
    assert_both(store, &path, runs, "read from the copy beside the project");
    let store = open(&moved);
    assert_says(&store, own, SECOND, "the project's own run, moved");
    assert_both(store, &moved, runs, "moved");

    let store = open(&dir.path().join("q.wwt"));
    store.refer(id, "copy.wwt", false).expect("refers to the copy of the runs");
    for run in runs {
        store.put_from(id, run, &[track], None, Aborted::Refuse).expect("shown");
    }
    assert_both(store, &dir.path().join("q.wwt"), runs, "a copy of chosen runs");
}

/// The tick of `to` at tick 100 of `from`, when the graph joins them.
fn told(graph: &ClockGraph, from: ClockKey, to: ClockKey) -> Option<i64> {
    let at = graph.convert(At::new(from, Tick(100)), to, Rounding::Floor).ok()?;
    Some(at.mapped.at.tick.0)
}

/// A run begun with the device's clock at the rate `says` gives as number 1, and another device's as number 2.
fn with_other_device(store: &Store, seed: u64, says: Says) -> StoreWriter {
    let mut w = begin(store, seed);
    w.add_clock(&device(says.0)).expect("clock");
    w.add_clock(&common::clock(OTHER, "another device")).expect("clock");
    w
}

/// Three closed runs with both devices: the second and the third agree on the device's rate, and the third maps it.
fn three_with_other_device(store: &Store) -> [RunId; 3] {
    [(1, FIRST), (2, SECOND), (3, SECOND)].map(|(seed, says)| {
        let mut w = with_other_device(store, seed, says);
        if seed == 3 {
            // it agrees with the second run, and maps the device
            w.add_map(&map(DEVICE, OTHER, 40)).expect("a map");
        }
        fill(&mut w);
        close(w)
    })
}

/// A closed run that counts the slow device and maps it to the host by a map track.
fn with_map_track(store: &Store) -> RunId {
    let mut four = with_other_device(store, 4, SECOND);
    four.add_clock(&common::clock(HOST, "host")).expect("clock");
    let mut items = four.add_map_track(&device(SECOND.0), HOST, false).expect("a map track");
    items.push(&segment(7_000)).expect("an item");
    drop(items);
    close(four)
}

/// A comment on the device `slow`, which the run `second` counts, and a pin on a range of it: refused to the run `first`.
#[track_caller]
fn comment_and_pin(store: &Store, [first, second]: [RunId; 2], slow: ClockKey) {
    let actor = Actor { id: ActorId(7), session: 1 };
    let comment = store.call_made_as(actor, |_, id| {
        let anchor = AnchorOwned {
            clock: slow,
            place: Place::At(Tick(10)),
            on: OnOwned::Time,
            run: None,
        };
        Ok::<_, Infallible>(CallOwned::PutItem(UserItemOwned {
            id,
            anchors: vec![anchor],
            parent: None,
            payload: TypedItemOwned { ty: eventfull_core::type_ref_owned("Marker"), value: Vec::new() },
            based_on: None,
            attachments: Vec::new(),
        }))
    });
    let comment = comment.expect("a comment");
    let state = store.project().state();
    let item = state.items.get(&comment).expect("the comment");
    assert_eq!(item.anchors[0].clock_ref(), ClockRef { key: DEVICE, run: Some(second) }, "saved by key and run");
    assert_eq!(
        store.clock_names().shown_item(UserItemOwned::clone(item)).anchors[0].clock,
        slow,
        "shown on the slow device"
    );
    drop(state);
    let track = eventfull_store::describe::track_def_id(&common::track(1, 1, "track.1", "a", EventsDef::INSTANTS));
    let range = |clock| ClockSpan { clock, span: TickSpan::new(Tick(0), Tick(50)).expect("ordered") };
    let pin = |run, clock| store.call(CallOwned::Pin(Pin { track, run, range: Some(range(clock)) }));
    pin(second, slow).expect("the run's own clock, by its name");
    let refused = pin(first, slow).expect_err("the first run has another clock of that key");
    assert!(matches!(refused, StoreError::Refused(Refused::NoClock { .. })), "{refused:?}");
}

/// Two runs define one key at two rates: each map, map track, manual segment, pin and comment joins the clock meant.
#[test]
fn a_key_with_two_rates_is_two_clocks() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("p.wwt");
    let store = open(&path);
    let [first, second, third] = three_with_other_device(&store);
    store.set_current(third).expect("the graph takes the maps of the runs shown");

    let graph = store.clock_graph().expect("the graph");
    let names = graph.names();
    let slow = names.name(second, DEVICE);
    assert_eq!(names.name(first, DEVICE), DEVICE, "the run that began first keeps the key");
    assert_ne!(slow, DEVICE);
    assert_eq!(names.name(third, DEVICE), slow, "runs that agree share a clock");
    assert_eq!(names.conflicts().len(), 1, "one key is told");
    let runs: Vec<_> = names.conflicts()[0].clocks.iter().map(|c| (c.name, c.runs.clone())).collect();
    assert_eq!(runs, [(DEVICE, vec![first]), (slow, vec![second, third])]);
    assert_eq!((told(&graph, slow, OTHER), told(&graph, DEVICE, OTHER)), (Some(140), None), "the third run's map");
    assert!(!graph.has_path(DEVICE, slow), "the key does not line them up");

    // a map track of a run that counts the slow device
    let fourth = with_map_track(&store);
    store.set_current(fourth).expect("shown");
    let graph = store.clock_graph().expect("the graph");
    assert_eq!((told(&graph, slow, HOST), told(&graph, DEVICE, HOST)), (Some(7_100), None), "the map track");

    // the person joins the first device: the key alone, then lines up the other by its name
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
    put(DEVICE, slow, 300).expect("the person's segment");
    let graph = store.clock_graph().expect("the graph");
    assert_eq!(told(&graph, DEVICE, slow), Some(400), "lined up by hand");
    let by_hand: Vec<_> = store.project().state().manual_pairs().collect();
    let saved = |run| ClockRef { key: DEVICE, run: Some(run) };
    assert_eq!(by_hand, [(saved(first), saved(second))], "saved by key and run, never by the name in memory");

    comment_and_pin(&store, [first, second], slow);
    store.close().expect("closes");

    let store = open(&path);
    let graph = store.clock_graph().expect("the graph");
    assert_eq!(graph.names().name(second, DEVICE), slow, "the same names in the next open");
    assert_eq!(
        (told(&graph, DEVICE, slow), told(&graph, slow, HOST), told(&graph, slow, OTHER)),
        (Some(400), Some(7_100), Some(140)),
        "opened again"
    );
}

/// Two runs of an older build in the project at `path`, which a build of now made: one clock without an owner, that
/// `runs` have a track each on, defined again at another rate before the second.
fn shared_by(path: &Path, runs: [RunId; 2]) {
    let project = eventfull_store::ProjectFile::open(path, own_id().project).expect("the project opens");
    let id = project.id();
    project.close().expect("closes");
    let options = ww_tape::ChainOptions {
        tapes: ww_tape::PieceTapes::One,
        ..ww_tape::ChainOptions::default()
    };
    let tapes = ww_tape_fs::FilePieces::file(path);
    let (mux, _) =
        ww_tape_mux::TapeMux::resume(tapes, id.to_tape(), 0, options, ww_tape_mux::MuxOptions::default()).expect("the writer resumes");
    let root = ww_tape::api_root_id("run_clocks");
    for (run, exponent) in runs.into_iter().zip([FIRST.0, SECOND.0]) {
        let clock = mux.define_clock(ClockSpec {
            key: ww_tape::ClockKey::new(DEVICE.0),
            rate: Magnitude::pow10(exponent).into(),
            resolution: Magnitude::pow10(-exponent).into(),
            origin: ww_tape::ClockOrigin::Boot,
            label: "device",
            owner: [0; 32],
        });
        let track = mux.define_track(TrackSpec {
            key: ww_tape::track_key(root, &[ww_tape::Segment::Name("shared")]),
            clock: clock.expect("the shared clock"),
            dimensions: RefVec::Slice { slice: &[] },
            items: Items::ShrinkWrap(eventfull_core::type_ref("Marker")),
            label: "shared",
            repeat: TrackRepeat::Stream,
            kind: TrackKind::Events(ww_tape::EventsDef::INSTANTS),
            relations: RefVec::Slice { slice: &[] },
            owner: run.to_tape().0,
            defined_twice: false,
        });
        mux.put_definitions(&[track.expect("a track of the run")]).expect("its definitions");
    }
    mux.close().expect("closes");
}

/// In such a file the later definition reads for both runs: the check names the run it may have hit.
#[test]
fn the_check_names_a_run_whose_shared_clock_was_defined_again() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("p.wwt");
    open(&path).close().expect("closes");
    let run = |n: u8| RunId { record: [n; 16], nonce: 0 };
    shared_by(&path, [run(1), run(2)]);
    let check = eventfull_store::check::check(&path, &own_id()).expect("checks");
    assert_eq!(check.clocks_redefined, [run(1)]);
    assert_eq!(check.verdict(), eventfull_store::check::Verdict::Whole, "nothing of the file is lost");
}

#[test]
fn the_check_names_no_run_of_this_build() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("p.wwt");
    let store = open(&path);
    written(&store, 1, FIRST);
    written(&store, 2, SECOND);
    store.close().expect("closes");
    let check = eventfull_store::check::check(&path, &own_id()).expect("checks");
    assert_eq!(check.clocks_redefined, []);
}

/// A file from outside puts tracks of new runs on a clock without an owner: no run takes it for its own.
#[test]
fn a_run_of_this_build_takes_no_shared_clock() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("p.wwt");
    let store = open(&path);
    let runs = [written(&store, 1, FIRST), written(&store, 2, SECOND)];
    store.close().expect("closes");
    shared_by(&path, runs);
    let store = open(&path);
    for (run, says) in runs.into_iter().zip([FIRST, SECOND]) {
        let d = store.described(run).expect("the definitions");
        let rates: Vec<Rate> = d.clocks.values().filter(|c| c.key() == DEVICE).filter_map(Clock::rate).collect();
        assert_eq!(rates, [device(says.0).rate().expect("a rate")], "its own clock alone");
        let shared = d.tracks.values().find(|t| t.label == "shared").expect("the track is told");
        assert!(!d.clocks.contains_key(&shared.clock.get()), "it is on no clock of the run");
    }
}

/// Whether a run takes a clock without an owner goes by the wire its describe states.
#[test]
fn only_a_run_of_an_older_build_reads_a_shared_clock() {
    let run = RunId { record: [1; 16], nonce: 0 };
    let read = |wire: WireVersion, describe_first: bool| {
        let describe = RunDescribeOwned {
            id: run,
            record: common::run_record(1),
            notes: Vec::new(),
            manifest: Vec::new(),
            ends: Vec::new(),
        };
        let item = TypedItemOwned {
            ty: ww_tape::TypeRefOwned {
                wire: Some(wire),
                ..eventfull_core::type_ref_owned("RunDescribe")
            },
            value: describe.to_ww_bytes_owned().expect("encodes"),
        };
        let mut all = [DescribeOwned::Item(item), DescribeOwned::Clock(clock_to_tape(1, &device(9)))];
        if !describe_first {
            all.reverse();
        }
        let mut d = Described::of(TrackOwner::Of(run.to_tape()));
        for definition in all {
            d.take(&definition.to_ww_bytes_owned().expect("encodes")).expect("taken");
        }
        assert_eq!(d.refused(), None);
        d.clocks.len()
    };
    for describe_first in [true, false] {
        assert_eq!(read(WIRE_WITHOUT_BLOBS, describe_first), 1, "an older build shared it");
        assert_eq!(read(WIRE_OF_OWNED_CLOCKS, describe_first), 0, "a run of now has clocks of its own");
    }
}

/// `tests/fixtures/w4_8_backfill`, whose run is on a clock without an owner: a run added to the file changes nothing of
/// it, and the run taken again goes on with a clock of its own, its earlier track where it was.
#[test]
fn an_old_run_taken_again_in_an_old_file_keeps_its_earlier_clock() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = common::project_path(dir.path());
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/w4_8_backfill/p.wwt");
    std::fs::copy(fixture, &path).expect("the fixture");
    let open = || Store::open(&path, StoreOptions::deterministic()).expect("opens");
    let store = open();
    let old = eventfull_store::run_id(&crate::covers_parts::fixture_record(), 0).expect("an id");
    let host = |store: &Store| {
        let d = store.described(old).expect("the definitions");
        let clocks = d.clocks.values().filter(|c| c.key() == HOST);
        let mut rates: Vec<Rate> = clocks.filter_map(Clock::rate).collect();
        // the shared one and its own are alike
        rates.dedup();
        let on = |label: &str| d.tracks.values().find(|t| t.label == label).map(|t| t.clock.get());
        (rates, on("rx"), on("track.2"))
    };
    let (rates, earlier, none) = host(&store);
    assert_eq!((rates.len(), none), (1, None));
    assert!(earlier.is_some(), "the track the file has");

    let had = store.described(old).expect("the definitions").clocks.values().find(|c| c.key() == HOST).cloned();
    let had = had.expect("the host's clock");
    let mut other = begin(&store, 2);
    let slow = Clock::with_tick_resolution(HOST, ClockOrigin::Boot, device(3).rate().expect("a rate"), "host".into()).expect("a clock");
    other.add_clock(&slow).expect("its own clock");
    add_track(&mut other, 1, 1);
    close(other);
    assert_eq!(host(&store), (rates.clone(), earlier, None), "a run of now changes nothing of it");

    let mut again = store.reopen(old, options(2, 0)).expect("reopens");
    let clock = again.clock_number(&had).expect("the clock it had");
    add_track(&mut again, 2, clock);
    close(again);
    store.close().expect("closes");
    let store = open();
    let (now, on, later) = host(&store);
    assert_eq!((now, on), (rates, earlier), "the earlier track is on the clock it was on");
    let later = later.expect("the track added");
    assert_ne!(Some(later), earlier, "the later one is on a clock of the run's own");
    let read = store
        .timeline()
        .expect("timeline")
        .track(track_id())
        .expect("the track")
        .items(None)
        .expect("reads");
    assert_eq!((read.holes.len(), read.items.len()), (0, 10), "the items of the old build");
}

/// What the clocks and the map of each run take of a file with a hundred short runs: the definitions, each in a record of
/// its own, as large as they can be.
#[test]
fn the_clocks_of_a_hundred_short_runs_are_a_small_part_of_the_file() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("p.wwt");
    let store = open(&path);
    for seed in 0..100u8 {
        let mut w = begin(&store, u64::from(seed));
        define(&mut w, FIRST);
        fill(&mut w);
        let def = common::track(3, 1, "log", "a", EventsDef::INSTANTS);
        let mut items = w.add_events_track(&def).expect("a track");
        for i in 0..200u8 {
            // bytes that hardly compress, as a program's short log
            let payload: Vec<u8> = (0..32u8)
                .map(|b| b.wrapping_mul(i ^ 0x5b).wrapping_add(seed).rotate_left(u32::from(i % 7)))
                .collect();
            items.push(Tick(i64::from(i) * 1_000), Tick(i64::from(i) * 1_000), 0, &payload).expect("an item");
        }
        drop(items);
        close(w);
    }
    store.close().expect("closes");
    let owned = |c: &Clock| ww_tape::ClockDefOwned { owner: [1; 32], ..clock_to_tape(1, c) };
    let of = |d: DescribeOwned| d.to_ww_bytes_owned().expect("encodes").len() + 16;
    let run_map = ww_tape::ClockMapOwned {
        from: ww_tape::ClockNum::new(1),
        to: ww_tape::ClockNum::new(2),
        segments: vec![ww_tape::MapSegment::new(0, None, FIRST.1, Ratio64::ONE, 0).expect("a segment")],
    };
    let clocks = of(DescribeOwned::Clock(owned(&device(9)))) + of(DescribeOwned::Clock(owned(&common::clock(HOST, "host"))));
    let each = u64::try_from(clocks + of(DescribeOwned::Map(run_map))).expect("small");
    let file = std::fs::metadata(&path).expect("the file").len();
    assert!(100 * each * 20 <= file, "100 runs of {each} bytes of clocks each are more than 5 % of {file} bytes");
}

/// An older build would read all runs by one clock per key: it refuses the file by the wire that every piece states.
#[test]
fn an_older_build_refuses_a_file_whose_runs_own_their_clocks() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("p.wwt");
    let store = open(&path);
    written(&store, 1, FIRST);
    store.cut().expect("cuts");
    written(&store, 2, SECOND);
    store.close().expect("closes");
    let bytes = std::fs::read(&path).expect("the file");
    for (i, piece) in crate::format::pieces(&bytes).iter().enumerate() {
        let wire = crate::format::wire_of(piece);
        assert!(!eventfull_core::reads_wire(WIRE_WITHOUT_BLOBS, wire), "piece {i} states {wire:?}");
    }
}

/// A map given to a run taken again, without another track, is in the file once the run is closed: a reader of the closed
/// run is not to wait for the project's next piece to learn it.
#[test]
fn a_map_added_to_a_run_taken_again_is_read_once_it_is_closed() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = open(&dir.path().join("p.wwt"));
    let mut w = begin(&store, 1);
    assert_eq!(w.add_clock(&device(FIRST.0)).expect("the device's clock"), 1);
    add_track(&mut w, 1, 1);
    let run = close(w);
    let mut again = store.reopen(run, options(1, 0)).expect("reopens");
    again.add_clock(&common::clock(HOST, "host")).expect("a clock");
    again.add_map(&map(DEVICE, HOST, 5)).expect("a map of its clock");
    close(again);
    let said = |when: &str| {
        let d = store.described(run).expect("the definitions");
        assert_eq!((d.clocks.len(), d.maps.len()), (2, 1), "{when}");
        assert_eq!(store.clock_names().name(run, HOST), HOST, "{when}");
    };
    said("closed");
    store.compact().expect("compacts");
    said("compacted");
    store.project().cut().expect("a new piece");
    said("in a new piece");
}

/// A name that no clock has any more is refused in a call, by its own error: what a view kept too long is never saved as
/// the key of a clock.
#[test]
fn a_name_that_no_clock_has_is_refused() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = open(&dir.path().join("p.wwt"));
    let [first, second] = [written(&store, 1, FIRST), written(&store, 2, SECOND)];
    let slow = store.clock_names().name(second, DEVICE);
    // no other name is made of its number
    let gone = ClockKey(slow.0 ^ 1);
    let put = |from| PutMapSegment {
        from,
        to: HOST,
        segment: segment(1),
        one_way: false,
        from_run: None,
        to_run: None,
    };
    let refused = store.call(CallOwned::PutMapSegment(put(gone))).expect_err("no clock");
    assert!(
        matches!(refused, StoreError::Refused(Refused::NoClock { clock }) if clock.key == gone),
        "{refused:?}"
    );
    store.call(CallOwned::PutMapSegment(put(slow))).expect("the clock by its name");
    // the clock of an app that no run defines
    let apps = ClockKey(0x77);
    store.call(CallOwned::PutMapSegment(put(apps))).expect("the app's own");
    let saved: BTreeSet<ClockRef> = store.project().state().manual_pairs().map(|(from, _)| from).collect();
    assert_eq!(saved, BTreeSet::from([ClockRef { key: DEVICE, run: Some(second) }, apps.into()]));
    assert_eq!(store.clock_names().saved(HOST), ClockRef { key: HOST, run: Some(first) });
}
