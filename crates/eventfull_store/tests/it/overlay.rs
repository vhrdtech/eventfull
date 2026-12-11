//! An overlay (CORE-159): a project that rests on a base project, read only, and holds only what its own runs write.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eventfull_core::{ClockSpan, EventsDef, RunId, RunRecordOwned};
use eventfull_store::{
    Aborted, CloseAs, Covered, Follow, Owner, ProjectOptions, ReferenceError, Refused, Store, StoreError, StoreOptions, Timeline,
    TrackState,
};
use eventfull_time::{Tick, TickSpan};

use crate::common::{self, HOST};
use crate::live::{options, track_id};

pub(crate) fn span(a: i64, b: i64) -> TickSpan {
    TickSpan::new(Tick(a), Tick(b)).expect("ordered")
}

pub(crate) fn on_host(a: i64, b: i64) -> ClockSpan {
    ClockSpan { clock: HOST, span: span(a, b) }
}

pub(crate) const fn present(run: RunId) -> Owner {
    Owner { run, state: TrackState::Present }
}

/// A closed run of seed `seed` with one track `rx` on the host clock holding an instant at each of `starts`.
pub(crate) fn write(store: &Store, seed: u64, starts: &[i64]) -> RunId {
    let record = RunRecordOwned { covers: None, ..common::run_record(seed) };
    let mut w = common::W::new(store.begin_run(&record, options(4, 0)).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&common::track(1, 1, "rx", "a", EventsDef::INSTANTS)).expect("track");
    for s in starts {
        w.push(1, Tick(*s), Tick(*s), 0, record.producer.git_sha.as_bytes()).expect("item");
    }
    let id = w.id();
    w.close(CloseAs::Closed).expect("close");
    id
}

pub(crate) fn starts_and_runs(t: &Timeline) -> Vec<(i64, RunId)> {
    let items = t.track(track_id()).expect("track").items(None).expect("items");
    assert_eq!(items.holes, [], "nothing missing");
    items.items.iter().map(|i| (i.start, i.run())).collect()
}

/// Every file under `root`, with its bytes.
pub(crate) fn files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut todo = vec![root.to_path_buf()];
    while let Some(dir) = todo.pop() {
        for e in std::fs::read_dir(&dir).expect("read the folder") {
            let path = e.expect("an entry").path();
            if path.is_dir() {
                todo.push(path);
            } else {
                out.insert(path.clone(), std::fs::read(&path).expect("read the file"));
            }
        }
    }
    out
}

/// A base project at `root` with run `old` shown over every tick, items at 0..20; the base closed.
fn base_at(root: &Path) -> RunId {
    base_with(root, StoreOptions::deterministic())
}

fn base_with(root: &Path, options: StoreOptions) -> RunId {
    let store = Store::open(&common::project_path(root), options).expect("open the base");
    let old = write(&store, 1, &(0..20).collect::<Vec<_>>());
    store.put(old, &[track_id()], None, Aborted::Refuse).expect("put");
    store.close().expect("close the base");
    old
}

pub(crate) fn base_read(root: &Path) -> Arc<Store> {
    let path = common::project_path(root);
    Arc::new(Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh).expect("open the base to read"))
}

fn missing(e: StoreError) -> eventfull_core::ProjectId {
    match e {
        StoreError::Reference(ReferenceError::Missing { project, .. }) => project,
        other => panic!("not a missing reference: {other}"),
    }
}

fn refused(e: StoreError) -> Refused {
    match e {
        StoreError::Refused(r) => r,
        other => panic!("not a refusal: {other}"),
    }
}

#[test]
fn an_overlay_shows_the_base_and_writes_nothing_of_it() {
    let (base, over) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
    let old = base_at(base.path());
    let before = files(base.path());
    let store = Store::open_on(&common::project_path(over.path()), StoreOptions::deterministic(), base_read(base.path())).expect("create");
    let base_id = store.project().base().expect("a base");
    assert_eq!(store.project().data_in(old), Some(base_id), "the base's run is read from the base");
    assert!(store.referenced(base_id).is_some(), "the base can be viewed alone");
    let t = store.timeline().expect("timeline");
    assert_eq!(
        starts_and_runs(&t),
        (0..20).map(|s| (s, old)).collect::<Vec<_>>(),
        "the base's items, from its files"
    );
    drop(t);
    assert_eq!(store.run_record(old).expect("the base's run record reads").producer, common::run_record(1).producer);
    store.close().expect("close");
    assert_eq!(files(base.path()), before, "the base's files are as they were");
    let own = files(over.path());
    assert!(own.keys().all(|p| p.starts_with(over.path())), "the overlay's files are its own");
}

