//! Pieces that a keep rule takes from between others (CORE-277): a kept stretch stays, all before and behind it goes, and every
//! reader sees holes there, never damage.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::task::Poll;

use eventfull_core::{
    CallOwned, EntryRef, FactRef, HoldKept, KeepRule, KeptSpan, KeptStretchOwned, NamedByOwned, NotKeptWhy, OnKeptFull, RunId,
};
use eventfull_store::{
    CloseAs, CursorHeld, HeldRun, HoleWhy, KeepHoleWhy, KeptBy, OpenItems, Pressure, RunCursor, RunOptions, SeriesChain, Store, StoreError,
    StoreOptions, StoreWriter,
};
use eventfull_time::{Tick, TickSpan};
use exact_units::Bytes;
use ww_tape::{Element, ElementDesc};

use crate::common::{self, W};
use crate::keep_window::{MIB, begin, memory, push, rx_id, set, window};

/// A hole: the numbers of what went, and why.
type Told = ((u64, u64), KeepHoleWhy);

/// Samples by their number.
type Samples = Vec<(u64, i32)>;

/// The ticks of items `from..to`.
fn ticks(from: u64, to: u64) -> TickSpan {
    let tick = |n: u64| Tick(i64::try_from(10 * n).expect("small"));
    TickSpan::new(tick(from), tick(to)).expect("a span")
}

/// Keeps the ticks `span` of [rx].
fn keep(store: &Store, run: RunId, track: eventfull_core::TrackId, span: TickSpan) -> FactRef {
    let kept = store.call(CallOwned::KeptStretch(KeptStretchOwned {
        run,
        spans: vec![KeptSpan { track, span }],
        by: NamedByOwned::Hand,
        item: None,
        why: None,
        instead_of: None,
    }));
    match kept.expect("kept") {
        EntryRef::Fact(at) => at,
        other @ EntryRef::Project(_) => panic!("a fact: {other:?}"),
    }
}

/// The items of [rx] the timeline gives, each with the bytes its number names, and the numbers of each hole with its reason.
fn read(store: &Store) -> (Vec<u64>, Vec<Told>) {
    let (items, holes) = crate::keep_window::read(store);
    let of = |why| match why {
        HoleWhy::Dropped(h) => (h.items, h.why),
        why => panic!("nothing else is missing: {why:?}"),
    };
    (items, holes.into_iter().map(of).collect())
}

/// Checks that every reader of [rx] gives each of the items `0..to` once or tells it gone by the rule, none of them damage: the
/// timeline, the chain opened now, `held` refreshed, a snapshot and a cursor. The holes.
fn every_reader_agrees(store: &Arc<Store>, run: RunId, held: &mut HeldRun, to: u64) -> Vec<Told> {
    let (items, holes) = read(store);
    let gone: BTreeSet<u64> = holes.iter().flat_map(|((a, b), _)| *a..*b).collect();
    let expect: Vec<u64> = (0..to).filter(|n| !gone.contains(n)).collect();
    assert_eq!(items, expect, "every item outside the holes, once: {holes:?}");
    let refreshed = store.refresh_held(held);
    assert!(refreshed.failed.is_none(), "{:?}", refreshed.failed);
    let fresh = store.read_run(run).expect("the run");
    for (which, r) in [("refreshed", &*held), ("opened now", &fresh)] {
        let chain = r.chain_of(rx_id());
        assert_eq!(chain.damage(), [], "{which}");
        let reads = chain.event_reads(rx_id()).expect("reads");
        let all = TickSpan::new(Tick(i64::MIN), Tick(i64::MAX)).expect("a span");
        let count = reads.count(all).expect("a count");
        assert_eq!((count.lost, count.lost_stretches, count.tail_damage_places), (0, 0, 0), "{which}: {count:?}");
        assert_eq!(count.lost_at_ends, [], "{which}");
        let told: BTreeSet<u64> = count.dropped.iter().chain(&count.dropped_between).cloned().flatten().collect();
        assert_eq!(told, gone, "{which}: the chain tells the same holes");
        let sealed: Vec<u64> = chain
            .items(rx_id(), None)
            .expect("items")
            .items
            .iter()
            .map(|i| u64::from_le_bytes(i.payload[..8].try_into().expect("eight")))
            .collect();
        let end = sealed.last().map_or(0, |n| n + 1);
        assert_eq!(sealed, expect.iter().copied().filter(|n| *n < end).collect::<Vec<_>>(), "{which}");
        for n in gone.iter().step_by(701) {
            assert_eq!(reads.get(*n).expect("a read"), None, "{which}: item {n} is gone");
        }
        for n in sealed.iter().step_by(701) {
            let item = reads.get(*n).expect("a read").expect("an item");
            assert_eq!(item.start, 10 * i64::try_from(*n).expect("small"), "{which}");
        }
    }
    if let Some(live) = store.snapshot().expect("a snapshot").runs.get(&run) {
        let track = live.tracks.get(&rx_id()).expect("its track");
        let front = track.dropped().map(|d| d.items);
        let told: BTreeSet<u64> = front.into_iter().chain(track.dropped_between()).flatten().collect();
        assert_eq!(told, gone, "the snapshot tells the same holes");
    }
    cursor_agrees(store, run, &gone);
    holes
}

