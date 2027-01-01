//! The order a run lists its tracks in ([Described::tracks]): that they were added in, whatever file holds each and however
//! far the run is open (CORE-257).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use eventfull_core::{EventsDef, RunId};
use eventfull_store::{
    CloseAs, Described, EventsChain, EventsOptions, Follow, Gathered, LiveClock, LiveLog, ProjectFile, RunOptions, RunReader, RunWriter,
    Store, StoreOptions, default_codec,
};
use eventfull_time::{ClockKey, ClockMap, Tick};
use ww_tape::{Element, ElementDesc, Magnitude, TrackDefOwned};

use crate::common::{self, W};
use crate::gather::{always, never};
use crate::series::{id, voltage};

/// Samples of each series of a run of these tests.
const SAMPLES: i32 = 5_000;

/// A series on the host clock in a stream file of its own.
fn stream(number: u32, label: &str) -> TrackDefOwned {
    let def = voltage();
    TrackDefOwned {
        number: ww_tape::TrackNum::new(number),
        key: ww_tape::track_key(0xabc, &[ww_tape::Segment::Name(label)]),
        label: label.into(),
        ..def
    }
}

/// An events track in the project file.
fn shared(number: u32, label: &str) -> TrackDefOwned {
    common::track(number, 1, label, "s", EventsDef::INSTANTS)
}

/// Adds `def` to the run of `w` and writes it: one whose label begins with S into a stream file of its own, the others into
/// the project file.
fn add(w: &mut RunWriter, def: &TrackDefOwned) {
    if matches!(def.kind, ww_tape::TrackKindOwned::Series(_)) {
        let codec = default_codec(ElementDesc::of(Element::I32));
        let mut series = w.add_series_track(def, Tick(0), Some(codec), crate::common::own_series()).expect("a series");
        series.push_samples(&(0..SAMPLES).collect::<Vec<i32>>()).expect("samples");
    } else {
        let chain = if def.label.starts_with('S') {
            crate::common::own_events()
        } else {
            EventsChain::Shared
        };
        let mut events = w
            .add_events_track_with(def, EventsOptions { chain, ..EventsOptions::default() })
            .expect("an events track");
        events.push(Tick(5), Tick(5), 0, b"item").expect("an item");
    }
}

/// A project in `root` with a run of ten events tracks, whose numbers in the project file are those the next run gives its
/// tracks, then a run of `tracks` in their order. `older` leaves out what only this build says of stream tracks.
fn project_of(root: &Path, tracks: &[TrackDefOwned], older: bool) -> (PathBuf, RunId) {
    let project = common::project_with(root, never());
    let mut first = W::begin_in(&project, &common::run_record(1), RunOptions::deterministic()).expect("begun");
    common::add_clocks(&mut first);
    for number in 1..=10 {
        add(&mut first, &shared(number, &format!("other {number}")));
    }
    first.close(CloseAs::Closed).expect("closed");
    let mut w = W::begin_in(&project, &common::run_record(2), RunOptions::deterministic()).expect("begun");
    if older {
        w.leave_streams_undefined();
    }
    common::add_clocks(&mut w);
    for def in tracks {
        add(&mut w, def);
    }
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    project.close().expect("closed");
    (common::project_path(root), run)
}

/// The labels of the tracks `d` lists, in its order.
fn labels(d: &Described) -> Vec<String> {
    d.tracks.values().map(|def| def.label.clone()).collect()
}

fn read(path: &Path) -> Store {
    Store::open_read(path, StoreOptions::deterministic(), Follow::OnRefresh).expect("a store")
}

fn written(path: &Path) -> Store {
    Store::open(path, StoreOptions { project: never(), ..StoreOptions::deterministic() }).expect("a store")
}

/// What every way to open run `run` of the project at `path` lists: `want`, under the same numbers.
#[track_caller]
fn assert_lists(path: &Path, run: RunId, want: &[&str]) {
    let store = read(path);
    let said = store.described(run).expect("its definitions");
    assert_eq!(labels(&said), want, "open for its definitions");
    store.opened_run(run).expect("opened");
    assert_eq!(store.described(run).expect("described").tracks, said.tracks, "opened further by its stream files");
    let alone = read(path);
    for def in said.tracks.values() {
        alone.stream_chunks(run, id(def)).expect("its chunks");
        let listed = alone.described(run).expect("described");
        assert_eq!(listed.tracks, said.tracks, "opened for {} alone", def.label);
    }
    let whole = read(path);
    whole.opened_run(run).expect("opened");
    assert_eq!(whole.described(run).expect("described").tracks, said.tracks, "opened whole");
    let writes = written(path);
    assert_eq!(writes.described(run).expect("described").tracks, said.tracks, "by a store that writes");
    writes.close().expect("closed");
}

