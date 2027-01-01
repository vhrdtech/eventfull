//! A run and its late items read as one track ([JoinedReads]): how far a call reads, what is said of late items that do not
//! read or are too many, and names that stay over a close and a reopen (CORE-278).

use eventfull_core::{Ends, EventsDef, RunId, TrackId};
use eventfull_store::files::MovedFiles;
use eventfull_store::{
    Aborted, CloseAs, EventsOptions, Follow, JoinedReads, LATE_ITEMS_FRAME_MAX, LateRead, LateSeen, RunOptions, Segment, Store, StoreError,
    StoreOptions, StoreWriter,
};
use eventfull_time::{Tick, TickSpan};

use crate::common::{self, W, keyed_id, keyed_track, on_both, state_id, state_track};
use crate::live::{options, track_id};

const DEF: EventsDef = EventsDef { ends: Ends::Instants, flags: true };

/// (run, ordinal, start) of each item in the order given.
type Names = Vec<(RunId, u64, i64)>;

fn span(a: i64, b: i64) -> TickSpan {
    TickSpan::new(Tick(a), Tick(b)).expect("ordered")
}

fn begin(store: &Store, o: RunOptions) -> W<StoreWriter> {
    begin_as(store, o, DEF)
}

fn begin_as(store: &Store, o: RunOptions, def: EventsDef) -> W<StoreWriter> {
    let mut w = W::new(store.begin_run(&common::run_record(1), o).expect("begin"));
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    w.add_events_track(&common::track(1, 1, "rx", "a", def)).expect("track");
    w
}

fn push(w: &mut W<StoreWriter>, starts: impl IntoIterator<Item = i64>) {
    for s in starts {
        w.push(1, Tick(s), Tick(s), 1, &s.to_le_bytes()).expect("push");
    }
}

/// `n` items every 100 ticks, then the late ones: chunks of 4 that lie one after another, a thousand ticks each.
fn with_late(store: &Store, n: i64, late_chunks: i64) -> W<StoreWriter> {
    let mut w = begin(store, options(4, 0));
    push(&mut w, (0..n).map(|i| i * 100));
    for c in 0..late_chunks {
        push(&mut w, [10, 210, 410, 610].map(|t| c * 1000 + t));
    }
    w
}

fn names(reads: &JoinedReads<'_>) -> Names {
    let named = |t: Result<eventfull_store::ItemTimes, StoreError>| {
        let t = t.expect("times");
        let (run, ordinal) = reads.item(t.ordinal).expect("a name").expect("an item");
        assert_eq!(reads.place_of(run, ordinal).expect("a place"), Some(t.ordinal));
        (run, ordinal, t.start)
    };
    reads.iter_times(0..reads.end()).expect("times").map(named).collect()
}

/// The names of the run's items as they read now: from its snapshot while it is written, else from its files.
fn read(store: &Store, run: RunId) -> Names {
    let snapshot = store.snapshot().expect("a snapshot");
    if let Some(r) = snapshot.runs.get(&run) {
        let own = r.tracks[&track_id()].reads(std::sync::Arc::clone(store.cache())).expect("reads");
        let late = store.late(run, track_id(), LateRead::Whole).expect("late items");
        return names(&JoinedReads::new(run, own, late));
    }
    names(&store.read_joined(run).expect("the run").events(track_id()).expect("reads"))
}

on_both! {
fn names_and_order_stay_over_a_close_and_a_reopen(b) {
    let root = common::At::new(b);
    let store = root.store(StoreOptions::deterministic());
    let mut w = with_late(&store, 40, 3);
    // equal starts: the run's own first, then the late ones as they came
    push(&mut w, [500, 500]);
    let run = w.id();
    w.seal_all().expect("sealed");
    let live = read(&store, run);
    assert_eq!(live.len(), 54);
    assert!(live.is_sorted_by_key(|n| n.2), "in order of time: {live:?}");
    let at_500: Vec<bool> = live.iter().filter(|n| n.2 == 500).map(|n| n.0 == run).collect();
    assert_eq!(at_500, [true, false, false]);
    w.close(CloseAs::Closed).expect("closed");
    assert_eq!(read(&store, run), live, "closed");

    let mut w = store.reopen(run, options(4, 0)).expect("reopened");
    assert_eq!(read(&store, run), live, "reopened");
    let number = w.track_number(track_id()).expect("the track");
    let mut h = w.events(number).expect("its handle");
    for s in [5000, 25, 5100] {
        h.push(Tick(s), Tick(s), 1, b"again").expect("push");
    }
    drop(h);
    let kept = |all: Names| all.into_iter().filter(|n| live.contains(n)).collect::<Vec<_>>();
    let more = read(&store, run);
    assert_eq!((more.len(), kept(more)), (57, live.clone()), "written on");
    w.close(CloseAs::Closed).expect("closed");
    let last = read(&store, run);
    assert_eq!((last.len(), kept(last)), (57, live), "closed again");
}
}