#[test]
fn a_rerun_hides_the_base_over_its_whole_span_also_where_it_writes_nothing() {
    let (base, over) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
    let old = base_at(base.path());
    let before = files(base.path());
    let path = common::project_path(over.path());
    let store = Store::open_on(&path, StoreOptions::deterministic(), base_read(base.path())).expect("create");
    // a rerun the new settings make empty over 5..15: what the base had there must vanish, as a rerun in the base would
    let empty = write(&store, 2, &[]);
    store.put(empty, &[track_id()], Some(on_host(5, 15)), Aborted::Refuse).expect("put over 5..15");
    let t = store.timeline().expect("timeline");
    let mut want: Vec<(i64, RunId)> = (0..5).map(|s| (s, old)).collect();
    want.extend((15..20).map(|s| (s, old)));
    assert_eq!(starts_and_runs(&t), want, "nothing of the base shows over the rerun's span");
    assert_eq!(
        t.coverage(track_id(), span(0, 20)).expect("coverage"),
        [
            Covered { span: span(0, 5), owner: Some(present(old)) },
            Covered { span: span(5, 15), owner: Some(present(empty)) },
            Covered { span: span(15, 20), owner: Some(present(old)) },
        ],
        "the rerun owns its span"
    );
    drop(t);
    store.close().expect("close");

    // the same in the base itself, for the same reads
    let same = tempfile::tempdir().expect("scratch");
    let inside = base_at(same.path());
    let plain = Store::open(&common::project_path(same.path()), StoreOptions::deterministic()).expect("open");
    let empty_inside = write(&plain, 2, &[]);
    plain.put(empty_inside, &[track_id()], Some(on_host(5, 15)), Aborted::Refuse).expect("put");
    let starts: Vec<i64> = starts_and_runs(&plain.timeline().expect("timeline")).into_iter().map(|(s, _)| s).collect();
    assert_eq!(starts, want.iter().map(|(s, _)| *s).collect::<Vec<_>>(), "as a rerun inside the base");
    assert_eq!(inside, old, "the same base run");
    plain.close().expect("close");

    // opened again on the base: the overlay's own entries on top, the base untouched
    let again = Store::open_on(&path, StoreOptions::deterministic(), base_read(base.path())).expect("open again");
    assert_eq!(starts_and_runs(&again.timeline().expect("timeline")), want, "the same after a reopen");
    again.close().expect("close");
    let reader =
        Store::open_read_on(&path, StoreOptions::deterministic(), Follow::OnRefresh, base_read(base.path())).expect("open to read");
    assert_eq!(starts_and_runs(&reader.timeline().expect("timeline")), want, "the same opened to read");
    drop(reader);
    assert_eq!(files(base.path()), before, "the base's files are as they were");
    let base_now = base_read(base.path());
    let all: Vec<(i64, RunId)> = (0..20).map(|s| (s, old)).collect();
    assert_eq!(starts_and_runs(&base_now.timeline().expect("timeline")), all, "the base shows what it showed");
}

#[test]
fn a_call_about_a_base_run_is_refused_and_undo_takes_back_only_its_own() {
    let (base, over) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
    let old = base_at(base.path());
    let before = files(base.path());
    let store = Store::open_on(&common::project_path(over.path()), StoreOptions::deterministic(), base_read(base.path())).expect("create");
    store
        .put(old, &[track_id()], Some(on_host(0, 5)), Aborted::Refuse)
        .expect_err("a put of the base's run");
    assert!(store.reopen(old, options(4, 0)).is_err(), "a reopen of the base's run");
    assert_eq!(
        refused(store.undo().expect_err("nothing of its own")),
        Refused::NothingToUndo,
        "the base's put is not undone"
    );
    // a compact takes only the overlay's own hidden runs: none here
    assert_eq!(store.compact().expect("a compact").runs, []);
    store.close().expect("close");
    assert_eq!(files(base.path()), before, "the base's files are as they were");
}

#[test]
fn an_overlay_opens_only_on_the_base_it_names() {
    let (base, other, over) = (
        tempfile::tempdir().expect("scratch"),
        tempfile::tempdir().expect("scratch"),
        tempfile::tempdir().expect("scratch"),
    );
    base_at(base.path());
    // deterministic projects share an id: the other base takes one of its own
    base_with(
        other.path(),
        StoreOptions::new(ProjectOptions { deterministic: false, ..ProjectOptions::deterministic() }),
    );
    let path = common::project_path(over.path());
    let b = base_read(base.path());
    let id = b.project().id();
    Store::open_on(&path, StoreOptions::deterministic(), Arc::clone(&b))
        .expect("create")
        .close()
        .expect("close");
    drop(b);
    // the base is not in the overlay's folder: the open looks for it and refuses, naming it
    assert_eq!(missing(Store::open(&path, StoreOptions::deterministic()).expect_err("no base")), id);
    let o = base_read(other.path());
    let other_id = o.project().id();
    assert_eq!(
        refused(Store::open_on(&path, StoreOptions::deterministic(), o).expect_err("another base")),
        Refused::Base { named: Some(id), given: Some(other_id) }
    );
    let plain = common::project_path(other.path());
    assert_eq!(
        refused(Store::open_on(&plain, StoreOptions::deterministic(), base_read(base.path())).expect_err("a plain project")),
        Refused::Base { named: None, given: Some(id) }
    );
    assert_eq!(
        missing(Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh).expect_err("no base")),
        id
    );
}