/// Reopens run `run` of the project at `path`, whose writer has the numbers a reader lists, and adds `def` under the next
/// number after the highest listed.
#[track_caller]
fn add_reopened(path: &Path, run: RunId, def: &TrackDefOwned, whole: bool) {
    let store = written(path);
    if whole {
        store.opened_run(run).expect("opened");
    }
    let said = store.described(run).expect("described");
    let mut w = store.reopen(run, RunOptions::deterministic()).expect("reopened");
    for (number, listed) in &said.tracks {
        assert_eq!(w.track_number(id(listed)), Some(*number), "{}", listed.label);
    }
    assert_eq!(labels(&store.described(run).expect("described")), labels(&said), "as it is written on");
    let last = said.tracks.keys().next_back().expect("a track");
    let def = TrackDefOwned { number: ww_tape::TrackNum::new(last + 1), ..def.clone() };
    add(&mut w, &def);
    w.close(CloseAs::Closed).expect("closed");
    store.close().expect("closed");
}

/// Tracks added in another order than that of their kinds, of their names and of their keys.
fn tracks() -> [TrackDefOwned; 5] {
    [
        stream(1, "S adc"),
        shared(2, "can"),
        stream(3, "S stereo"),
        shared(4, "aux"),
        shared(5, "S back"),
    ]
}

const ADDED: [&str; 5] = ["S adc", "can", "S stereo", "aux", "S back"];

crate::common::on_both_layouts! {
fn a_run_lists_its_tracks_in_the_order_they_were_added_in() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, run) = project_of(root.path(), &tracks(), false);
    assert_lists(&path, run, &ADDED);
    assert_eq!(ProjectFile::gather_at(&path, always()).expect("gathered"), Gathered::Done);
    assert_lists(&path, run, &ADDED);
}
}

crate::common::on_both_layouts! {
/// Another process's run lists them so while it is written.
fn a_run_followed_lists_its_tracks_in_the_order_they_were_added_in() {
    let root = tempfile::tempdir().expect("scratch");
    let project = common::project_with(root.path(), never());
    let mut w = W::begin_in(&project, &common::run_record(2), RunOptions::deterministic()).expect("begun");
    common::add_clocks(&mut w);
    for def in &tracks() {
        add(&mut w, def);
    }
    w.seal_all().expect("sealed");
    project.sync().expect("synced");
    let run = w.id();
    let store = read(&common::project_path(root.path()));
    assert_eq!(labels(&store.described(run).expect("described")), ADDED);
    w.close(CloseAs::Closed).expect("closed");
    project.close().expect("closed");
    store.refresh().expect("refreshed");
    assert_eq!(labels(&store.described(run).expect("described")), ADDED);
}
}

crate::common::on_both_layouts! {
/// The number after the highest a run lists is free in its reopened writer, for events and for a series in a stream file,
/// however far the run was open before; a track added so is listed last.
fn a_reopened_run_takes_a_track_under_the_next_number() {
    for whole in [false, true] {
        let root = tempfile::tempdir().expect("scratch");
        let (path, run) = project_of(root.path(), &tracks(), false);
        let mut want = ADDED.to_vec();
        for (def, label) in [
            (shared(1, "late"), "late"),
            (stream(1, "S late"), "S late"),
            (shared(1, "last"), "last"),
        ] {
            add_reopened(&path, run, &def, whole);
            want.push(label);
            assert_lists(&path, run, &want);
        }
    }
}
}