/// A cursor from the first item on gives each item or says that it was dropped.
fn cursor_agrees(store: &Arc<Store>, run: RunId, gone: &BTreeSet<u64>) {
    let mut cursor = RunCursor::new(Arc::clone(store), run, &[(rx_id(), 0)], Pressure::default()).expect("a cursor");
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    let mut next = 0;
    let mut dropped = BTreeSet::new();
    while let Poll::Ready(given) = cursor.poll_next(&mut cx, OpenItems::Leave) {
        let Some(given) = given.expect("the cursor goes on") else { break };
        assert_eq!(given.items.start, next, "one after the other");
        next = given.items.end;
        match given.what {
            CursorHeld::Dropped => dropped.extend(given.items),
            CursorHeld::Chunk(_) | CursorHeld::Events(_) => {}
            CursorHeld::End => break,
            what => panic!("items {:?}: {what:?}", given.items),
        }
    }
    assert_eq!(&dropped, gone, "the cursor tells the same holes");
}

/// A store of one run with [rx] under `rule`, and a reader of it from before its first item.
fn recording(rule: KeepRule) -> (Arc<Store>, W<StoreWriter>, HeldRun) {
    let store = Arc::new(memory());
    let w = begin(&store);
    set(&store, w.id(), rx_id(), Some(rule));
    let held = store.read_run(w.id()).expect("a reader");
    (store, w, held)
}

/// What a kept stretch holds stays, all before and behind it goes, and every reader sees two holes. Let go, it stays for one more
/// window, then goes too.
#[test]
fn a_kept_stretch_stays_between_two_holes() {
    let (store, mut w, mut held) = recording(window(None, Some(2 * MIB)));
    let run = w.id();
    let kept = keep(&store, run, rx_id(), ticks(5000, 5200));
    for to in (1000..=20_000).step_by(1000) {
        push(&mut w, to - 1000, to);
        every_reader_agrees(&store, run, &mut held, to);
    }
    let holes = every_reader_agrees(&store, run, &mut held, 20_000);
    let [((0, a), _), ((b, c), _)] = holes[..] else {
        panic!("two holes: {holes:?}")
    };
    assert!(
        a <= 5000 && b >= 5200 && b - a < 2600,
        "the stretch is whole, with the rest of its pieces: {holes:?}"
    );
    assert!((15_000..=20_000 - 2048).contains(&c), "behind it all but the window went: {holes:?}");
    let [past] = store.held_past_rule()[..] else {
        panic!("told: {:?}", store.held_past_rule())
    };
    assert_eq!(past.by, KeptBy::Stretch(Some(kept)));
    assert!(past.bytes < 3 * MIB, "what the stretch holds, no more: {past:?}");
    store.call(CallOwned::HoldKept(HoldKept { of: kept, held: false })).expect("let go");
    push(&mut w, 20_000, 21_000);
    assert_eq!(every_reader_agrees(&store, run, &mut held, 21_000).len(), 2, "one more window");
    push(&mut w, 21_000, 26_000);
    let holes = every_reader_agrees(&store, run, &mut held, 26_000);
    assert!(matches!(holes[..], [((0, end), _)] if end > 20_000), "one hole: {holes:?}");
    w.close(CloseAs::Closed).expect("close");
    every_reader_agrees(&store, run, &mut held, 26_000);
}

