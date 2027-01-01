//! Unsaved runs ([Storage::Unsaved]): read like any run, nothing of them in the project file, bounded alone and
//! together with the oldest dropped and counted, saved whole into a file in the project's folder of files or discarded.

use std::path::Path;

use eventfull_core::{EventsDef, RunId, TouchedTracks};
use eventfull_store::{
    Aborted, Change, CloseAs, HoleWhy, MEMORY_BYTES_MIN, RunOptions, RunRefused, Storage, Store, StoreError, StoreOptions, StoreWriter,
    UNSAVED_BYTES_DEFAULT,
};
use eventfull_time::Tick;

use crate::common::{self, HOST, W};
use crate::live::track_id;

/// The run options of the tests' unsaved runs: chunks of 4 items, kept by `storage`.
pub(crate) fn options(storage: Storage) -> RunOptions {
    RunOptions { storage, ..crate::live::options(4, 0) }
}

/// Run `seed` begun in `store` as `storage` says, with the events track of [track_id], shown whole.
pub(crate) fn begin(store: &Store, seed: u64, storage: Storage) -> W<StoreWriter> {
    let mut w = W::new(store.begin_run(&common::run_record(seed), options(storage)).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let def = common::track(1, 1, "rx", "a", EventsDef { ends: eventfull_core::Ends::Instants, flags: true });
    w.add_events_track(&def).expect("track");
    store.set_current(w.id()).expect("shown");
    w
}

/// Push items at `starts` with payloads of `bytes` bytes, then seal.
pub(crate) fn push(w: &mut W<StoreWriter>, starts: impl IntoIterator<Item = i64>, bytes: usize) {
    for t in starts {
        let fill = u8::try_from(t % 251).expect("small");
        w.push(1, Tick(t), Tick(t), 0, &vec![fill; bytes]).expect("push");
    }
    w.seal_all().expect("seal");
}

/// The starts of the items `store`'s timeline shows on [track_id], and its holes' causes; none without the track.
pub(crate) fn shown(store: &Store) -> (Vec<i64>, Vec<HoleWhy>) {
    let t = store.timeline().expect("timeline");
    let Ok(track) = t.track(track_id()) else {
        return (Vec::new(), Vec::new());
    };
    let read = track.items(None).expect("items");
    (read.items.iter().map(|i| i.start).collect(), read.holes.iter().map(|h| h.why).collect())
}

/// Why the store refused a call on its runs; None when it did not, or for another reason.
pub(crate) fn run_refused<T>(r: Result<T, StoreError>) -> Option<RunRefused> {
    match r {
        Err(StoreError::Runs(why)) => Some(why),
        _ => None,
    }
}

/// A file store under `root`.
pub(crate) fn file_store(root: &Path) -> Store {
    Store::open(&common::project_path(root), StoreOptions::deterministic()).expect("open")
}

#[test]
fn an_unsaved_run_reads_as_any_run_and_leaves_the_project_file_alone() {
    let root = tempfile::tempdir().expect("scratch");
    let store = file_store(root.path());
    let path = common::project_path(root.path());
    let mut w = begin(&store, 1, Storage::unsaved());
    let run = w.id();
    push(&mut w, (0..40).map(|i| i * 3), 8);
    assert!(store.is_unsaved(run), "marked unsaved");
    assert_eq!(store.unsaved_runs().into_iter().collect::<Vec<_>>(), [run]);
    assert_eq!(shown(&store).0, (0..40).map(|i| i * 3).collect::<Vec<_>>(), "read through the timeline");
    assert_eq!(store.run_record(run).expect("record"), common::run_record(1));
    assert!(store.project().state().runs.is_empty(), "the project's entries don't name it");
    w.close(CloseAs::Closed).expect("close");
    assert_eq!(shown(&store).0.len(), 40, "read after its close");
    store.close().expect("close the store");

    let again = Store::open(&path, StoreOptions::deterministic()).expect("reopen");
    assert!(again.project().state().runs.is_empty(), "nothing of it was written");
    assert!(!again.is_unsaved(run));
    assert_eq!(shown(&again), (vec![], vec![]), "lost with the store's close");
    again.close().expect("close");
}

#[test]
fn a_saved_run_keeps_its_id_items_and_times_and_goes_on_in_its_file() {
    let root = tempfile::tempdir().expect("scratch");
    let store = file_store(root.path());
    let mut w = begin(&store, 2, Storage::unsaved());
    let run = w.id();
    push(&mut w, 0..20, 8);
    let began = store.run_state(run).expect("its state").began;
    let attached = store.save_run(run).expect("save");
    assert_eq!(attached.runs, [(run, vec![track_id()])], "put as its memory project put it");
    assert!(!store.is_unsaved(run), "saved");
    assert!(
        root.path()
            .join("p.files")
            .join(eventfull_store::layout::saved_run_file(Path::new(""), run))
            .is_file()
    );
    push(&mut w, 20..50, 8);
    assert_eq!(shown(&store).0, (0..50).collect::<Vec<_>>(), "what it held, then everything after");
    w.close(CloseAs::Closed).expect("close");
    store.close().expect("close the store");

    let again = file_store(root.path());
    assert_eq!(shown(&again), ((0..50).collect(), vec![]), "read back whole from its file");
    let state = again.run_state(run).expect("the run, by its id");
    assert_eq!((state.began, state.closes), (began, 1), "began when it began, closed once");
    assert_eq!(again.run_record(run).expect("record"), common::run_record(2));
    again.close().expect("close");
}

/// A view that looked between a run's track and its put shows the track's layer from the put on, not from the run's
/// close: a run may be written for hours (CORE-203).
#[test]
fn a_put_of_a_run_still_written_is_heard() {
    let root = tempfile::tempdir().expect("scratch");
    let store = file_store(root.path());
    let w = begin(&store, 5, Storage::unsaved());
    let mut sub = store.subscribe();
    sub.take();
    let version = store.project().version();
    store.set_current(w.id()).expect("shown");
    let heard = sub.take();
    let tracks: TouchedTracks = [track_id()].into_iter().collect();
    assert_eq!(heard, [Change::Project { version, tracks }], "the put, the project file's version as it was");
    assert_eq!(sub.take(), [], "heard once");
    drop(w);
    store.close().expect("close");
}

#[test]
fn a_discarded_run_leaves_nothing() {
    let root = tempfile::tempdir().expect("scratch");
    let store = file_store(root.path());
    let mut w = begin(&store, 3, Storage::unsaved());
    let run = w.id();
    push(&mut w, 0..10, 8);
    assert_eq!(run_refused(store.discard_run(run)), Some(RunRefused::Writing { run }), "not while written");
    let W { w, events, series, .. } = w;
    drop((events, series));
    let mut sub = store.subscribe();
    sub.take();
    let version = store.project().version();
    w.discard().expect("discard");
    let heard = sub.take();
    let tracks: TouchedTracks = [track_id()].into_iter().collect();
    assert!(heard.contains(&Change::Project { version, tracks }), "a subscription hears the discard: {heard:?}");
    assert!(!store.is_unsaved(run));
    assert!(store.unsaved_runs().is_empty());
    assert_eq!(shown(&store), (vec![], vec![]));
    assert!(store.run_state(run).is_none(), "the store knows it no more");
    assert_eq!(run_refused(store.discard_run(run)), Some(RunRefused::NotUnsaved { run }));
    assert_eq!(store.unsaved_total().expect("total").0, 0, "its memory let go");
    store.close().expect("close");
}

/// Push until run `w` lost a piece to a bound; the items pushed.
fn fill_until_dropped(store: &Store, w: &mut W<StoreWriter>) -> i64 {
    let mut t = 0;
    while store.unsaved_held(w.id()).expect("held").dropped_pieces == 0 {
        assert!(t < 1_000_000, "nothing dropped after {t} items");
        push(w, t..t + 256, 512);
        t += 256;
    }
    t
}

#[test]
fn the_runs_bound_drops_its_oldest_counted_exactly_and_read_as_holes() {
    let store = Store::memory(StoreOptions::deterministic(), eventfull_store::MemoryBound::dropping(MEMORY_BYTES_MIN)).expect("memory");
    let mut w = begin(&store, 4, Storage::Unsaved { bytes_max: MEMORY_BYTES_MIN });
    let run = w.id();
    let pushed = u64::try_from(fill_until_dropped(&store, &mut w)).expect("pushed");
    let held = store.unsaved_held(run).expect("held");
    let (starts, holes) = shown(&store);
    let dropped = held.tracks.get(&track_id()).expect("the track lost items");
    let kept = u64::try_from(starts.len()).expect("kept");
    assert_eq!(dropped.items + kept, pushed, "what is gone is counted exactly: {held:?}");
    let first = i64::try_from(pushed - kept).expect("first kept");
    assert_eq!(
        starts,
        (first..first + i64::try_from(kept).expect("kept")).collect::<Vec<_>>(),
        "the newest stay, in order"
    );
    assert!(matches!(holes[..], [HoleWhy::Evicted(e)] if e.bytes_max.get() == MEMORY_BYTES_MIN), "{holes:?}");
    assert!(!store.evicted(run, track_id()).is_empty(), "listed as evicted");
    w.close(CloseAs::Closed).expect("close");
}

#[test]
fn a_lower_bound_drops_at_once_and_a_near_bound_is_flagged() {
    let store = Store::memory(StoreOptions::deterministic(), eventfull_store::MemoryBound::dropping(MEMORY_BYTES_MIN)).expect("memory");
    let mut w = begin(&store, 5, Storage::Unsaved { bytes_max: 8 * MEMORY_BYTES_MIN });
    let run = w.id();
    let mut t = 0;
    while store.unsaved_held(run).expect("held").bytes < 3 * MEMORY_BYTES_MIN {
        push(&mut w, t..t + 256, 512);
        t += 256;
    }
    let before = store.unsaved_held(run).expect("held");
    assert!(!before.near_limit, "{before:?}");
    assert_eq!(before.dropped_pieces, 0);
    let small = store.set_unsaved_bytes_max(run, MEMORY_BYTES_MIN - 1);
    assert!(
        matches!(small, Err(StoreError::Refused(eventfull_store::Refused::MemoryBoundTooSmall { bytes_max })) if bytes_max == MEMORY_BYTES_MIN - 1),
        "{small:?}"
    );
    store.set_unsaved_bytes_max(run, 2 * MEMORY_BYTES_MIN).expect("lower");
    let after = store.unsaved_held(run).expect("held");
    assert!(after.dropped_pieces > 0, "dropped at once: {after:?}");
    assert!(after.bytes <= 2 * MEMORY_BYTES_MIN, "{after:?}");
    assert_eq!(after.bytes_max, 2 * MEMORY_BYTES_MIN);
    let mut near = after.clone();
    while !near.near_limit {
        assert!(near.bytes * 10 < 2 * MEMORY_BYTES_MIN * 8, "past 80 percent and not flagged: {near:?}");
        push(&mut w, t..t + 64, 512);
        t += 64;
        near = store.unsaved_held(run).expect("held");
    }
    assert!(near.bytes * 10 >= 2 * MEMORY_BYTES_MIN * 8, "flagged past 80 percent alone: {near:?}");
    w.close(CloseAs::Closed).expect("close");
}

#[test]
fn the_total_bound_takes_from_the_run_begun_first() {
    let options = StoreOptions {
        unsaved_bytes_max: 2 * MEMORY_BYTES_MIN,
        ..StoreOptions::deterministic()
    };
    let store = Store::memory(options, eventfull_store::MemoryBound::dropping(MEMORY_BYTES_MIN)).expect("memory");
    let mut first = begin(&store, 6, Storage::Unsaved { bytes_max: UNSAVED_BYTES_DEFAULT });
    let mut t = 0;
    while store.unsaved_held(first.id()).expect("held").bytes < MEMORY_BYTES_MIN + MEMORY_BYTES_MIN / 2 {
        push(&mut first, t..t + 256, 512);
        t += 256;
    }
    first.close(CloseAs::Closed).expect("close");
    let mut second = begin(&store, 7, Storage::Unsaved { bytes_max: UNSAVED_BYTES_DEFAULT });
    let ids: Vec<RunId> = store.unsaved_runs().into_iter().collect();
    assert_eq!(ids.len(), 2);
    let first_id = common_first(&store, &second);
    let mut u = 0;
    while store.unsaved_held(first_id).expect("held").dropped_pieces == 0 {
        assert!(u < 1_000_000, "the first run lost nothing");
        push(&mut second, u..u + 256, 512);
        u += 256;
    }
    assert_eq!(store.unsaved_held(second.id()).expect("held").dropped_pieces, 0, "the newer run keeps its pieces");
    let (held, max) = store.unsaved_total().expect("total");
    assert_eq!(max, 2 * MEMORY_BYTES_MIN);
    assert!(held <= max + MEMORY_BYTES_MIN, "within the bound but for pieces being written: {held}");
    second.close(CloseAs::Closed).expect("close");
}

/// The unsaved run of `store` other than `w`'s.
fn common_first(store: &Store, w: &W<StoreWriter>) -> RunId {
    store.unsaved_runs().into_iter().find(|r| *r != w.id()).expect("another unsaved run")
}

#[test]
fn a_saved_run_may_not_read_an_unsaved_one() {
    let root = tempfile::tempdir().expect("scratch");
    let store = file_store(root.path());
    let mut input = begin(&store, 8, Storage::unsaved());
    let input_id = input.id();
    push(&mut input, 0..4, 8);
    let mut record = common::run_record(9);
    record
        .inputs
        .push(eventfull_core::InputReadOwned { run: input_id, tracks: vec![], last_close: None });
    let refused = run_refused(store.begin_run(&record, options(Storage::Saved)));
    assert_eq!(refused, Some(RunRefused::Unsaved { run: input_id }), "names the unsaved input");
    let reader = store.begin_run(&record, options(Storage::unsaved())).expect("an unsaved run reads it");
    let reader_id = reader.id();
    assert_eq!(run_refused(store.save_run(reader_id)), Some(RunRefused::Unsaved { run: input_id }));
    store.save_run(input_id).expect("save the input");
    store.save_run(reader_id).expect("then the run reading it");
    drop(reader);
    input.close(CloseAs::Closed).expect("close");
    store.close().expect("close");
}

#[test]
fn a_run_saved_after_its_bound_dropped_keeps_what_it_held_and_reopens() {
    let root = tempfile::tempdir().expect("scratch");
    let store = file_store(root.path());
    let mut w = begin(&store, 10, Storage::Unsaved { bytes_max: MEMORY_BYTES_MIN });
    let run = w.id();
    let pushed = fill_until_dropped(&store, &mut w);
    assert_eq!(store.run_record(run).expect("its record, its first piece gone"), common::run_record(10));
    let dropped = store.unsaved_held(run).expect("held").tracks.get(&track_id()).expect("the track lost items").items;
    store.save_run(run).expect("save");
    push(&mut w, pushed..pushed + 8, 512);
    let first = i64::try_from(dropped).expect("dropped");
    assert_eq!(shown(&store).0, (first..pushed + 8).collect::<Vec<_>>(), "what it held, then everything after");
    w.close(CloseAs::Closed).expect("close");
    store.close().expect("close the store");

    let again = file_store(root.path());
    let (starts, holes) = shown(&again);
    assert_eq!(starts, (first..pushed + 8).collect::<Vec<_>>(), "read back from its file");
    assert!(holes.iter().all(|h| matches!(h, HoleWhy::Evicted(_))), "{holes:?}");
    assert_eq!(again.run_record(run).expect("record"), common::run_record(10));
    again.close().expect("close");
}

/// The starts of the items of run `run` on [track_id].
fn starts_of(store: &Store, run: RunId) -> Vec<i64> {
    let r = store.read_run(run).expect("read");
    r.chain_of(track_id())
        .items(track_id(), None)
        .expect("items")
        .items
        .iter()
        .map(|i| i.start)
        .collect()
}

/// A memory store spilled to a file saves an unsaved run beside it, as a file store does; the file reopens with both
/// runs, the one kept and the one saved.
#[test]
fn a_spilled_memory_store_saves_an_unsaved_run_beside_its_file() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::memory(StoreOptions::deterministic(), eventfull_store::MemoryBound::keeping(1 << 30, 1 << 29)).expect("memory");
    let mut kept = begin(&store, 11, Storage::default());
    let mut unsaved = begin(&store, 12, Storage::unsaved());
    let (k, u) = (kept.id(), unsaved.id());
    push(&mut kept, 0..20, 8);
    push(&mut unsaved, 100..120, 8);
    match store.save_run(u) {
        Err(StoreError::Refused(eventfull_store::Refused::InMemory { .. })) => {}
        other => panic!("a memory store not spilled has no file to save beside: {other:?}"),
    }
    let spilled = root.path().join("session.wwt");
    store.spill(&spilled).expect("spill");
    let attached = store.save_run(u).expect("save");
    assert_eq!(attached.runs, [(u, vec![track_id()])], "put as its memory project put it");
    assert!(!store.is_unsaved(u), "saved");
    assert!(
        root.path()
            .join("session.files")
            .join(eventfull_store::layout::saved_run_file(Path::new(""), u))
            .is_file(),
        "saved into the folder beside the spilled file"
    );
    assert!(!attached.path.starts_with('/'), "recorded relative to the project: {}", attached.path);
    push(&mut unsaved, 120..130, 8);
    kept.close(CloseAs::Closed).expect("close");
    unsaved.close(CloseAs::Closed).expect("close");
    store.close().expect("close the store");

    let again = Store::open(&spilled, StoreOptions::deterministic()).expect("reopen");
    assert_eq!(starts_of(&again, k), (0..20).collect::<Vec<_>>(), "the kept run");
    assert_eq!(starts_of(&again, u), (100..130).collect::<Vec<_>>(), "the saved run, then what came after");
    again.close().expect("close");
}