crate::common::on_both_layouts! {
/// A reopened run writes on in the stream files it has: all that a track holds is read under its one number there.
fn a_reopened_run_writes_on_in_its_stream_files() {
    for older in [false, true] {
        let root = tempfile::tempdir().expect("scratch");
        let (path, run) = project_of(root.path(), &tracks(), older);
        for session in 2..4_u64 {
            let store = written(&path);
            let mut w = store.reopen(run, RunOptions::deterministic()).expect("reopened");
            for def in tracks().iter().filter(|def| def.label.starts_with('S')) {
                let number = w.track_number(id(def)).expect("the track");
                let at = Tick(session.cast_signed() * 1_000_000_000);
                let Some(mut series) = w.series(number) else {
                    w.events(number).expect("its handle").push(at, at, 0, b"item").expect("an item");
                    continue;
                };
                series.restart(at, Magnitude::pow10(-3)).expect("restarted");
                series.push_samples(&(0..SAMPLES).collect::<Vec<i32>>()).expect("samples");
            }
            w.close(CloseAs::Closed).expect("closed");
            store.close().expect("closed");
            let reader: RunReader = common::run_reader(root.path(), run);
            for def in tracks().iter().filter(|def| def.label.starts_with('S')) {
                let chain = reader.streams.get(&id(def)).expect("its stream file");
                assert!(chain.damage().is_empty(), "{:?}", chain.damage());
                let items: u64 = chain.chunks(id(def)).expect("chunks").iter().map(|c| c.count).sum();
                let of_a_session = if matches!(def.kind, ww_tape::TrackKindOwned::Series(_)) {
                    SAMPLES.unsigned_abs()
                } else {
                    1
                };
                assert_eq!(items, session * u64::from(of_a_session), "{}", def.label);
                let numbers: Vec<u32> = chain.described().tracks.keys().copied().collect();
                assert_eq!(numbers, [def.number.get()], "{} has one number in its file", def.label);
            }
        }
    }
}
}

crate::common::on_both_layouts! {
/// A file that does not say when a stream track was added lists those after the others, in the order of their numbers in
/// their files: the same however far the run is open, after a gather, and with a track added since at the end.
fn a_run_of_an_older_build_lists_its_stream_tracks_last() {
    let last = ["can", "aux", "S adc", "S stereo", "S back"];
    for gathers in [false, true] {
        let root = tempfile::tempdir().expect("scratch");
        let (path, run) = project_of(root.path(), &tracks(), true);
        assert_lists(&path, run, &last);
        if gathers {
            assert_eq!(ProjectFile::gather_at(&path, always()).expect("gathered"), Gathered::Done);
            assert_lists(&path, run, &last);
        }
        add_reopened(&path, run, &shared(1, "late"), !gathers);
        assert_lists(&path, run, &["can", "aux", "S adc", "S stereo", "S back", "late"]);
    }
}
}

crate::common::on_both_layouts! {
/// A stream file's number for its track may be that of another track in the project file: the run is taken again all the
/// same, and what is written then goes to the right one.
fn a_run_whose_stream_files_number_tracks_as_the_project_file_does_reopens() {
    let root = tempfile::tempdir().expect("scratch");
    let project = common::project_with(root.path(), never());
    let mut w = W::begin_in(&project, &common::run_record(2), RunOptions::deterministic()).expect("begun");
    common::add_clocks(&mut w);
    let can = shared(100, "can");
    add(&mut w, &can);
    // the project file has fewer tracks than this, one of them "can"
    let streams: Vec<TrackDefOwned> = (1..=20).map(|number| stream(number, &format!("S {number}"))).collect();
    for def in &streams {
        add(&mut w, def);
    }
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    project.close().expect("closed");
    let store = written(&common::project_path(root.path()));
    let mut w = store.reopen(run, RunOptions::deterministic()).expect("reopened");
    let number = w.track_number(id(&can)).expect("the track");
    w.events(number).expect("its handle").push(Tick(6), Tick(6), 0, b"item").expect("an item");
    w.close(CloseAs::Closed).expect("closed");
    store.close().expect("closed");
    let reader = common::run_reader(root.path(), run);
    let count = |def: &TrackDefOwned| reader.chain_of(id(def)).chunks(id(def)).expect("chunks").iter().map(|c| c.count).sum::<u64>();
    assert_eq!(count(&can), 2);
    assert!(streams.iter().all(|def| count(def) == u64::from(SAMPLES.unsigned_abs())));
}
}