/// A closed run with holes on both sides of a kept stretch is taken up again, and goes on by its rule.
#[test]
fn a_run_with_holes_is_taken_up_again() {
    let (store, mut w, mut held) = recording(window(None, Some(2 * MIB)));
    let run = w.id();
    keep(&store, run, rx_id(), ticks(5000, 5200));
    push(&mut w, 0, 20_000);
    w.close(CloseAs::Closed).expect("close");
    assert_eq!(every_reader_agrees(&store, run, &mut held, 20_000).len(), 2);
    let mut w = W::new(store.reopen(run, RunOptions::deterministic()).expect("taken up again"));
    let again = w.events(w.track_number(rx_id()).expect("a number")).expect("its track");
    w.events.insert(1, again);
    push(&mut w, 20_000, 30_000);
    let holes = every_reader_agrees(&store, run, &mut held, 30_000);
    assert!(matches!(holes[..], [_, ((_, end), _)] if end > 20_000), "the second hole grew: {holes:?}");
    let dir = tempfile::tempdir().expect("a folder");
    store.spill(&dir.path().join("p.wwt")).expect("moved");
    w.close(CloseAs::Closed).expect("close");
    every_reader_agrees(&store, run, &mut held, 30_000);
    let _again = store.reopen(run, RunOptions::deterministic()).expect("taken up from the file");
    every_reader_agrees(&store, run, &mut held, 30_000);
}

/// A stretch let go and kept again within a window loses nothing.
#[test]
fn a_stretch_kept_again_in_time_loses_nothing() {
    let (store, mut w, mut held) = recording(window(None, Some(2 * MIB)));
    let run = w.id();
    keep(&store, run, rx_id(), ticks(1000, 1100));
    push(&mut w, 0, 10_000);
    for at in (10_000..16_000).step_by(2000) {
        store.undo().expect("undo");
        push(&mut w, at, at + 1000);
        store.redo().expect("redo");
        push(&mut w, at + 1000, at + 2000);
    }
    let holes = every_reader_agrees(&store, run, &mut held, 16_000);
    assert!(holes.iter().all(|((a, b), _)| *b <= 1000 || *a >= 1100), "{holes:?}");
}

/// What was recorded before a rule stays; what comes after it goes past the window all the same.
#[test]
fn what_came_before_a_rule_holds_nothing_back() {
    let store = Arc::new(memory());
    let mut w = begin(&store);
    let run = w.id();
    push(&mut w, 0, 3001);
    let mut held = store.read_run(run).expect("a reader");
    let set = store.set_keep_rule(None, (run, rx_id()), window(None, Some(2 * MIB))).expect("a rule");
    assert_eq!(set.kept_by, Some(KeptBy::NoRule));
    push(&mut w, 3001, 15_000);
    let holes = every_reader_agrees(&store, run, &mut held, 15_000);
    assert!(matches!(holes[..], [((3001..3100, 10_000..13_000), _)]), "{holes:?}");
}

/// Every stretch of 200 items out of 1000 is kept, over many windows: what is kept never passes its limit, and the setting says
/// whether the first or the newest stretches are there.
#[test]
fn what_is_kept_stays_under_its_limit() {
    for full in [OnKeptFull::KeepFirst, OnKeptFull::KeepNewest] {
        let kept_max = 8 * MIB;
        let rule = KeepRule {
            kept_max: Bytes::new(kept_max),
            full,
            ..window(None, Some(2 * MIB))
        };
        let (store, mut w, mut held) = recording(rule.clone());
        let run = w.id();
        let bytes = || store.memory_held().expect("a memory store").expect("held").bytes;
        let empty = bytes();
        // the window, what is kept, a batch and two pieces, each with its definitions
        let bound = 2 * MIB + kept_max + 3 * (MIB + 2 * MIB / 8);
        let mut most = 0;
        for at in (0..60_000).step_by(1000) {
            keep(&store, run, rx_id(), ticks(at, at + 200));
            push(&mut w, at, at + 1000);
            most = most.max(bytes() - empty);
            if at % 7000 == 0 {
                every_reader_agrees(&store, run, &mut held, at + 1000);
            }
        }
        assert!(most <= bound, "{full:?}: {most} held, {bound} at most");
        let holes = every_reader_agrees(&store, run, &mut held, 60_000);
        let why = match full {
            OnKeptFull::KeepFirst => KeepHoleWhy::KeptFull(rule.kept_max),
            _ => KeepHoleWhy::LetGo(rule.kept_max),
        };
        assert!(holes.iter().any(|(_, w)| *w == why), "{full:?}: {holes:?}");
        let (items, _) = read(&store);
        let whole = |at: u64| (at..at + 200).all(|n| items.binary_search(&n).is_ok());
        let first = full == OnKeptFull::KeepFirst;
        assert_eq!((whole(0), whole(1000), whole(54_000), whole(55_000)), (first, first, !first, !first), "{full:?}");
        let in_part = (0..60).filter(|n| !whole(1000 * n)).count() as u64;
        let not_kept = store.run_state(run).expect("run").keep.not_kept.get(&rx_id()).cloned().unwrap_or_default();
        let told: Vec<_> = not_kept.iter().map(|n| (n.count, n.why)).collect();
        let expect = if first { vec![(in_part, NotKeptWhy::BudgetFull)] } else { vec![] };
        assert_eq!(told, expect, "{full:?}: each stretch once");
        let [past] = store.held_past_rule()[..] else {
            panic!("told: {:?}", store.held_past_rule())
        };
        assert!(past.bytes <= kept_max && past.bytes > kept_max - 2 * MIB, "{full:?}: {past:?}");
    }
}