on_both! {
/// A late item at the left edge of a view keeps its place where items of the run before it end before the view: no segment
/// gives those, and they count all the same.
fn a_late_item_keeps_its_place_past_items_a_view_leaves_out(b) {
    let root = common::At::new(b);
    let store = root.store(StoreOptions::deterministic());
    let mut w = begin_as(&store, options(4, 0), EventsDef { ends: Ends::Spans, flags: true });
    // the first reaches into the view, the two after it do not
    for (start, end) in [(0, 1000), (0, 0), (100, 110), (5000, 5010)] {
        w.push(1, Tick(start), Tick(end), 1, b"own").expect("push");
    }
    for (start, end) in [(0, 900), (150, 900), (520, 530)] {
        w.push(1, Tick(start), Tick(end), 1, b"late").expect("push");
    }
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    let joined = store.read_joined(run).expect("the run");
    let reads = joined.events(track_id()).expect("reads");
    for (view, want) in [(span(500, 600), &[(0, 0), (2, 0), (4, 150), (5, 520)][..]), (span(510, 510), &[(0, 0), (2, 0), (4, 150)])] {
        let segments = reads.segments(view, 1).expect("segments").map(|s| s.expect("a segment"));
        let given: Vec<(u64, i64)> = segments.map(|s| (s.ordinals().start, s.start())).collect();
        assert_eq!(given, want, "{view:?}");
        for (place, start) in given {
            assert_eq!(reads.start(place).expect("a start"), Some(start), "place {place}");
        }
    }
}
}

on_both! {
fn a_call_reads_the_chunks_in_view_first_and_counts_the_rest(b) {
    let root = common::At::new(b);
    let store = root.store(StoreOptions::deterministic());
    let w = with_late(&store, 101, 10);
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    let some = |max, a, b| {
        store.late(run, track_id(), LateRead::Chunks { max, first: span(a, b) }).expect("late items").expect("some")
    };
    // the chunks from 5000 and 6000 on are in view: one read is not both of them
    let one = some(1, 5000, 6900);
    assert_eq!((one.len(), one.unread(), one.is_whole()), (0, 36, false));
    let both = some(1, 5000, 6900);
    assert_eq!((both.len(), both.unread(), both.is_whole()), (8, 32, false));
    assert_eq!(both.changed_since(one.version()), Some(5010), "from the first of them");
    // joined ones stay while others are read, also when the view moves
    let moved = some(1, 0, 1900);
    assert_eq!((moved.len(), moved.unread()), (8, 28));
    assert_eq!(moved.changed_since(both.version()), None);
    let more = some(1, 0, 1900);
    assert_eq!((more.len(), more.unread()), (16, 24));
    assert_eq!(more.changed_since(both.version()), Some(10), "from the first of the items that came");
    let all = some(100, 0, 1900);
    assert_eq!((all.len(), all.unread(), all.is_whole()), (40, 0, true));
    let again = some(100, 0, 1900);
    assert_eq!((again.version(), again.bytes_read()), (all.version(), all.bytes_read()), "each chunk once");
}
}

on_both! {
fn a_late_item_of_a_run_being_written_changes_what_is_joined_from_its_tick_on(b) {
    let root = common::At::new(b);
    let store = root.store(StoreOptions::deterministic());
    let mut w = with_late(&store, 60, 2);
    let run = w.id();
    let late = || store.late(run, track_id(), LateRead::Whole).expect("late items").expect("some");
    let before = late();
    push(&mut w, [3333]);
    let after = late();
    assert_eq!((before.len(), after.len()), (8, 9));
    assert_eq!(after.changed_since(before.version()), Some(3333));
    // an item in order changes none of them
    push(&mut w, [9000]);
    assert_eq!(late().changed_since(after.version()), None);
}
}

#[test]
fn a_run_without_late_items_has_none() {
    let root = common::At::file();
    let store = root.store(StoreOptions::deterministic());
    let w = with_late(&store, 40, 0);
    let run = w.id();
    let late = || store.late(run, track_id(), LateRead::Whole).expect("read");
    assert!(late().is_none(), "while written");
    w.close(CloseAs::Closed).expect("closed");
    assert!(late().is_none(), "closed");
}

