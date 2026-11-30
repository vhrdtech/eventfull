//! Straighten: a run and its backfill run written again as one ordered run, on the user's command.

use std::collections::BTreeMap;

use eventfull_core::{Ends, EventsDef, Refusal, RunId, RunRecordOwned};
use eventfull_store::{Aborted, CloseAs, ReadMode, RunOptions, RunRefused, Store, StoreError, StoreOptions};
use eventfull_time::Tick;

use crate::common::{self, HOST};
use crate::live::{options, track_id};

const SPANS: EventsDef = EventsDef { ends: Ends::Spans, flags: false };

pub(crate) fn open(root: &std::path::Path, _n: u64) -> Store {
    Store::open(&common::project_path(root), StoreOptions::deterministic()).expect("open")
}

/// [open], the project's pieces cut every `chunks` chunks.
fn open_cut(root: &std::path::Path, chunks: u64) -> Store {
    let mut o = StoreOptions::deterministic();
    o.project.cut.chunks = exact_units::Count::new(chunks);
    Store::open(&common::project_path(root), o).expect("open")
}

/// A run of one spans track holding `items` pushed in the order given; the writer, not finished.
pub(crate) fn begin(store: &Store, record: &RunRecordOwned, items: &[(i64, i64)]) -> common::W<eventfull_store::StoreWriter> {
    begin_with(store, record, options(4, 1), items)
}

fn begin_with(store: &Store, record: &RunRecordOwned, o: RunOptions, items: &[(i64, i64)]) -> common::W<eventfull_store::StoreWriter> {
    let mut w = common::W::new(store.begin_run(record, o).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&common::track(1, 1, "rx", "a", SPANS)).expect("track");
    for (i, (s, e)) in items.iter().enumerate() {
        w.push(1, Tick(*s), Tick(*e), 0, &(i as u32).to_le_bytes()).expect("push");
    }
    w
}

fn refused(e: StoreError) -> RunRefused {
    match e {
        StoreError::Runs(r) => r,
        other => panic!("not a refusal of the runs: {other}"),
    }
}

/// Run `run` as the project's model holds it.
fn state(store: &Store, run: RunId) -> eventfull_core::RunState {
    store.project().state().runs.get(&run).cloned().expect("a run of the project")
}

/// Where run `run` under `root` is.
fn at(root: &std::path::Path, run: RunId) -> common::RunAt {
    common::RunAt::new(root, run)
}

/// (start, end, payload) of every item of [track_id] the timeline gives.
pub(crate) fn timeline_items(store: &Store) -> Vec<(i64, i64, Vec<u8>)> {
    let items = store.timeline().expect("timeline").track(track_id()).expect("track").items(None).expect("items");
    assert_eq!(items.holes, []);
    items.items.into_iter().map(|i| (i.start, i.end, i.payload)).collect()
}

#[test]
fn a_straightened_run_holds_every_item_in_order_and_nothing_else_moves() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path(), 1);
    // rising items, and every fifth one far back: late by any amount, so the backfill run's chunks overlap
    let items: Vec<(i64, i64)> = (0..500i64).map(|i| if i % 5 == 4 { (1000 - i, 1003 - i) } else { (i * 10, i * 10 + 2) }).collect();
    let w = begin(&store, &common::run_record(1), &items);
    let main = w.id();
    let done = w.close(CloseAs::Closed).expect("close");
    let backfill = done.backfill.as_ref().expect("a backfill run").id;
    store.set_current(main).expect("current");
    let want = timeline_items(&store);
    assert_eq!(want.len(), items.len());

    let s = store.straighten(main).expect("straighten").expect("there was a backfill run");
    assert!(s.written);
    let dir = at(root.path(), s.run);
    assert_eq!(s.series_left, []);
    let r = dir.open(ReadMode::Prefix).expect("open");
    let got: Vec<(i64, i64, Vec<u8>)> = r
        .events
        .items(track_id(), None)
        .expect("items")
        .items
        .into_iter()
        .map(|i| (i.start, i.end, i.payload))
        .collect();
    assert_eq!(got, want, "the files alone hold every item, in order");
    assert!(r.events.described().notes.contains(&eventfull_core::StoreNote::Straightened { of: main }));
    assert_eq!(r.events.described().run.as_ref(), Some(&common::run_record(1)), "the run's own record");

    // nothing deleted, no put made: the application does that
    assert_eq!(store.layers(track_id()).last().map(|l| l.put.run), Some(main));
    for id in [main, backfill] {
        assert!(!state(&store, id).hidden);
    }
    store.set_current(s.run).expect("the application shows it");
    assert_eq!(timeline_items(&store), want, "the same items through the new run");
    common::withdraw_run(&store, main);
    store.delete_run(main).expect("and deletes the old run when it wants to");
    store.close().expect("close");
    assert_eq!(timeline_items(&open(root.path(), 2)), want);
}