/// The seeds of the run records the layer order tests sweep: they make ids in either order.
const SEEDS: core::ops::Range<u64> = 100..116;

/// Run `seed` begun unsaved in `store` with the events track of [track_id], put over `from..to` on the host clock.
fn placed(store: &Store, seed: u64, (from, to): (i64, i64)) -> RunId {
    let mut w = W::new(store.begin_run(&common::run_record(seed), options(Storage::unsaved())).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let def = common::track(1, 1, "rx", "a", EventsDef { ends: eventfull_core::Ends::Instants, flags: true });
    w.add_events_track(&def).expect("track");
    push(&mut w, [from], 8);
    let range = crate::overlay::on_host(from, to);
    store.put(w.id(), &[track_id()], Some(range), Aborted::Refuse).expect("a ranged put");
    let id = w.id();
    w.close(CloseAs::Closed).expect("close");
    id
}

/// The runs `store` shows over [track_id], lowest first.
fn layers(store: &Store) -> Vec<RunId> {
    store.layers(track_id()).iter().map(|l| l.run).collect()
}

#[test]
fn unsaved_runs_lie_by_where_they_are_placed_whatever_their_ids() {
    for seed in SEEDS {
        let root = tempfile::tempdir().expect("scratch");
        let store = file_store(root.path());
        let later = placed(&store, seed, (10, 20));
        let earlier = placed(&store, seed + 100, (0, 10));
        let last = placed(&store, seed + 200, (20, 30));
        assert_eq!(layers(&store), [earlier, later, last], "by placement, seed {seed}");
        store.close().expect("close the store");
    }
}

#[test]
fn unsaved_runs_placed_together_lie_in_the_order_they_were_begun_whatever_their_ids() {
    for seed in SEEDS {
        let root = tempfile::tempdir().expect("scratch");
        let store = file_store(root.path());
        let first = placed(&store, seed, (0, 10));
        let second = placed(&store, seed + 100, (0, 10));
        assert_eq!(layers(&store), [first, second], "by the order begun, seed {seed}");
        assert_eq!(store.unsaved_tracks().get(&track_id()), Some(&second), "the top one names the lane");
        store.close().expect("close the store");
    }
}

/// A result kept in RAM has a project of its own, whose places do not compare with the store's: it is stale only once its
/// input goes on after it ended. Saved, it is known in the next open as well; taken to another store, there too.
#[test]
fn an_unsaved_result_is_stale_only_once_its_input_goes_on_without_it() {
    use crate::timeline::{begin_derived, derived_record, whys};
    let root = tempfile::tempdir().expect("scratch");
    let store = file_store(root.path());
    let mut input = begin(&store, 1, Storage::default());
    push(&mut input, 0..4, 8);
    input.seal_all().expect("seal");
    let (from, rec) = (input.id(), |seed| derived_record(seed, input.id(), &[None], "rx"));
    let follows = begin_derived(&store, (&rec(2), Storage::unsaved()), "follows");
    let early = begin_derived(&store, (&rec(3), Storage::unsaved()), "early");
    let (follows_id, early_id) = (follows.id(), early.id());
    store.set_current(follows_id).expect("current");
    store.set_current(early_id).expect("current");
    assert_eq!((whys(&store, "follows"), whys(&store, "early")), (vec![], vec![]), "both read on");
    early.close(CloseAs::Closed).expect("close");
    assert_eq!(whys(&store, "early"), [], "its input is open and holds no more");
    push(&mut input, 10..14, 8);
    input.close(CloseAs::Closed).expect("close");
    follows.close(CloseAs::Closed).expect("close");
    let after = begin_derived(&store, (&derived_record(4, from, &[None], "rx"), Storage::unsaved()), "after");
    store.set_current(after.id()).expect("current");
    after.close(CloseAs::Closed).expect("close");
    let all = |store: &Store| [whys(store, "follows"), whys(store, "early"), whys(store, "after")];
    assert_eq!(all(&store), [vec![], vec![eventfull_store::Stale::Grew], vec![]]);

    store.save_run(follows_id).expect("save");
    assert_eq!(whys(&store, "follows"), [], "saved");
    let taken = store.take_unsaved();
    store.close().expect("close the store");
    let again = file_store(root.path());
    again.adopt_unsaved(taken).expect("adopt");
    assert_eq!(all(&again), [vec![], vec![eventfull_store::Stale::Grew], vec![]], "in the next open");
    again.close().expect("close");
}
