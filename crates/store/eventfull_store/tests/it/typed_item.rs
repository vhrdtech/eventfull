//! How the items of a run are shown, kept in the run (MOD-21): only looks, each run's own, for as long as the run is there.

use eventfull_core::{EventsDef, RunId, TrackId};
use eventfull_look::{CRATE, LookOwned, RUN_LOOK_PATH, RunLookOwned, SNAPSHOT_API_HASH, SNAPSHOT_BUNDLE, VERSION};
use eventfull_store::describe::{RUN_LOOKS_BYTES_MAX, RUN_LOOKS_MAX};
use eventfull_store::{CloseAs, MemoryBound, Refused, RunOptions, Store, StoreError, StoreOptions, StoreWriter};
use eventfull_time::Tick;
use shrink_wrap::prelude::*;
use ww_tape::{TypeRefOwned, TypedItemOwned};
use ww_version::{FullVersionOwned, VersionOwned};

use crate::common;
use crate::live::options;

/// A run that no test makes: whose look an item says it is does not matter to the writer.
const OTHER: RunId = RunId { record: [9; 16], nonce: 9 };

/// The look of the output whose tracks have the key `key`, with the line `line`.
fn look(key: u64, line: &str) -> TypedItemOwned {
    let look = RunLookOwned {
        run_record: OTHER.record,
        run_nonce: OTHER.nonce,
        output: "bytes".into(),
        place: 0,
        track_key: key,
        bundle: vec![1; 8],
        krate: FullVersionOwned::new("uart".into(), VersionOwned::new(1, 0, 0)),
        path: "Byte".into(),
        look: LookOwned::line(line),
    };
    let ty = TypeRefOwned {
        bundle: SNAPSHOT_API_HASH.to_vec(),
        krate: CRATE.make_owned(),
        path: RUN_LOOK_PATH.into(),
        wire: Some(VERSION),
    };
    TypedItemOwned { ty, value: look.to_ww_bytes_owned().expect("writes") }
}

/// Options with which a run holds the bundles it is given.
fn embedding() -> RunOptions {
    RunOptions { embed_bundles: true, ..options(1, 0) }
}

fn begin(store: &Store, seed: u64) -> StoreWriter {
    let mut w = store.begin_run(&common::run_record(seed), embedding()).expect("begin");
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    w
}

fn open(root: &std::path::Path) -> Store {
    Store::open(&common::project_path(root), StoreOptions::deterministic()).expect("open")
}

fn memory() -> Store {
    Store::memory(StoreOptions::deterministic(), MemoryBound::default()).expect("a store")
}

/// The lines of the looks that run `run` holds, sorted: a file gives them in any order. Each says it is the run's.
fn lines(store: &Store, run: RunId) -> Vec<String> {
    let described = store.described(run).expect("reads");
    let looks = described.items.iter().filter(|item| item.ty.path == RUN_LOOK_PATH);
    let mut lines: Vec<String> = looks
        .map(|item| {
            let look = RunLookOwned::read(&item.value).expect("a look");
            assert!(look.is_of(&run.record, run.nonce), "kept as the run's own");
            look.look.line
        })
        .collect();
    lines.sort_unstable();
    lines
}

#[test]
fn a_run_holds_its_looks_once_and_no_other_runs() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = open(dir.path());
    let (mut a, mut b) = (begin(&store, 1), begin(&store, 2));
    a.typed_item(&look(1, "sent")).expect("kept");
    a.typed_item(&look(2, "received")).expect("kept");
    a.typed_item(&look(2, "received")).expect("again");
    b.typed_item(&look(1, "other")).expect("kept");
    let (run_a, run_b) = (a.id(), b.id());
    assert_eq!(lines(&store, run_a), ["received", "sent"], "while it is written");
    a.close(CloseAs::Closed).expect("closes");
    b.close(CloseAs::Closed).expect("closes");
    store.close().expect("closes");
    let store = open(dir.path());
    assert_eq!(lines(&store, run_a), ["received", "sent"], "from the file");
    assert_eq!(lines(&store, run_b), ["other"], "the other run of the file");
}

#[test]
fn a_run_takes_no_typed_item_but_a_look() {
    let store = memory();
    let mut w = begin(&store, 1);
    let refused = |item: TypedItemOwned| w.typed_item(&item).expect_err("refused");
    let of_store = TypedItemOwned { ty: eventfull_core::type_ref_owned("RunDescribe"), value: vec![] };
    let why = refused(of_store);
    assert!(matches!(why, StoreError::Refused(Refused::NotInProject { .. })), "one of the store's own: {why:?}");
    let mut newer = look(1, "x");
    newer.ty.wire = Some(VERSION.next_line());
    let why = refused(newer);
    assert!(matches!(why, StoreError::Refused(Refused::NotInProject { .. })), "of another wire line: {why:?}");
    let mut cut = look(1, "x");
    cut.value.truncate(4);
    let why = refused(cut);
    assert!(matches!(why, StoreError::Encode(_)), "cut short: {why:?}");
    w.typed_item(&look(1, "x")).expect("kept");
    let why = refused(look(1, "y"));
    assert!(
        matches!(why, StoreError::Refused(Refused::HintedBefore { id: TrackId(1) })),
        "a second look of the same tracks: {why:?}"
    );
    assert_eq!(lines(&store, w.id()), ["x"], "nothing else is kept");
    let run = w.id();
    w.close(CloseAs::Closed).expect("a refusal leaves the run usable");
    assert_eq!(lines(&store, run), ["x"]);
}