/// The bytes the indexes of late items may take: too few for one track are said with the count of its late items; a track
/// no reader holds makes room for another.
#[test]
fn late_items_past_the_bytes_of_a_store_are_counted_and_not_joined() {
    let root = common::At::file();
    let store = root.store(StoreOptions { late_index_bytes_max: 100, ..StoreOptions::deterministic() });
    let w = with_late(&store, 60, 3);
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    let late = store.late(run, track_id(), LateRead::Whole).expect("read").expect("some");
    assert_eq!((late.too_many(), late.len(), late.is_whole()), (Some(12), 0, false));
    drop(late);
    store.close().expect("closed");

    let store = root.store(StoreOptions { late_index_bytes_max: 1000, ..StoreOptions::deterministic() });
    let second = {
        let mut o = options(4, 0);
        o.nonce = 1;
        let mut w = begin(&store, o);
        push(&mut w, (0..60).map(|i| i * 100));
        push(&mut w, (0..24).map(|i| i * 90 + 1));
        let id = w.id();
        w.close(CloseAs::Closed).expect("closed");
        id
    };
    let of = |run| store.late(run, track_id(), LateRead::Whole).expect("read").expect("some");
    let held = of(run);
    assert_eq!(held.len(), 12);
    assert_eq!(of(second).too_many(), Some(24), "no room beside one a reader holds");
    drop(held);
    assert_eq!((of(second).too_many(), of(second).len()), (None, 24), "one no reader holds goes");
    assert_eq!(of(run).len(), 12, "and is read again");
}

#[test]
fn late_items_in_a_damaged_chunk_are_said() {
    let root = common::At::file();
    let store = root.store(StoreOptions::deterministic());
    let w = with_late(&store, 60, 3);
    let run = w.id();
    let backfill = w.close(CloseAs::Closed).expect("closed").backfill.expect("late items").id;
    let r = store.read_run(backfill).expect("read");
    let c = r.events.chunks(track_id()).expect("its chunks")[1];
    drop(r);
    store.close().expect("closed");
    let path = common::project_path(root.path());
    let mut bytes = std::fs::read(&path).expect("read");
    bytes[usize::try_from(c.offset + u64::from(c.len)).expect("small") - 8] ^= 0x20;
    std::fs::write(&path, bytes).expect("written");

    let store = root.store(StoreOptions::deterministic());
    let joined = store.read_joined(run).expect("the run");
    let reads = joined.events(track_id()).expect("reads");
    let late = reads.late().expect("late items");
    assert_eq!((late.len(), late.unreadable(), late.unread(), late.is_whole()), (8, 4, 0, false));
    let [(at, chunk)] = late.damaged() else {
        panic!("one chunk: {:?}", late.damaged())
    };
    assert_eq!((*at, chunk.items.first, chunk.items.past), (backfill, 4, 8));
    assert_eq!((chunk.first_tick, chunk.last_tick), (1010, 1610));
    assert_eq!(names(&reads).len(), 68, "the others are joined");
}

crate::common::on_both_layouts! {
fn a_backfill_run_that_does_not_read_is_named() {
    let root = common::At::file();
    let store = root.store(StoreOptions::deterministic());
    let mut w = W::new(store.begin_run(&common::run_record(1), options(4, 0)).expect("begin"));
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let own = EventsOptions { chain: crate::common::own_events(), ..EventsOptions::default() };
    let mut h = w.add_events_track_with(&common::track(1, 1, "rx", "a", DEF), own).expect("track");
    for s in (0..20).map(|i| i * 100).chain([10, 20, 30]) {
        h.push(Tick(s), Tick(s), 0, b"x").expect("push");
    }
    drop(h);
    let run = w.id();
    let backfill = w.close(CloseAs::Closed).expect("closed").backfill.expect("late items").id;
    store.close().expect("closed");
    std::fs::remove_file(common::stream_path(root.path(), backfill, track_id())).expect("removed");

    let store = root.store(StoreOptions::deterministic());
    let joined = store.read_joined(run).expect("the run");
    let reads = joined.events(track_id()).expect("reads");
    let late = reads.late().expect("they are not passed over");
    assert_eq!(late.missing().map(|(run, _)| run), Some(backfill));
    assert_eq!((late.len(), late.is_whole(), reads.len()), (0, false, 20));
    store.set_current(run).expect("shown");
    let read = store.timeline().expect("timeline").track(track_id()).expect("track").items(None).expect("items");
    assert_eq!(read.items.len(), 20, "the timeline gives the run's own items too");
}
}