#[test]
fn a_run_without_backfill_needs_no_straighten() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path(), 1);
    let w = begin(&store, &common::run_record(1), &[(0, 1), (5, 6), (10, 11)]);
    let main = w.id();
    w.close(CloseAs::Closed).expect("close");
    assert_eq!(store.straighten(main).expect("straighten"), None);
}

#[test]
fn a_run_being_written_or_a_backfill_run_is_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path(), 1);
    let w = begin(&store, &common::run_record(1), &[(0, 1), (10, 11), (20, 21), (30, 31), (40, 41), (50, 51), (5, 6)]);
    let main = w.id();
    assert_eq!(refused(store.straighten(main).expect_err("live")), RunRefused::Writing { run: main });
    let done = w.close(CloseAs::Closed).expect("close");
    let backfill = done.backfill.as_ref().expect("a backfill run").id;
    assert_eq!(
        refused(store.straighten(backfill).expect_err("a backfill run")),
        RunRefused::IsBackfill { run: backfill, of: main }
    );
}

/// Rising items with every fifth one far back, in a run cut into a piece every two chunks: the run and its backfill
/// run both have several pieces. `store` is opened by [open_cut] with 2 chunks.
fn many_pieces(store: &Store) -> (eventfull_core::RunId, eventfull_core::RunId) {
    let items: Vec<(i64, i64)> = (0..400i64).map(|i| if i % 5 == 4 { (1000 - i, 1001 - i) } else { (i * 10, i * 10 + 1) }).collect();
    let w = begin_with(store, &common::run_record(1), options(4, 1), &items);
    let main = w.id();
    let done = w.close(CloseAs::Closed).expect("close");
    (main, done.backfill.as_ref().expect("a backfill run").id)
}

/// The middle piece of the project file under `root` overwritten with zeros: its index doesn't read, so a prefix read
/// passes over it without a hole.
fn trash_middle_piece(root: &std::path::Path) -> std::path::PathBuf {
    let path = common::project_path(root);
    let spans = common::piece_spans(&path);
    assert!(spans.len() >= 3, "{} pieces", spans.len());
    let mut bytes = std::fs::read(&path).expect("read");
    bytes[spans[spans.len() / 2].clone()].fill(0);
    std::fs::write(&path, bytes).expect("trashed");
    path
}

