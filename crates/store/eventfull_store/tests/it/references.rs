//! Run references: a project shows runs of other projects, found at open and read from their files, at any depth.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use eventfull_core::{ProjectId, Refusal, RunId};
use eventfull_store::{
    Aborted, Follow, Held, MissingReferences, ProjectFile, ProjectOptions, ReferenceError, Store, StoreError, StoreOptions,
};

use crate::live::track_id;
use crate::overlay::{files, on_host, starts_and_runs, write};

/// Options that give each project an id of its own.
pub(crate) fn own_id() -> StoreOptions {
    StoreOptions::new(ProjectOptions { deterministic: false, ..ProjectOptions::deterministic() })
}

/// A project at `path` with one run of seed `seed`, items at `starts`, put over every tick; closed.
pub(crate) fn project_with(path: &Path, seed: u64, starts: &[i64]) -> (ProjectId, RunId) {
    let store = Store::open(path, own_id()).expect("create");
    let run = write(&store, seed, starts);
    store.put(run, &[track_id()], None, Aborted::Refuse).expect("put");
    let id = store.project().id();
    store.close().expect("close");
    (id, run)
}

pub(crate) fn reference_error(e: StoreError) -> ReferenceError {
    match e {
        StoreError::Reference(r) => r,
        other => panic!("not a reference error: {other}"),
    }
}

pub(crate) fn source_path(store: &Store, run: RunId) -> PathBuf {
    store.source(run).expect("the run's source").path().expect("a file").to_path_buf()
}

#[test]
fn a_stack_of_four_shows_every_layer_and_each_project_alone() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = |name: &str| dir.path().join(format!("{name}.wwt"));
    let a = Store::open(&path("a"), StoreOptions::deterministic()).expect("create a");
    let mut runs = vec![write(&a, 1, &(0..40).collect::<Vec<_>>())];
    a.put(runs[0], &[track_id()], None, Aborted::Refuse).expect("put");
    a.close().expect("close a");
    for (name, below, lo, seed) in [("b", "a", 10, 2), ("c", "b", 20, 3), ("d", "c", 30, 4)] {
        let below = Arc::new(Store::open_read(&path(below), StoreOptions::deterministic(), Follow::OnRefresh).expect("the layer below"));
        let store = Store::open_on(&path(name), StoreOptions::deterministic(), below).expect("create on the layer below");
        let run = write(&store, seed, &(lo..lo + 10).collect::<Vec<_>>());
        store.put(run, &[track_id()], Some(on_host(lo, lo + 10)), Aborted::Refuse).expect("put");
        store.close().expect("close");
        runs.push(run);
    }
    let ids: Vec<ProjectId> = ["a", "b", "c", "d"].iter().map(|n| ProjectFile::read_id(&path(n)).expect("an id")).collect();
    let want: Vec<(i64, RunId)> = (0..40).map(|t| (t, runs[(t / 10) as usize])).collect();

    // the top opened alone finds every project beneath it in its folder
    let d = Store::open(&path("d"), StoreOptions::deterministic()).expect("open the top");
    assert_eq!(starts_and_runs(&d.timeline().expect("timeline")), want, "each layer owns the span it was put over");
    let refs: Vec<(ProjectId, ProjectId, usize, bool)> = d.references().iter().map(|r| (r.project, r.by, r.depth, r.whole)).collect();
    assert_eq!(
        refs,
        [(ids[2], ids[3], 1, true), (ids[1], ids[2], 2, true), (ids[0], ids[1], 3, true)],
        "every project beneath, by depth"
    );
    assert!(d.references().iter().all(|r| r.found.is_some()), "every one found");
    let stack: Vec<(RunId, ProjectId)> = d.stack(track_id()).iter().map(|l| (l.run, l.source.data_in)).collect();
    assert_eq!(
        stack,
        runs.iter().copied().zip(ids.iter().copied()).collect::<Vec<_>>(),
        "each layer with the project holding it"
    );
    for (run, name) in runs.iter().zip(["a", "b", "c", "d"]) {
        assert_eq!(source_path(&d, *run), path(name), "run read from its own project's file");
    }
    // each project beneath viewed alone, as it is
    let alone = d.referenced(ids[0]).expect("a, alone");
    let all_a: Vec<(i64, RunId)> = (0..40).map(|t| (t, runs[0])).collect();
    assert_eq!(starts_and_runs(&alone.timeline().expect("timeline")), all_a, "a shows only its own");
    let b = d.referenced(ids[1]).expect("b, alone");
    let mut b_want = all_a.clone();
    b_want[10..20].iter_mut().for_each(|(_, r)| *r = runs[1]);
    assert_eq!(starts_and_runs(&b.timeline().expect("timeline")), b_want, "b shows a beneath its own");
    d.close().expect("close");
}