/// Which backfill run a run of tracks `defs` has after `puts`, and the late items the store finds for `track`.
fn late_of_states(track: TrackId, puts: impl Fn(&mut W<StoreWriter>)) -> RunId {
    let root = common::At::file();
    let store = root.store(StoreOptions::deterministic());
    let mut w = W::new(store.begin_run(&common::run_record(1), options(4, 0)).expect("begin"));
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    w.add_events_track(&common::track(1, 1, "rx", "a", DEF)).expect("track");
    w.add_events_track(&state_track()).expect("state");
    w.add_events_track(&keyed_track()).expect("keyed");
    // the events track has a late item, so the run has a backfill run beside the late puts
    push(&mut w, [100, 200, 300, 50]);
    puts(&mut w);
    let run = w.id();
    let late = |store: &Store, of| store.late(run, of, LateRead::Whole).expect("read").map(|l| l.len());
    assert_eq!((late(&store, track), late(&store, track_id())), (None, Some(1)), "while written");
    let done = w.close(CloseAs::Closed).expect("closed");
    assert_eq!((late(&store, track), late(&store, track_id())), (None, Some(1)), "closed");
    let backfill = store.read_run(done.backfill.expect("of the events track").id).expect("read");
    let held = backfill.events.items(track, None).map(|i| i.items.len()).unwrap_or(0);
    assert_eq!(held, 0, "no put in the backfill run");
    let r = store.read_run(run).expect("read");
    if track == state_id() {
        let at = |t| {
            r.events
                .state_at(track, Tick(t))
                .expect("the state reads")
                .and_then(common::whole)
                .map(|i| i.payload)
        };
        assert_eq!([at(70), at(200)], [Some(b"b".to_vec()), Some(b"c".to_vec())]);
    } else {
        let at = |t| r.events.key_at(track, b"k", Tick(t)).expect("the key reads").expect("a keyed track");
        assert_ne!(format!("{:?}", at(20)), format!("{:?}", at(70)), "the late put is in force from its tick on");
    }
    run
}

#[test]
fn a_late_put_of_a_state_stays_in_its_run() {
    late_of_states(state_id(), |w| {
        for (t, p) in [(10, b"a"), (100, b"a"), (50, b"b"), (150, b"c")] {
            w.push(2, Tick(t), Tick(t), 0, p).expect("put");
        }
    });
}

#[test]
fn a_late_put_of_a_key_stays_in_its_run() {
    late_of_states(keyed_id(), |w| {
        let e = w.events.get_mut(&3).expect("the keyed track");
        for (t, v) in [(10, b"1"), (100, b"2"), (50, b"3"), (150, b"4")] {
            e.put_key(Tick(t), b"k", v).expect("put");
        }
    });
}

/// The places, ranks and names of a run's joined reads say the same of each item, and what is still open is not settled.
#[test]
fn places_ranks_and_settled_names_agree() {
    let root = common::At::file();
    let store = root.store(StoreOptions::deterministic());
    // two items of the run and one late one are open at the end
    let mut w = with_late(&store, 42, 2);
    push(&mut w, [3950]);
    let run = w.id();
    let late = store.late(run, track_id(), LateRead::Whole).expect("late items").expect("some");
    let own = store.snapshot().expect("a snapshot").runs[&run].tracks[&track_id()].clone();
    let reads = JoinedReads::new(run, own.reads(std::sync::Arc::clone(store.cache())).expect("reads"), Some(late.clone()));
    let all = names(&reads);
    for (k, (of, ordinal, start)) in all.iter().enumerate() {
        let p = k as u64;
        let (own, ranks) = reads.split(&(p..p + 1)).expect("split");
        if *of == run {
            assert_eq!((own, ranks.is_empty()), (*ordinal..*ordinal + 1, true));
        } else {
            assert_eq!((own.is_empty(), late.named(ranks.start)), (true, Some((*of, *ordinal))));
            assert_eq!(reads.place_of_late(ranks.start).expect("a place"), Some(p));
            assert_eq!(late.start_of(*of, *ordinal).expect("a start"), Some(*start));
            assert_eq!(ranks.start, late.rank_from(*start), "no two start together");
        }
    }
    let open: Vec<i64> = (0..reads.end())
        .filter(|p| reads.settled_item(*p).expect("reads").is_none())
        .map(|p| reads.start(p).expect("reads").expect("held"))
        .collect();
    assert_eq!(open, [3950, 4000, 4100]);
    assert_eq!(reads.settled_end().expect("reads"), reads.place_of(run, 39).expect("reads").expect("held") + 1);
    assert_eq!(reads.place_of_late(late.len()).expect("reads"), None);
}