crate::common::on_both_layouts! {
/// A stream track on a clock that is linked to the others only after the track was added keeps its place too.
fn a_track_on_a_clock_linked_later_is_listed_where_it_was_added() {
    const LATE: ClockKey = ClockKey(0x1a7e);
    let root = tempfile::tempdir().expect("scratch");
    let project = common::project_with(root.path(), never());
    let mut w = W::begin_in(&project, &common::run_record(2), RunOptions::deterministic()).expect("begun");
    common::add_clocks(&mut w);
    let clock = w.add_clock(&common::clock(LATE, "late")).expect("a clock");
    let late = TrackDefOwned { clock: ww_tape::ClockNum::new(clock), ..stream(2, "S late") };
    for def in [shared(1, "can"), late, shared(3, "aux"), stream(4, "S adc")] {
        add(&mut w, &def);
    }
    w.add_map(&ClockMap::offset(LATE, common::HOST, Tick(0), Tick(0))).expect("its link");
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    project.close().expect("closed");
    assert_lists(&common::project_path(root.path()), run, &["can", "S late", "aux", "S adc"]);
}
}

/// The items of each stream track of run `run` that a reader of the project shows, by label.
fn shown(store: &Store, run: RunId, tracks: &[TrackDefOwned]) -> Vec<(String, u64)> {
    let snap = store.snapshot().expect("snapshot");
    let r = snap.runs.get(&run).expect("the run is written");
    let sealed = |def: &TrackDefOwned| r.tracks.get(&id(def)).map_or(0, |t| t.sealed.iter().map(|c| c.count).sum());
    tracks.iter().map(|def| (def.label.clone(), sealed(def))).collect()
}

crate::common::on_both_layouts! {
/// A run whose writer stopped is taken again and written on. Its tracks in stream files have the numbers their files give
/// them, far from those of the project file. A reader opened before the stop, one opened after it and one opened after each
/// seal show all that is sealed, and so does a reader of the run once it is closed. The run is logged live: each stream file
/// defines the live log's track beside its own.
fn a_run_taken_again_after_a_stop_is_followed_in_its_stream_files() {
    let tracks = [
        shared(1, "can"),
        shared(101, "S video"),
        shared(102, "keys"),
        shared(103, "S audio"),
    ];
    let streams = [tracks[1].clone(), tracks[3].clone()];
    let streams = &streams[..];
    let live_log = LiveLog { clock: LiveClock::Manual(Arc::default()), ..LiveLog::default() };
    let options = RunOptions { live_log: Some(live_log), ..RunOptions::deterministic() };
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let project = common::project_with(root.path(), never());
    let mut w = W::begin_in(&project, &common::run_record(2), options.clone()).expect("begun");
    common::add_clocks(&mut w);
    for def in &tracks {
        add(&mut w, def);
    }
    w.seal_all().expect("sealed");
    project.sync().expect("synced");
    let run = w.id();
    let before = read(&path);
    let want = |sessions: u64| vec![("S video".to_owned(), sessions), ("S audio".to_owned(), sessions)];
    assert_eq!(shown(&before, run, streams), want(1), "before the stop");
    drop(w);
    drop(project);

    let store = written(&path);
    let mut w = store.reopen(run, options).expect("reopened");
    let after = read(&path);
    for session in 2..5_u64 {
        for def in streams {
            let number = w.track_number(id(def)).expect("the track");
            let at = Tick(session.cast_signed() * 1_000_000_000);
            let mut events = w.events(number).expect("its handle");
            events.push(at, at, 0, b"item").expect("an item");
            events.seal().expect("sealed");
        }
        store.project().sync().expect("synced");
        assert_eq!(shown(&store, run, streams), want(session), "in the writer's process");
        assert_eq!(shown(&read(&path), run, streams), want(session), "opened now, session {session}");
        for (reader, when) in [(&after, "after"), (&before, "before")] {
            reader.refresh().expect("refreshed");
            assert_eq!(shown(reader, run, streams), want(session), "opened {when} the stop, session {session}");
        }
    }
    w.close(CloseAs::Closed).expect("closed");
    store.close().expect("closed");
    let reader: RunReader = common::run_reader(root.path(), run);
    for (def, (label, items)) in streams.iter().zip(want(4)) {
        let chain = reader.streams.get(&id(def)).expect("its stream file");
        assert_eq!(chain.chunks(id(def)).expect("chunks").iter().map(|c| c.count).sum::<u64>(), items, "{label} closed");
    }
}
}