#[test]
fn one_track_shows_runs_put_from_two_projects() {
    let dir = tempfile::tempdir().expect("scratch");
    std::fs::create_dir(dir.path().join("lib")).expect("lib");
    let (x, rx) = project_with(&dir.path().join("lib/x.wwt"), 1, &(0..20).collect::<Vec<_>>());
    let (y, ry) = project_with(&dir.path().join("lib/y.wwt"), 2, &(0..20).collect::<Vec<_>>());
    let before = files(&dir.path().join("lib"));
    let path = dir.path().join("p.wwt");
    let p = Store::open(&path, own_id()).expect("create");
    p.refer(x, "lib/x.wwt", false).expect("refer x");
    p.refer(y, "lib/y.wwt", false).expect("refer y");
    assert!(p.stack(track_id()).is_empty(), "a reference for puts shows nothing by itself");
    p.put_from(x, rx, &[track_id()], Some(on_host(0, 10)), Aborted::Refuse).expect("put from x");
    p.put_from(y, ry, &[track_id()], Some(on_host(10, 20)), Aborted::Refuse).expect("put from y");
    let want: Vec<(i64, RunId)> = (0..20).map(|t| (t, if t < 10 { rx } else { ry })).collect();
    assert_eq!(starts_and_runs(&p.timeline().expect("timeline")), want, "each project's run over its span");
    let stack: Vec<(RunId, ProjectId, ProjectId)> =
        p.stack(track_id()).iter().map(|l| (l.run, l.source.shown_by, l.source.data_in)).collect();
    assert_eq!(stack, [(rx, p.project().id(), x), (ry, p.project().id(), y)], "shown by p, held by x and y");
    assert_eq!(source_path(&p, ry), dir.path().join("lib/y.wwt"));
    let refused = p.dereference(x).expect_err("a put from x is in force");
    assert!(matches!(refused, StoreError::Project(Refusal::Shown { run }) if run == rx), "{refused}");
    p.close().expect("close");

    let again = Store::open(&path, own_id()).expect("open again");
    assert_eq!(starts_and_runs(&again.timeline().expect("timeline")), want, "the same after a reopen");
    again.close().expect("close");
    assert_eq!(files(&dir.path().join("lib")), before, "nothing of x or y was written");
}

/// Opens of project `path`, whose reference `x` recorded at `lib/x.wwt` under `dir` is gone: refused, naming it.
fn refused_naming(dir: &Path, path: &Path, x: ProjectId) {
    let ReferenceError::Missing { project, recorded, looked } = reference_error(Store::open(path, own_id()).expect_err("x is gone")) else {
        panic!("not a missing project")
    };
    assert_eq!((project, recorded.as_str()), (x, "lib/x.wwt"), "names the project and its recorded path");
    assert_eq!(looked[0].path, dir.join("lib/x.wwt"), "looked at the recorded path first");
    assert_eq!(looked[0].held, Held::Nothing);
    assert!(looked.iter().any(|l| l.path == dir), "and searched the project's folder");
    let read = Store::open_read(path, own_id(), Follow::OnRefresh).expect_err("an open to read is refused too");
    assert!(matches!(reference_error(read), ReferenceError::Missing { project, .. } if project == x), "naming x");
}

/// An open to read of project `path` with `listed` lists its missing reference `x`, its layer marked missing.
fn read_listed(path: &Path, x: ProjectId, listed: StoreOptions) {
    let read = Store::open_read(path, listed, Follow::OnRefresh).expect("an open to read lists x as missing");
    assert_eq!(read.references().iter().map(|r| (r.project, r.found.is_none())).collect::<Vec<_>>(), [(x, true)]);
    assert_eq!(
        read.stack(track_id()).iter().map(|l| l.source.missing).collect::<Vec<_>>(),
        [true],
        "its layer marked missing"
    );
}