#[test]
fn a_reader_by_place_is_told_the_first_that_moved() {
    let root = common::At::file();
    let store = root.store(StoreOptions::deterministic());
    let mut w = with_late(&store, 40, 0);
    let run = w.id();
    let mut seen = LateSeen::default();
    let mut moved = |store: &Store| {
        let late = store.late(run, track_id(), LateRead::Whole).expect("late items");
        let own = store.snapshot().expect("a snapshot").runs[&run].tracks[&track_id()].clone();
        let own = own.reads(std::sync::Arc::clone(store.cache())).expect("reads");
        seen.changed_place(&JoinedReads::new(run, own, late)).expect("reads")
    };
    assert_eq!(moved(&store), None);
    push(&mut w, [1050]);
    assert_eq!(moved(&store), Some(0), "the first late item of a track");
    push(&mut w, [2050]);
    assert_eq!(moved(&store), Some(22), "21 of the run and one late item before it");
    push(&mut w, [9000]);
    assert_eq!(moved(&store), None, "one in order moves none");
}

/// More late items than a frame sorts: the frame is given what is joined and how many are left, a thread of the store
/// reads them and raises the subscriptions, and closing the store ends it.
#[test]
fn a_frame_leaves_many_late_items_to_a_thread() {
    let root = common::At::file();
    let store = root.store(StoreOptions::deterministic());
    let count = i64::try_from(LATE_ITEMS_FRAME_MAX).expect("small") + 5000;
    let mut w = begin(&store, options(4096, 0));
    push(&mut w, [0, count * 10]);
    push(&mut w, (0..count).map(|i| i * 10 + 1));
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    let mut changes = store.subscribe();
    let frame = || store.late(run, track_id(), LateRead::Frame(span(0, 1000))).expect("late items").expect("some");
    let first = frame();
    assert_eq!(first.count(), count.cast_unsigned(), "counted before they are read");
    assert!(!first.is_whole());
    let whole = loop {
        let late = frame();
        assert_eq!(late.count(), count.cast_unsigned());
        if late.is_whole() {
            break late;
        }
        changes.wait(std::time::Duration::from_secs(60));
    };
    assert_eq!(whole.len(), count.cast_unsigned());
    drop((first, whole));
    store.close().expect("closed");
}

/// Items of a leaf block of the item tree, and the ticks one spans in [far_with_late].
const LEAF: i64 = 2048;
const BLOCK: i64 = LEAF * 100;
/// Its late items, every 10,000 ticks from 50 on, but for the [LONG] one.
const LATE: i64 = 700;
/// The late item that reaches past the leaf block it starts in, and past the next.
const LONG: (i64, i64) = (5 * BLOCK + 1_030, 7 * BLOCK);

/// A closed run of `steady` items every 100 ticks and [LATE] late ones and the [LONG] one, opened over files that may say that their bytes
/// are not here.
fn far_with_late(steady: i64) -> (tempfile::TempDir, std::sync::Arc<MovedFiles>, Store, RunId) {
    let root = tempfile::tempdir().expect("scratch");
    let near = Store::open(&common::project_path(root.path()), StoreOptions::deterministic()).expect("a store");
    let mut w = begin_as(&near, options(4096, 0), EventsDef { ends: Ends::Spans, flags: true });
    push(&mut w, (0..steady).map(|i| i * 100));
    push(&mut w, (0..LATE).map(|i| i * 10_000 + 50));
    w.push(1, Tick(LONG.0), Tick(LONG.1), 2, b"long").expect("push");
    let run = w.close(CloseAs::Closed).expect("close").id;
    near.put(run, &[track_id()], None, Aborted::Refuse).expect("put");
    near.project().flush().expect("on disk");
    drop(near);
    let shown = std::path::Path::new("/moved");
    let files = MovedFiles::new(shown, root.path(), 1);
    let o = StoreOptions { files: files.clone(), ..StoreOptions::deterministic() };
    let path = shown.join(common::project_path(root.path()).file_name().expect("a name"));
    let far = Store::open_read(&path, o, Follow::OnRefresh).expect("a store");
    (root, files, far, run)
}