#[test]
fn the_looks_of_a_run_have_a_limit() {
    let store = memory();
    let w = begin(&store, 1);
    for key in (0..).take(RUN_LOOKS_MAX) {
        w.typed_item(&look(key, "x")).expect("within the limit");
    }
    let many = w.typed_item(&look(u64::MAX, "x"));
    assert!(matches!(many, Err(StoreError::Refused(Refused::TooMany))), "{many:?}");
    assert_eq!(lines(&store, w.id()).len(), RUN_LOOKS_MAX);

    let w = begin(&store, 2);
    let large = w.typed_item(&look(1, &"x".repeat(RUN_LOOKS_BYTES_MAX)));
    assert!(matches!(large, Err(StoreError::Refused(Refused::TooMany))), "{large:?}");
    w.typed_item(&look(1, "x")).expect("one that was refused takes no place");
}

/// Together they take 1 MiB as a module sends them, and some bytes more as the run keeps them.
#[test]
fn a_run_keeps_every_look_of_the_longest_description() {
    let store = memory();
    let w = begin(&store, 1);
    let line = "x".repeat((1 << 20) / RUN_LOOKS_MAX);
    for key in (0..).take(RUN_LOOKS_MAX) {
        w.typed_item(&look(key, &line)).expect("within the limit");
    }
    // a line this long only fills the space: no reader takes it, so the items are counted as they are kept
    let described = store.described(w.id()).expect("reads");
    let kept = described.items.iter().filter(|item| item.ty.path == RUN_LOOK_PATH);
    assert_eq!(kept.count(), RUN_LOOKS_MAX);
}

#[test]
fn the_looks_survive_a_crash_and_a_reopening() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = open(dir.path());
    let mut w = begin(&store, 1);
    w.add_bundle(&SNAPSHOT_API_HASH, SNAPSHOT_BUNDLE).expect("the bundle");
    w.typed_item(&look(1, "first")).expect("kept");
    let run = w.id();
    // no close
    drop(w);
    store.close().expect("closes");
    let store = open(dir.path());
    assert_eq!(lines(&store, run), ["first"], "recovered");
    // the new session gives no bundles of its own
    let mut w = store.reopen(run, embedding()).expect("reopens");
    w.typed_item(&look(1, "first")).expect("the one it holds");
    w.typed_item(&look(2, "second")).expect("another");
    w.close(CloseAs::Closed).expect("closes");
    store.close().expect("closes");
    let store = open(dir.path());
    assert_eq!(lines(&store, run), ["first", "second"], "both sessions'");
    let described = store.described(run).expect("reads");
    let bundle = described.bundles.get(&SNAPSHOT_API_HASH[..]).expect("the file defines what a look is");
    assert_eq!(&**bundle, SNAPSHOT_BUNDLE);
}

/// Late items go to a backfill run, and a straighten makes a third run of the two.
#[test]
fn the_looks_go_to_every_run_made_of_their_run() {
    for look_first in [true, false] {
        let dir = tempfile::tempdir().expect("scratch");
        let store = open(dir.path());
        let mut w = begin(&store, 1);
        let run = w.id();
        if look_first {
            w.typed_item(&look(1, "x")).expect("kept");
        }
        let mut items = w.add_events_track(&common::track(1, 1, "link.rx", "a", EventsDef::INSTANTS)).expect("track");
        for at in [100, 10] {
            items.push(Tick(at), Tick(at), 0, &[1]).expect("push");
        }
        if !look_first {
            w.typed_item(&look(1, "x")).expect("kept");
        }
        drop(items);
        let backfill = w.close(CloseAs::Closed).expect("closes").backfill.expect("the late item is there").id;
        assert_eq!(lines(&store, backfill), ["x"], "the backfill run");
        let straight = store.straighten(run).expect("straightens").expect("there was a late item").run;
        assert_eq!(lines(&store, straight), ["x"], "the straightened run");
    }
}

/// The bytes of `text` in the project file of `root`, by how often they are there.
fn times_in_file(root: &std::path::Path, text: &str) -> usize {
    let bytes = std::fs::read(common::project_path(root)).expect("the file");
    bytes.windows(text.len()).filter(|part| *part == text.as_bytes()).count()
}

#[test]
fn a_compact_removes_the_looks_of_a_removed_run_alone() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = open(dir.path());
    let (mut gone, mut stays) = (begin(&store, 1), begin(&store, 2));
    gone.typed_item(&look(1, "look that goes")).expect("kept");
    stays.typed_item(&look(1, "look that stays")).expect("kept");
    let (gone_run, stays_run) = (gone.id(), stays.id());
    gone.close(CloseAs::Closed).expect("closes");
    stays.close(CloseAs::Closed).expect("closes");
    assert_ne!(times_in_file(dir.path(), "look that goes"), 0, "the file holds it as it is");
    store.delete_run(gone_run).expect("hides");
    store.compact().expect("compacts");
    assert_eq!(times_in_file(dir.path(), "look that goes"), 0);
    assert_eq!(lines(&store, stays_run), ["look that stays"]);
}