crate::common::on_both_layouts! {
/// A series under a rule, a stretch of it kept: the samples outside the holes read, the same after a move into a file and
/// opened anew, and its summaries count those alone.
fn a_series_reads_around_a_hole() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let store = memory();
    let mut w = W::new(
        store
            .begin_run(&common::run_record(8), eventfull_store::RunOptions::deterministic())
            .expect("begin"),
    );
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let def = crate::refresh::ms_series(0);
    let id = crate::series::id(&def);
    w.chain = SeriesChain::Pieces;
    w.add_series_track(&def, Tick(0), eventfull_store::default_codec(ElementDesc::of(Element::I32)))
        .expect("series");
    let run = w.id();
    store.set_current(run).expect("current");
    set(&store, run, id, Some(window(None, Some(MIB))));
    let mut held = store.read_run(run).expect("a reader");
    // a sample each millisecond
    let tick = |sample: i64| Tick(sample * 1_000_000);
    keep(&store, run, id, TickSpan::new(tick(1_000_000), tick(1_010_000)).expect("a span"));
    for s in 0..5000 {
        w.push_samples(20, &crate::series::wave_i32(1000, s)).expect("samples");
        if s % 400 == 0 {
            let refreshed = store.refresh_held(&mut held);
            assert!(refreshed.failed.is_none(), "{:?}", refreshed.failed);
            samples_agree(&held, id);
        }
    }
    samples_agree(&store.read_run(run).expect("the run"), id);
    let before = shown(&store, id);
    let [(0, a), (b, _)] = before.0[..] else {
        panic!("two holes: {:?}", before.0)
    };
    assert!(a > 0 && a <= 1_000_000 && b >= 1_010_000, "{:?}", before.0);
    store.spill(&path).expect("moved");
    assert!(shown(&store, id) == before, "the same in a file");
    for s in 5000..5400 {
        w.push_samples(20, &crate::series::wave_i32(1000, s)).expect("samples");
    }
    w.close(CloseAs::Closed).expect("close");
    store.close().expect("closed");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("open");
    let opened = shown(&store, id);
    assert_eq!((&opened.0, opened.1.len()), (&before.0, before.1.len() + 400_000));
}
}

/// The chain's own reads of series `id` of `run`: every sample outside its holes, and summaries of no sample that is gone.
fn samples_agree(run: &eventfull_store::RunReader, id: eventfull_core::TrackId) {
    let chain = run.chain_of(id);
    assert_eq!(chain.damage(), []);
    let between = chain.dropped_between(id);
    let read = chain.samples::<i32>(id, None).expect("samples");
    assert!(read.stopped.is_none(), "{:?}", read.stopped);
    for r in &read.runs {
        let items = r.first_index..r.first_index + r.values.len() as u64;
        assert!(
            between.iter().all(|gone| gone.end <= items.start || items.end <= gone.start),
            "{items:?} in {between:?}"
        );
    }
}

