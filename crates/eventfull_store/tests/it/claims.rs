//! What run records say of each other: the runs reading a track (the reverse lineage map), and the runs claiming an
//! id, their own or an alias.

use eventfull_core::{EventsDef, InputReadOwned, RunId, RunRecordOwned, TrackId, TrackIdentityOwned, TrackReadOwned};
use eventfull_store::{AmbiguousRead, Claim, ReadBy, RunRefused, Store, StoreError, StoreOptions, StoreRoots};
use eventfull_time::Tick;

use crate::common::{self, HOST};
use crate::live::options;

fn session(n: u64) -> StoreOptions {
    StoreOptions { session: Some(n), ..StoreOptions::deterministic() }
}

/// Write a finished run of `run` with one events track of a few items.
fn write(store: &Store, run: &RunRecordOwned) -> RunId {
    let mut w = common::W::new(store.begin_run(run, options(4, 0)).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&common::track(1, 1, "rx", "a", EventsDef::INSTANTS)).expect("track");
    for i in 0..4i64 {
        w.push(1, Tick(i), Tick(i), 0, b"x").expect("push");
    }
    let id = w.dir().id();
    w.finish().expect("finish");
    id
}

fn identity(input: &str) -> TrackIdentityOwned {
    TrackIdentityOwned::new(7, [("input".into(), input.into())]).expect("unique names")
}

/// The record of a run that read track `input` of run `of`, all of it.
fn reading(seed: u64, of: RunId, input: &str) -> RunRecordOwned {
    let mut run = common::run_record(seed);
    run.inputs.push(InputReadOwned {
        run: of,
        tracks: vec![TrackReadOwned { identity: identity(input), range: None }],
    });
    run
}

fn ids(mut runs: Vec<RunId>) -> Vec<RunId> {
    runs.sort();
    runs
}

#[test]
fn the_runs_reading_a_track_come_from_their_records() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let source = write(&store, &common::run_record(1));
    let (a, b): (TrackId, TrackId) = (identity("a").id(), identity("b").id());
    let first = write(&store, &reading(2, source, "a"));
    let second = write(&store, &reading(3, source, "a"));
    let other = write(&store, &reading(4, source, "b"));
    let want = ReadBy { runs: ids(vec![first, second]), ambiguous: vec![] };
    assert_eq!(store.read_by(source, a).expect("read by"), want, "runs begun here");
    assert_eq!(store.read_by(source, b).expect("read by").runs, [other]);
    assert_eq!(store.read_by(first, a).expect("read by"), ReadBy::default(), "nothing reads a reader");
    // another session learns the same from the run folders
    let later = Store::open(StoreRoots::one(root.path()), session(2)).expect("open");
    assert_eq!(later.read_by(source, a).expect("read by"), want, "runs found in their folders");
    drop(later);
    store.delete(second).expect("delete");
    store.gc().expect("gc");
    assert_eq!(store.read_by(source, a).expect("read by").runs, [first], "a collected run reads nothing");
}

#[test]
fn a_copy_claims_its_old_id_and_two_claimants_are_ambiguous() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let track = identity("a").id();
    // the original was written elsewhere; a run read it there
    let original = common::run_record(1).run_id(0).expect("an id");
    let reader = write(&store, &reading(2, original, "a"));
    assert_eq!(store.claim(original).expect("claim"), Claim::None, "unresolved, never bound by default");
    assert_eq!(store.read_by(original, track).expect("read by").runs, [reader], "named, though not here");
    // its copy under a new id
    let copy_of = |seed| RunRecordOwned { aliases: vec![original], ..common::run_record(seed) };
    let copy = write(&store, &copy_of(5));
    assert_eq!(store.claim(original).expect("claim"), Claim::Run(copy));
    assert_eq!(store.claim_record(original.record).expect("claim"), Claim::Run(copy), "a relation target's form");
    assert_eq!(store.claim(copy).expect("claim"), Claim::Run(copy));
    assert_eq!(store.read_by(copy, track).expect("read by").runs, [reader], "through its alias");
    // a second copy claims the same id: nothing is picked
    let again = write(&store, &copy_of(6));
    let claimants = ids(vec![copy, again]);
    assert_eq!(store.claim(original).expect("claim"), Claim::Ambiguous { claimants: claimants.clone(), count: 2 });
    assert_eq!(
        store.claim_record(original.record).expect("claim"),
        Claim::Ambiguous { claimants: claimants.clone(), count: 2 }
    );
    let ambiguous = vec![AmbiguousRead { run: reader, named: original, claimants, count: 2 }];
    for of in [copy, again] {
        assert_eq!(store.read_by(of, track).expect("read by"), ReadBy { runs: vec![], ambiguous: ambiguous.clone() });
    }
}

/// A record names at most `ALIASES_MAX` aliases; an ambiguous answer lists at most `CLAIMANTS_LISTED_MAX` claimants and
/// counts them all.
#[test]
fn aliases_and_listed_claimants_have_named_limits() {
    use eventfull_store::claims::{ALIASES_MAX, CLAIMANTS_LISTED_MAX};
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let many = (0..=ALIASES_MAX as u64).map(|n| RunId { record: [3; 16], nonce: n }).collect();
    let Err(refused) = store.begin_run(&RunRecordOwned { aliases: many, ..common::run_record(1) }, options(4, 0)) else {
        panic!("too many aliases");
    };
    assert!(
        matches!(refused, StoreError::Runs(RunRefused::AliasesAboveMax { aliases, max: ALIASES_MAX }) if aliases == ALIASES_MAX + 1),
        "{refused:?}"
    );
    let original = RunId { record: [4; 16], nonce: 0 };
    let n = CLAIMANTS_LISTED_MAX + 2;
    for seed in 0..n as u64 {
        write(&store, &RunRecordOwned { aliases: vec![original], ..common::run_record(100 + seed) });
    }
    let Claim::Ambiguous { claimants, count } = store.claim(original).expect("claim") else {
        panic!("ambiguous");
    };
    assert_eq!((claimants.len(), count), (CLAIMANTS_LISTED_MAX, n));
    assert!(claimants.windows(2).all(|w| w[0] < w[1]), "the first by id");
}
