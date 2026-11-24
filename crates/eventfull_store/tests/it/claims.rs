//! What run records say of each other: the runs reading a track (the reverse lineage map), and the runs claiming an
//! id, their own or an alias.

use eventfull_core::{EventsDef, InputReadOwned, RunId, RunRecordOwned, TrackId, TrackIdentityOwned, TrackReadOwned};
use eventfull_store::{
    AmbiguousRead, Claim, CloseAs, InputOptions, ReadBy, RunLineage, RunRefused, Store, StoreError, StoreOptions, StoreRoots,
};
use eventfull_time::Tick;

use crate::common::{self, HOST};
use crate::live::{cache, options, track_id};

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
    let id = w.id();
    w.close(CloseAs::Closed).expect("close");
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
        last_close: None,
    });
    run
}

fn ids(mut runs: Vec<RunId>) -> Vec<RunId> {
    runs.sort();
    runs
}

/// The source's track as a run record declares it.
fn rx() -> TrackIdentityOwned {
    let key = ww_tape::track_key(0xabc, &[ww_tape::Segment::Name("rx")]);
    TrackIdentityOwned::new(key.get(), [("input".into(), "a".into())]).expect("unique names")
}

/// A run of `store` (record `seed`, declaring `declared` tracks of `source`) that reads `src` whole through
/// `open_input` when `reads`, its lineage kept by `lineage`.
fn reader(
    store: &Store,
    (seed, declared): (u64, Vec<TrackIdentityOwned>),
    (src, source): (&common::W<eventfull_store::StoreWriter>, RunId),
    reads: bool,
    lineage: Option<eventfull_store::LineageOptions>,
) -> common::W<eventfull_store::StoreWriter> {
    let mut run = common::run_record(seed);
    if !declared.is_empty() {
        let tracks = declared.into_iter().map(|identity| TrackReadOwned { identity, range: None }).collect();
        run.inputs.push(InputReadOwned { run: source, tracks, last_close: None });
    }
    let mut o = options(4, 0);
    o.lineage = lineage;
    let mut w = common::W::new(store.begin_run(&run, o).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    if reads {
        // the store's writer learns the input as it opens it
        let mut input = w.w.open_input(&src.input_source(), track_id(), InputOptions::default(), &cache()).expect("open");
        while !input.read(64).expect("read").is_empty() {}
    }
    w
}

/// Lineage kept, with deterministic options.
fn lineage_on() -> eventfull_store::LineageOptions {
    eventfull_store::LineageOptions::deterministic()
}

/// What run `id`'s lineage, read from its files, names as read.
fn lineage_reads(root: &std::path::Path, id: RunId) -> Vec<(RunId, TrackId)> {
    let r = eventfull_store::RunReader::open(&eventfull_store::RunDir::new(root, id), eventfull_store::ReadMode::Prefix).expect("open");
    match eventfull_store::run_lineage(&r.events).expect("lineage") {
        RunLineage::Kept { readers, .. } => readers.iter().filter(|r| !r.checkpoints.is_empty()).map(|r| (r.run, r.track)).collect(),
        RunLineage::NotKept(off) => vec![(off.run, off.track)],
        RunLineage::NoInputs => vec![],
    }
}

/// The runs that read a track are those whose lineage names it, a run without its lineage by its first input; a run
/// that only declares it is apart. A run begun here counts from the input it opens; another session learns the same
/// as a scan of every run's lineage gives.
#[test]
fn the_runs_reading_a_track_come_from_their_lineage() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let mut src = common::W::new(store.begin_run(&common::run_record(1), options(4, 0)).expect("begin"));
    src.add_clock(&common::clock(HOST, "host")).expect("clock");
    src.add_events_track(&common::track(1, 1, "rx", "a", EventsDef::INSTANTS)).expect("track");
    for i in 0..64 {
        src.push(1, Tick(i), Tick(i), 0, b"x").expect("push");
    }
    let source = src.id();
    let s = (&src, source);
    let kept = reader(&store, (2, vec![]), s, true, Some(lineage_on()));
    let off = reader(&store, (3, vec![]), s, true, None);
    let declared = reader(&store, (4, vec![rx()]), s, false, Some(lineage_on()));
    let both = reader(&store, (5, vec![rx()]), s, true, Some(lineage_on()));
    let open = reader(&store, (6, vec![]), s, true, Some(lineage_on()));
    let ids_of = |ws: &[&common::W<eventfull_store::StoreWriter>]| ids(ws.iter().map(|w| w.id()).collect());
    let want = ReadBy {
        runs: ids_of(&[&kept, &off, &both, &open]),
        ambiguous: vec![],
        declared: ids_of(&[&declared]),
    };
    assert_eq!(store.read_by(source, track_id()).expect("read by"), want, "runs begun here, one still open");
    assert_eq!(store.read_by(source, identity("b").id()).expect("read by"), ReadBy::default());
    let all: Vec<RunId> = [kept, off, declared, both, open]
        .into_iter()
        .map(|w| w.close(CloseAs::Closed).expect("close").id)
        .collect();
    src.close(CloseAs::Closed).expect("close");
    store.close().expect("close");
    let naive: Vec<RunId> = all
        .iter()
        .copied()
        .filter(|r| lineage_reads(root.path(), *r).contains(&(source, track_id())))
        .collect();
    let later = Store::open(StoreRoots::one(root.path()), session(2)).expect("open");
    let got = later.read_by(source, track_id()).expect("read by");
    assert_eq!(got.runs, ids(naive), "a scan of every run's lineage");
    assert_eq!(got.runs, want.runs);
    assert_eq!(got.declared, want.declared);
}

#[test]
fn a_copy_claims_its_old_id_and_two_claimants_are_ambiguous() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let track = identity("a").id();
    // the original was written elsewhere; a run read it there
    let original = eventfull_store::run_id(&common::run_record(1), 0).expect("an id");
    let reader = write(&store, &reading(2, original, "a"));
    assert_eq!(store.claim(original).expect("claim"), Claim::None, "unresolved, never bound by default");
    assert_eq!(store.read_by(original, track).expect("read by").declared, [reader], "named, though not here");
    // its copy under a new id
    let copy_of = |seed| RunRecordOwned { aliases: vec![original], ..common::run_record(seed) };
    let copy = write(&store, &copy_of(5));
    assert_eq!(store.claim(original).expect("claim"), Claim::Run(copy));
    assert_eq!(store.claim_record(original.record).expect("claim"), Claim::Run(copy), "a relation target's form");
    assert_eq!(store.claim(copy).expect("claim"), Claim::Run(copy));
    assert_eq!(store.read_by(copy, track).expect("read by").declared, [reader], "through its alias");
    // a second copy claims the same id: nothing is picked
    let again = write(&store, &copy_of(6));
    let claimants = ids(vec![copy, again]);
    assert_eq!(store.claim(original).expect("claim"), Claim::Ambiguous { claimants: claimants.clone(), count: 2 });
    assert_eq!(
        store.claim_record(original.record).expect("claim"),
        Claim::Ambiguous { claimants: claimants.clone(), count: 2 }
    );
    let ambiguous = vec![AmbiguousRead {
        run: reader,
        named: original,
        claimants,
        count: 2,
        declared: true,
    }];
    for of in [copy, again] {
        assert_eq!(
            store.read_by(of, track).expect("read by"),
            ReadBy { runs: vec![], ambiguous: ambiguous.clone(), declared: vec![] }
        );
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