#[test]
fn a_missing_reference_is_refused_naming_it_and_opens_listed_as_missing() {
    let dir = tempfile::tempdir().expect("scratch");
    std::fs::create_dir(dir.path().join("lib")).expect("lib");
    let (x, rx) = project_with(&dir.path().join("lib/x.wwt"), 1, &(0..10).collect::<Vec<_>>());
    let path = dir.path().join("p.wwt");
    let p = Store::open(&path, own_id()).expect("create");
    p.refer(x, "lib/x.wwt", false).expect("refer x");
    p.put_from(x, rx, &[track_id()], None, Aborted::Refuse).expect("put from x");
    p.close().expect("close");
    std::fs::rename(dir.path().join("lib"), dir.path().join("moved")).expect("move x away");

    refused_naming(dir.path(), &path, x);
    let listed = StoreOptions { missing_references: MissingReferences::Listed, ..own_id() };
    read_listed(&path, x, listed.clone());
    let p = Store::open(&path, listed).expect("opens with x listed as missing");
    let refs = p.references();
    assert_eq!(refs.len(), 1);
    assert_eq!((refs[0].project, refs[0].found.as_ref()), (x, None), "x listed, not found");
    let stack = p.stack(track_id());
    assert_eq!(
        stack.iter().map(|l| (l.run, l.source.missing)).collect::<Vec<_>>(),
        [(rx, true)],
        "its layer marked missing"
    );
    assert!(
        matches!(p.source(rx), Err(StoreError::Reference(ReferenceError::Missing { .. }))),
        "its run reads as missing"
    );

    p.relink_reference(x, "moved/x.wwt").expect("x found where it is now");
    assert_eq!(
        p.stack(track_id()).iter().map(|l| l.source.missing).collect::<Vec<_>>(),
        [false],
        "no longer missing"
    );
    let want: Vec<(i64, RunId)> = (0..10).map(|t| (t, rx)).collect();
    assert_eq!(starts_and_runs(&p.timeline().expect("timeline")), want, "x's run reads again");
    p.close().expect("close");
    Store::open(&path, own_id()).expect("found at its new path").close().expect("close");
}

#[test]
fn references_that_lead_back_are_refused() {
    let dir = tempfile::tempdir().expect("scratch");
    let (xp, yp) = (dir.path().join("x.wwt"), dir.path().join("y.wwt"));
    let (x, _) = project_with(&xp, 1, &[0]);
    let (y, _) = project_with(&yp, 2, &[0]);
    let xs = Store::open(&xp, own_id()).expect("open x");
    xs.refer(y, "y.wwt", true).expect("x refers y");
    xs.close().expect("close");
    let ys = Store::open(&yp, own_id()).expect("open y");
    assert_eq!(
        reference_error(ys.refer(x, "x.wwt", true).expect_err("y would rest on itself")),
        ReferenceError::Cycle { chain: vec![y, x, y] }
    );
    ys.close().expect("close");
}

#[test]
fn a_project_two_others_reference_is_opened_once() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = |name: &str| dir.path().join(format!("{name}.wwt"));
    let (z, rz) = project_with(&path("z"), 1, &(0..10).collect::<Vec<_>>());
    let mut mids = Vec::new();
    for (name, seed) in [("x", 2), ("y", 3)] {
        let (id, _) = project_with(&path(name), seed, &[20]);
        let s = Store::open(&path(name), own_id()).expect("open");
        s.refer(z, "z.wwt", true).expect("refer z");
        s.close().expect("close");
        mids.push(id);
    }
    let p = Store::open(&path("p"), own_id()).expect("create");
    for (m, name) in mids.iter().zip(["x.wwt", "y.wwt"]) {
        p.refer(*m, name, true).expect("refer");
    }
    let by: std::collections::BTreeSet<ProjectId> = p.references().iter().filter(|r| r.project == z).map(|r| r.by).collect();
    assert_eq!(by, mids.iter().copied().collect(), "z listed under each project that references it");
    let (one, two) = (p.referenced(z).expect("z"), p.referenced(z).expect("z"));
    assert!(Arc::ptr_eq(&one, &two), "one store for z");
    assert_eq!(source_path(&p, rz), path("z"));
    p.close().expect("close");
}

/// A put that names a track its run does not have changes nothing: the run of the other project stays unknown here.
#[test]
fn a_refused_put_of_a_referenced_run_leaves_it_unknown() {
    let dir = tempfile::tempdir().expect("scratch");
    let (x, run) = project_with(&dir.path().join("x.wwt"), 1, &[0, 1]);
    let p = Store::open(&dir.path().join("p.wwt"), own_id()).expect("create");
    p.refer(x, "x.wwt", false).expect("refer x");
    let put = eventfull_core::PutOwned {
        run,
        tracks: vec![eventfull_core::TrackId(1)],
        range: None,
        over: Vec::new(),
        from: Some(x),
        withheld: false,
    };
    let refused = p.project().call(eventfull_core::CallOwned::Put(put)).expect_err("no such track");
    assert!(matches!(refused, StoreError::Project(Refusal::Missing(_))), "{refused}");
    assert!(!p.project().state().runs.contains_key(&run), "a refused call changes nothing");
    p.put_from(x, run, &[track_id()], None, Aborted::Refuse).expect("shown");
    assert!(p.project().state().runs.contains_key(&run));
}