#[test]
fn a_run_or_backfill_run_with_a_lost_piece_is_not_straightened() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open_cut(root.path(), 2);
    let (main, backfill) = many_pieces(&store);
    store.close().expect("close");
    let path = trash_middle_piece(root.path());
    let store = open(root.path(), 2);
    match refused(store.straighten(main).expect_err("a lost piece")) {
        RunRefused::NotWhole { run, path: at } => {
            assert!(run == main || run == backfill, "{run:?}");
            assert_eq!(at, path);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(store.project().state().runs.len(), 2, "nothing written");
}

/// The last piece of a run whose finish and tail state another content hash than its blocks give, both blocks' CRCs
/// made again: every block reads, the chain links, nothing is damaged, but the piece doesn't verify. A straighten
/// verifies every finished piece first, so it copies nothing (ww_tape's `TapeReader::verify`).
#[test]
fn a_run_whose_piece_does_not_verify_is_not_straightened() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open_cut(root.path(), 2);
    let (main, _) = many_pieces(&store);
    store.close().expect("close");
    let piece = common::project_path(root.path());
    let mut bytes = std::fs::read(&piece).expect("read");
    let (finish, finish_len, tail, tail_len) = {
        let t = ww_tape::TapeReader::open(&bytes[..]).expect("open");
        let p = t.pieces().last().expect("a piece");
        let finish = (p.start + p.close_offset.expect("closed")) as usize;
        let finish_len = ww_tape::Block::read(&bytes[finish..]).expect("finish").len();
        let tail = finish + finish_len;
        (finish, finish_len, tail, ww_tape::Block::read(&bytes[tail..]).expect("tail").len())
    };
    // the content hash: close record bytes 40..72, tail bytes 56..88
    bytes[finish + 40] ^= 0x55;
    common::reseal(&mut bytes[finish..finish + finish_len]);
    bytes[tail + 56] ^= 0x55;
    common::reseal(&mut bytes[tail..tail + tail_len]);
    let t = ww_tape::TapeReader::open(&bytes[..]).expect("open");
    let last = t.pieces().len() - 1;
    assert!(t.pieces()[last].close_error.is_none() && t.pieces()[last].tail.is_some(), "close and tail read");
    assert!(!t.verify(last).expect("verify").holds, "the piece does not verify");
    std::fs::write(&piece, &bytes).expect("forged");
    let store = open(root.path(), 2);
    match refused(store.straighten(main).expect_err("not verified")) {
        RunRefused::NotWhole { run, path } => assert_eq!((run, path), (main, piece)),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_second_straighten_returns_the_first_and_two_stores_write_the_same_bytes() {
    let roots = [tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch")];
    let mut made = Vec::new();
    for root in &roots {
        let store = open(root.path(), 1);
        let items: Vec<(i64, i64)> = (0..300i64).map(|i| if i % 7 == 6 { (900 - i, 905 - i) } else { (i * 10, i * 10 + 3) }).collect();
        let w = begin(&store, &common::run_record(1), &items);
        let main = w.id();
        w.close(CloseAs::Closed).expect("close");
        let first = store.straighten(main).expect("straighten").expect("a backfill run");
        assert!(first.written);
        assert_ne!(first.run.record, main.record, "the note gives the straightened run its own id");
        assert_eq!(first.run.nonce, main.nonce);
        let again = store.straighten(main).expect("again").expect("a backfill run");
        assert_eq!((again.run, again.written), (first.run, false), "the run written before");
        made.push(first.run);
        store.close().expect("close");
    }
    assert_eq!(made[0], made[1], "one id for one source");
    let bytes = |root: &tempfile::TempDir| std::fs::read(common::project_path(root.path())).expect("read");
    assert!(bytes(&roots[0]) == bytes(&roots[1]), "byte for byte");
}

#[test]
fn a_producer_run_with_the_next_nonce_does_not_block_a_straighten() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path(), 1);
    let w = begin(&store, &common::run_record(1), &[(0, 1), (10, 11), (20, 21), (30, 31), (40, 41), (50, 51), (5, 6)]);
    let main = w.id();
    w.close(CloseAs::Closed).expect("close");
    let mut o = options(4, 1);
    o.nonce = main.nonce + 1;
    begin_with(&store, &common::run_record(1), o, &[(0, 1)])
        .close(CloseAs::Closed)
        .expect("a producer's run, nonce 1");
    assert!(store.straighten(main).expect("straighten").expect("a backfill run").written);
}

#[test]
fn a_straightened_run_replaces_the_events_tracks_only() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path(), 1);
    let items: Vec<(i64, i64)> = (0..200i64).map(|i| if i % 5 == 4 { (1000 - i, 1001 - i) } else { (i * 10, i * 10 + 1) }).collect();
    let mut w = begin(&store, &common::run_record(1), &items);
    let volts = crate::series::voltage();
    let series = crate::series::id(&volts);
    w.add_series_track(
        &volts,
        Tick(crate::series::V_START),
        eventfull_store::default_codec(ww_tape::ElementDesc::of(ww_tape::Element::I32)),
    )
    .expect("series");
    w.push_samples(10, &(0..3000i32).collect::<Vec<_>>()).expect("samples");
    let main = w.id();
    w.close(CloseAs::Closed).expect("close");
    store.set_current(main).expect("current");

    let s = store.straighten(main).expect("straighten").expect("a backfill run");
    assert_eq!((s.events.clone(), s.series_left.clone()), (vec![track_id()], vec![series]));
    assert_eq!(store.set_current(s.run).expect("current"), s.events, "only the events tracks move");
    for t in [s.origins[0], s.origins_by_source[0]] {
        assert_eq!(store.layers(t), vec![], "an origin track takes no put");
    }
    assert!(
        store.timeline().expect("timeline").tracks().all(|t| !s.origins.contains(&t)),
        "nor is it a timeline track"
    );
    assert_eq!(
        refused(store.put(s.run, &[s.origins[0]], None, Aborted::Refuse).expect_err("an origin track")),
        RunRefused::OriginTrack { run: s.run, track: s.origins[0] }
    );
    assert_eq!(store.layers(series).last().map(|l| l.put.run), Some(main), "the series stays shown from the run");
    assert_eq!(
        refused(store.put(s.run, &[series], None, Aborted::Refuse).expect_err("no series there")),
        RunRefused::NoTrack { run: s.run, track: series }
    );
    assert!(
        matches!(store.delete_run(main), Err(StoreError::Project(Refusal::Shown { run })) if run == main),
        "the series put shows it"
    );
}