/// Over another PC the leaf blocks are given whole with the late items in them, by place, and no chunk of the run is read:
/// not for a bound, nor for the place of a late item that no block takes in. Once the times are here all of it is exact.
#[test]
fn late_items_are_counted_in_the_leaf_blocks_of_another_pc() {
    coarse_with_late(128 * LEAF, LEAF);
}

/// A run too short for an item tree is given by whole chunks, the late items in them all the same.
#[test]
fn late_items_are_counted_in_the_chunks_of_another_pc() {
    coarse_with_late(40 * LEAF, 2 * LEAF);
}

/// Items of a run of `steady`, given in units of `unit` items while their times are not here.
fn coarse_with_late(steady: i64, unit: i64) {
    let (_root, files, far, run) = far_with_late(steady);
    let joined = far.read_joined(run).expect("the run");
    let reads = joined.events(track_id()).expect("reads");
    let all = (steady + LATE + 1) as u64;
    assert_eq!(reads.end(), all);
    let range = span(0, steady * 100);
    let whole = unit as u64 * 100;
    let window = BLOCK as u64 / 4;
    let cut = |leaf_window| -> Vec<Segment> {
        let s = reads.segments_by_leaf(range, window, leaf_window).and_then(Iterator::collect);
        s.expect("segments")
    };
    files.set_far(true);
    let before = reads.own().parses();
    let coarse = cut(2 * whole);
    let ticks: Vec<i64> = (0..100).map(|k| k * (steady + 3)).collect();
    // without an item tree a bound reads its chunk
    let ticks = if unit == LEAF { ticks } else { Vec::new() };
    let bounds: Vec<_> = ticks.iter().map(|t| reads.bounds(*t, u64::MAX).expect("bounds")).collect();
    let lacking = reads.lacking_times(0..all).expect("the chunks");
    // a block behind late items, and the chunks it lies in
    let behind = coarse.get(12).expect("a block").ordinals();
    let of_one = reads.lacking_times(behind.clone()).expect("its chunks");
    drop(reads.bring_times(&of_one).expect("asked for"));
    let (alone, blocks): (Vec<&Segment>, Vec<&Segment>) = coarse.iter().partition(|s| s.count() == 1);
    let [alone] = alone.as_slice() else {
        panic!("one item no block takes in: {alone:?}")
    };
    let named = reads.unplaced(&alone.ordinals()).expect("a name");
    assert_eq!(reads.own().parses(), before, "no chunk of the run is read");

    assert_eq!(coarse.iter().map(Segment::count).sum::<u64>(), all, "every item is counted once");
    assert_eq!(blocks.len() as u64, (steady / unit) as u64, "each block whole");
    assert_eq!((alone.start(), alone.end(), alone.flags()), (LONG.0, LONG.1, Some(2)));
    assert_eq!(lacking.iter().map(|c| c.items.end - c.items.start).sum::<u64>(), all, "{lacking:?}");
    assert!(
        of_one.len() == 1 && of_one[0].items.start <= behind.start && of_one[0].items.end >= behind.end,
        "{behind:?} in {of_one:?}"
    );

    files.set_far(false);
    assert_eq!(reads.lacking_times(0..all).expect("the chunks"), []);
    assert_eq!(cut(2 * whole), cut(window), "the times are here: nothing is coarse");
    exact_as_told(&reads, (&ticks, &bounds), (alone, named), &blocks);
}

/// The times are here now: the exact places agree with the bounds `bounds` of `ticks`, with the name `named` of the item
/// `alone` no block took in, and with the blocks `blocks`, all told before.
fn exact_as_told(
    reads: &JoinedReads<'_>,
    (ticks, bounds): (&[i64], &[std::ops::Range<u64>]),
    (alone, named): (&Segment, Option<(RunId, u64)>),
    blocks: &[&Segment],
) {
    for (t, b) in ticks.iter().zip(bounds) {
        let exact = reads.lower_bound(*t).expect("a bound");
        assert!(b.start <= exact && exact <= b.end, "{exact} of {t} in {b:?}");
    }
    let place = reads.places(span(LONG.0, LONG.0)).expect("its place").start;
    assert!(alone.ordinals().contains(&place), "{place} in {alone:?}");
    assert_eq!(reads.item(place).expect("a name"), named, "the name it had before its place was known");
    for b in blocks {
        let (o, t) = (b.ordinals(), reads.node(b.ordinals()).expect("a node").expect("items"));
        assert_eq!(b.start(), t.first_start);
        assert_eq!(b.count() + u64::from(o.contains(&place)), o.end - o.start, "{b:?}");
    }
}