/// What the timeline shows of series `id`: the numbers of each hole, and the samples by number.
fn shown(store: &Store, id: eventfull_core::TrackId) -> (Vec<(u64, u64)>, Samples) {
    let track = store.timeline().expect("timeline").track(id).expect("track");
    let m = track.series_merge().expect("a series");
    let hole = |h: &eventfull_store::Hole| match h.why {
        HoleWhy::Dropped(h) => h.items,
        why => panic!("nothing else is missing: {why:?}"),
    };
    let holes: Vec<(u64, u64)> = m.holes.iter().map(hole).collect();
    let all = TickSpan::new(Tick(0), Tick(i64::MAX)).expect("a span");
    let series = track.series().expect("series");
    let samples = series.samples::<i32>(all).expect("samples");
    let runs = samples.iter().flat_map(|p| &p.read.runs);
    let values: Vec<(u64, i32)> = runs.flat_map(|r| (r.first_index..).zip(r.values.iter().copied())).collect();
    let summaries = series.summaries(1, all).expect("summaries");
    for n in summaries.iter().flat_map(|p| &p.read.nodes) {
        let held = (n.first_item..n.first_item + n.items)
            .filter(|i| values.binary_search_by_key(i, |v| v.0).is_ok())
            .count();
        assert_eq!(held as u64, n.items, "a summary counts samples that are there alone: {} on", n.first_item);
    }
    (holes, values)
}

/// A save and a move into a file while there are holes: the file opened anew shows the same items and holes, and the writer goes on.
#[test]
fn a_move_and_a_copy_take_the_holes_along() {
    let dir = tempfile::tempdir().expect("a folder");
    let (store, mut w, mut held) = recording(window(None, Some(2 * MIB)));
    let run = w.id();
    keep(&store, run, rx_id(), ticks(4000, 4100));
    keep(&store, run, rx_id(), ticks(8000, 8100));
    push(&mut w, 0, 15_000);
    let holes = every_reader_agrees(&store, run, &mut held, 15_000);
    assert_eq!(holes.len(), 3, "{holes:?}");
    let mut bytes = Vec::new();
    store.write_file_bytes(&mut bytes).expect("written");
    let copy = dir.path().join("copy.wwt");
    std::fs::write(&copy, &bytes).expect("a file");
    let (items, of_copy) = read(&Store::open(&copy, StoreOptions::deterministic()).expect("open"));
    assert_eq!(of_copy, holes);
    let (all, _) = read(&store);
    assert_eq!(items[..], all[..items.len()], "all that is sealed");
    let path = dir.path().join("p.wwt");
    store.spill(&path).expect("moved");
    assert_eq!(every_reader_agrees(&store, run, &mut held, 15_000), holes);
    push(&mut w, 15_000, 20_000);
    assert_eq!(every_reader_agrees(&store, run, &mut held, 20_000), holes, "in a file nothing goes");
    w.close(CloseAs::Closed).expect("close");
    store.close().expect("closed");
    drop(held);
    let again = Arc::new(Store::open(&path, StoreOptions::deterministic()).expect("open"));
    let mut held = again.read_run(run).expect("a reader");
    assert_eq!(every_reader_agrees(&again, run, &mut held, 20_000), holes);
}

/// A reader at work while pieces go from between others gives items or the hole, never others or an error but the one that says
/// that they are no longer held.
#[test]
fn a_reader_at_work_sees_the_data_or_the_hole() {
    let (store, mut w, _) = recording(window(None, Some(MIB)));
    let run = w.id();
    keep(&store, run, rx_id(), ticks(0, 100));
    push(&mut w, 0, 200);
    let done = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|s| {
        let reader = s.spawn(|| {
            let mut met = false;
            loop {
                let last = done.load(std::sync::atomic::Ordering::Acquire);
                let track = store.timeline().expect("timeline").track(rx_id()).expect("track");
                let got = match track.items(None) {
                    Err(StoreError::NoLongerHeld { .. }) if !last => continue,
                    got => got.expect("items"),
                };
                let holes: Vec<(u64, u64)> = got
                    .holes
                    .iter()
                    .map(|h| match h.why {
                        HoleWhy::Dropped(k) => k.items,
                        why => panic!("nothing else is missing: {why:?}"),
                    })
                    .collect();
                let mut next = 0;
                for i in &got.items {
                    let n = u64::from_le_bytes(i.payload[..8].try_into().expect("eight"));
                    if n != next {
                        assert!(holes.contains(&(next, n)), "{next} to {n} is a hole: {holes:?}");
                    }
                    next = n + 1;
                }
                met |= !holes.is_empty();
                if last {
                    return met;
                }
            }
        });
        for at in (200..12_000).step_by(50) {
            push(&mut w, at, at + 50);
        }
        done.store(true, std::sync::atomic::Ordering::Release);
        assert!(reader.join().expect("the reader"), "it met the hole");
    });
}