/// An item's start, end and payload.
type Item = (i64, i64, Vec<u8>);

/// Every item of run `run`'s track [track_id] in its files, by reference.
fn refs_of(root: &std::path::Path, run: eventfull_core::RunId) -> Vec<(eventfull_core::ItemRef, Item)> {
    let r = at(root, run).open(ReadMode::Prefix).expect("open");
    let read = r.events.items(track_id(), None).expect("items");
    assert_eq!(read.stopped, None);
    read.items
        .into_iter()
        .map(|i| (eventfull_core::ItemRef { run, track: track_id(), ordinal: i.ordinal }, (i.start, i.end, i.payload)))
        .collect()
}

/// Asserts that every reference in `before` resolves to the same item of straightened run `run`, and back.
fn assert_resolve(store: &Store, before: &[(eventfull_core::ItemRef, Item)], after: &BTreeMap<u64, Item>, run: eventfull_core::RunId) {
    for (r, item) in before {
        let to = store.item_straightened(*r).expect("resolve").expect("every item has its place");
        assert_eq!((to.run, to.track), (run, r.track));
        assert_eq!(after.get(&to.ordinal), Some(item), "{r:?}: the same item");
        assert_eq!(store.item_origin(to).expect("origin"), Some(*r), "and back");
    }
}

#[test]
fn references_taken_before_a_straighten_resolve_to_the_same_items_after() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path(), 1);
    let items: Vec<(i64, i64)> = (0..600i64)
        .map(|i| {
            if i % 5 == 4 {
                (2000 - i * 3, 2001 - i * 3)
            } else {
                (i * 10, i * 10 + 4)
            }
        })
        .collect();
    let w = begin(&store, &common::run_record(1), &items);
    let main = w.id();
    let done = w.close(CloseAs::Closed).expect("close");
    let backfill = done.backfill.as_ref().expect("a backfill run").id;
    let before: Vec<_> = [main, backfill].into_iter().flat_map(|run| refs_of(root.path(), run)).collect();
    assert_eq!(before.len(), items.len());
    let some = before.first().expect("an item").0;
    assert_eq!(store.item_straightened(some).expect("resolve"), None, "not straightened yet");

    let s = store.straighten(main).expect("straighten").expect("a backfill run");
    let after: BTreeMap<u64, Item> = refs_of(root.path(), s.run).into_iter().map(|(r, v)| (r.ordinal, v)).collect();
    assert_resolve(&store, &before, &after, s.run);
    // the map holds stretches: the run's items between two late ones are one
    let r = at(root.path(), s.run).open(ReadMode::Prefix).expect("open");
    let stretches = r.events.items(s.origins[0], None).expect("origin items").items.len();
    assert!(
        r.events
            .described()
            .bundles
            .iter()
            .any(|b| b.as_slice() == eventfull_core::SNAPSHOT_API_HASH.as_slice()),
        "the map's type"
    );
    assert!(stretches <= 2 * refs_of(root.path(), backfill).len() + 1, "{stretches} stretches");
    let past = eventfull_core::ItemRef { run: main, track: track_id(), ordinal: 1 << 40 };
    assert_eq!(store.item_straightened(past).expect("resolve"), None, "no such item");
    assert_eq!(store.item_origin(some).expect("origin"), None, "the run is no straightened run");

    // the documented workflow: show the new run, delete the old one
    store.set_current(s.run).expect("current");
    common::withdraw_run(&store, main);
    store.delete_run(main).expect("delete");
    assert!(state(&store, main).hidden);
    store.close().expect("close");
    let store = open(root.path(), 3);
    assert_resolve(&store, &before, &after, s.run);
    store.delete_run(s.run).expect_err("a put shows it");
    common::withdraw_run(&store, s.run);
    store.delete_run(s.run).expect("delete");
    assert_eq!(store.item_straightened(some).expect("resolve"), None, "the straightened run is deleted");
}

#[test]
fn a_straighten_of_aborted_runs_stays_aborted_with_their_reason() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path(), 1);
    let items: Vec<(i64, i64)> = (0..200i64).map(|i| if i % 5 == 4 { (1000 - i, 1001 - i) } else { (i * 10, i * 10 + 1) }).collect();
    let w = begin(&store, &common::run_record(1), &items);
    let main = w.id();
    let done = w.close(CloseAs::Aborted { why: "a worker hung" }).expect("abort");
    assert_eq!(
        done.backfill.as_ref().expect("a backfill run").close,
        ww_tape::CloseReason::Aborted,
        "its backfill run too"
    );

    let s = store.straighten(main).expect("straighten").expect("a backfill run");
    let reason = format!("{}a worker hung", eventfull_store::straighten::STRAIGHTENED_FROM);
    assert_eq!(state(&store, s.run).abort.as_deref(), Some(reason.as_str()), "aborted stays aborted");
    assert_eq!(refused(store.set_current(s.run).expect_err("aborted")), RunRefused::Aborted { run: s.run });
    store.put(s.run, &s.events, None, Aborted::Allow).expect("allowed");
    let again = store.straighten(main).expect("straighten").expect("a backfill run");
    assert_eq!((again.run, again.written), (s.run, false), "the aborted result is a completed straighten");
}

/// Runs a recovery closed, at the project's next open: their straightened run closes after a `Recovered` fact, as they
/// did, and a put shows either only as `Aborted::Allow` lets it.
#[test]
fn a_straighten_of_recovered_runs_stays_recovered() {
    let root = tempfile::tempdir().expect("scratch");
    let first = open(root.path(), 1);
    let items: Vec<(i64, i64)> = (0..200i64).map(|i| if i % 5 == 4 { (1000 - i, 1001 - i) } else { (i * 10, i * 10 + 1) }).collect();
    let w = begin(&first, &common::run_record(1), &items);
    let main = w.id();
    let backfill = w.live().snapshot().backfill.as_ref().expect("a backfill run").run;
    // the writer stops without a close, its store with it
    drop(w);
    drop(first);
    let store = open(root.path(), 2);
    for id in [main, backfill] {
        let s = state(&store, id);
        assert!(s.recovered && s.closes == 1, "{id:?} recovered: {s:?}");
    }
    assert_eq!(refused(store.set_current(main).expect_err("recovered")), RunRefused::Aborted { run: main });

    let s = store.straighten(main).expect("straighten").expect("a backfill run");
    assert!(state(&store, s.run).recovered, "recovered stays recovered");
    assert_eq!(refused(store.set_current(s.run).expect_err("recovered")), RunRefused::Aborted { run: s.run });
    store.put(s.run, &s.events, None, Aborted::Allow).expect("allowed");
    let again = store.straighten(main).expect("straighten").expect("a backfill run");
    assert_eq!((again.run, again.written), (s.run, false), "the recovered result is a completed straighten");
}

#[test]
fn lookups_in_a_map_of_one_stretch_per_item_hold_a_bounded_number_of_bytes() {
    // a few origin chunks, not both whole maps
    const BUDGET: usize = 512 << 10;
    let root = tempfile::tempdir().expect("scratch");
    let store_options = StoreOptions { origin_cache_bytes_max: BUDGET, ..StoreOptions::deterministic() };
    let store = Store::open(&common::project_path(root.path()), store_options).expect("open");
    // the run's items, then late ones between each two of them: the run and its backfill run alternate
    let n = 10_000i64;
    let items: Vec<(i64, i64)> = (0..n).map(|k| (k * 20, k * 20 + 1)).chain((0..n).map(|k| (k * 20 + 10, k * 20 + 11))).collect();
    let w = begin_with(&store, &common::run_record(1), options(256, 1), &items);
    let main = w.id();
    let done = w.close(CloseAs::Closed).expect("close");
    let backfill = done.backfill.as_ref().expect("a backfill run").id;
    let before: Vec<_> = [main, backfill].into_iter().flat_map(|run| refs_of(root.path(), run)).collect();
    let s = store.straighten(main).expect("straighten").expect("a backfill run");

    let scratch = eventfull_store::layout::files_dir(&common::project_path(root.path())).join(eventfull_store::origin::SCRATCH_DIR);
    assert!(
        !scratch.join(eventfull_store::layout::run_name(&s.run)).exists(),
        "the sort's scratch folder is gone"
    );
    let r = at(root.path(), s.run).open(ReadMode::Prefix).expect("open");
    for map in [s.origins[0], s.origins_by_source[0]] {
        // the last few late ones still fit the run's open chunk
        let stretches = r.events.items(map, None).expect("origin items").items.len();
        assert!(stretches > 2 * n as usize - 512, "one stretch per item: {stretches}");
    }
    let largest = r
        .events
        .chunks(s.origins[0])
        .iter()
        .chain(r.events.chunks(s.origins_by_source[0]))
        .map(|c| c.count)
        .max();
    let one_chunk = largest.expect("chunks") as usize * std::mem::size_of::<eventfull_core::OriginStretch>() + 256;
    assert!(one_chunk < BUDGET, "{one_chunk} bytes in one chunk");
    assert!(
        2 * 2 * n as usize * std::mem::size_of::<eventfull_core::OriginStretch>() > 3 * BUDGET,
        "maps larger than the budget"
    );
    let after: BTreeMap<u64, Item> = refs_of(root.path(), s.run).into_iter().map(|(r, v)| (r.ordinal, v)).collect();
    for (i, (r, item)) in before.iter().enumerate().step_by(7) {
        let to = store.item_straightened(*r).expect("resolve").expect("every item has its place");
        assert_eq!(after.get(&to.ordinal), Some(item), "{r:?}: the same item");
        assert_eq!(store.item_origin(to).expect("origin"), Some(*r), "and back");
        assert!(store.origin_cache_bytes() <= BUDGET, "{i}: {} bytes held", store.origin_cache_bytes());
    }
}

#[test]
fn a_lookup_in_a_straightened_run_with_lost_chunks_names_the_run() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path(), 1);
    let n = 5_000i64;
    let items: Vec<(i64, i64)> = (0..n).map(|k| (k * 20, k * 20 + 1)).chain((0..n).map(|k| (k * 20 + 10, k * 20 + 11))).collect();
    let w = begin_with(&store, &common::run_record(1), options(256, 1), &items);
    let main = w.id();
    let done = w.close(CloseAs::Closed).expect("close");
    let backfill = done.backfill.as_ref().expect("a backfill run").id;
    let late = *refs_of(root.path(), backfill).last().map(|(r, _)| r).expect("late items");
    let s = store.straighten(main).expect("straighten").expect("a backfill run");
    let last = eventfull_core::ItemRef { run: s.run, track: track_id(), ordinal: 2 * n as u64 - 1 };
    assert!(store.item_origin(last).expect("origin").is_some());
    store.close().expect("close");

    // the second half of the straightened run's origin map is lost: its chunks don't read
    let path = common::project_path(root.path());
    let r = at(root.path(), s.run).open(ReadMode::Prefix).expect("open");
    let chunks = r.events.chunks(s.origins[0]);
    let lost: Vec<std::ops::Range<usize>> = chunks
        .iter()
        .skip(chunks.len() / 2)
        .map(|c| {
            let start = usize::try_from(c.offset).expect("small");
            start..start + c.len as usize
        })
        .collect();
    drop(r);
    let mut bytes = std::fs::read(&path).expect("read");
    for span in lost {
        bytes[span].fill(0);
    }
    std::fs::write(&path, &bytes).expect("trash");
    let store = open(root.path(), 2);
    let not_whole = |e: StoreError| matches!(refused(e), RunRefused::NotWhole { run, .. } if run == s.run);
    assert!(not_whole(store.item_origin(last).expect_err("not whole")), "not 'no such item'");
    assert!(not_whole(store.item_straightened(late).expect_err("not whole")));
}

#[test]
fn a_run_whose_first_clock_counts_no_data_is_straightened() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path(), 1);
    let mut w = common::W::new(store.begin_run(&common::run_record(3), options(4, 1)).expect("begin"));
    // clock 1 counts nothing: the files define clock 2 only
    w.add_clock(&common::clock(common::DEV, "dev")).expect("clock");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&common::track(1, 2, "rx", "a", SPANS)).expect("track");
    for (i, s) in [10i64, 20, 30, 40, 50, 60, 5, 70].iter().enumerate() {
        w.push(1, Tick(*s), Tick(*s), 0, &(i as u32).to_le_bytes()).expect("push");
    }
    let main = w.id();
    w.close(CloseAs::Closed).expect("close");
    store.set_current(main).expect("current");
    let want = timeline_items(&store);
    let s = store.straighten(main).expect("straighten").expect("there was a backfill run");
    store.set_current(s.run).expect("current");
    assert_eq!(timeline_items(&store), want);
}

#[test]
fn a_straightened_run_keeps_a_state_track_as_puts() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path(), 1);
    // a late item makes a backfill run
    let mut w = begin(&store, &common::run_record(3), &[(10, 11), (20, 21), (30, 31), (40, 41), (50, 51), (5, 6)]);
    w.add_events_track(&common::state_track()).expect("state track");
    for (t, p) in [(12, b"a"), (35, b"b")] {
        w.push(2, Tick(t), Tick(t), 0, p).expect("put");
    }
    let main = w.id();
    let done = w.close(CloseAs::Closed).expect("close");
    assert!(done.backfill.is_some(), "a backfill run");
    let s = store.straighten(main).expect("straighten").expect("there was a backfill run");
    assert!(s.events.contains(&common::state_id()));
    let r = at(root.path(), s.run).open(ReadMode::Prefix).expect("open");
    let def = r.events.described().track_by_id(common::state_id()).expect("the state track");
    assert!(def.repeat.state().is_some(), "a state track in the new run");
    let want = [(12, b"a".to_vec()), (35, b"b".to_vec())];
    assert_eq!(common::starts_payloads(&r.events.items(common::state_id(), None).expect("items").items), want);
    assert!(r.events.chunks(common::state_id()).is_empty(), "puts, no chunk");
    assert_eq!(
        r.events.state_at(common::state_id(), Tick(40)).and_then(common::whole).map(|i| i.payload),
        Some(b"b".to_vec())
    );
}
