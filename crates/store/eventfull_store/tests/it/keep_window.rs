//! A window of time or bytes per track of a memory project (CORE-277): what a keep rule lets go of, what it holds, the entry
//! before, and what a reader sees of it.

use std::collections::{BTreeMap, BTreeSet};

use eventfull_core::{
    CallOwned, DROP_BATCH_PIECES, DropWhyOwned, DroppedOwned, DroppedSpan, Ends, EntryRef, EventsDef, FactRef, HoldKept,
    KEPT_STRETCHES_MAX, KeepRule, KeepRuleFrom, KeepWindow, KeptSpan, KeptStretchOwned, NamedByOwned, NotKeptWhy, RunId, SetKeepRule,
    TrackId,
};
use eventfull_store::{
    CloseAs, EventsChain, EventsOptions, HoleWhy, ItemName, KeepHole, KeepHoleWhy, KeptBy, MemoryBound, NoKeepRule, ProjectLayout,
    ProjectOptions, Refused, RunOptions, SeriesChain, Store, StoreError, StoreOptions,
};
use eventfull_time::{Tick, TickSpan};
use exact_units::{Bytes, Nanos};
use ww_tape::{Element, ElementDesc};

use crate::common::{self, W};

pub(crate) const MIB: u64 = 1 << 20;

pub(crate) fn window(age: Option<u64>, bytes: Option<u64>) -> KeepRule {
    let window = KeepWindow { age: age.map(Nanos::new), bytes: bytes.map(Bytes::new) };
    KeepRule::new(window, Bytes::new(1), Bytes::new(64 * MIB))
}

/// [window], all of it on the disk for a project in a file.
pub(crate) fn window_on_disk(age: Option<u64>, bytes: Option<u64>) -> KeepRule {
    KeepRule { disk: eventfull_core::KeepOnDisk::Window, ..window(age, bytes) }
}

fn rx() -> ww_tape::TrackDefOwned {
    common::track(1, 1, "rx", "a", EventsDef { ends: Ends::Spans, flags: false })
}

pub(crate) fn rx_id() -> TrackId {
    eventfull_store::describe::track_def_id(&rx())
}

pub(crate) fn memory() -> Store {
    Store::memory(StoreOptions::deterministic(), MemoryBound::keeping(1 << 30, 1 << 29)).expect("memory")
}

/// A run of `store` with the events track [rx] in pieces of its own.
pub(crate) fn begin(store: &Store) -> W<eventfull_store::StoreWriter> {
    begin_in(store, EventsChain::Pieces)
}

fn begin_in(store: &Store, chain: EventsChain) -> W<eventfull_store::StoreWriter> {
    begin_with(store, chain, RunOptions::deterministic())
}

/// [begin] with the track in `chain`, the run written with `options`.
pub(crate) fn begin_with(store: &Store, chain: EventsChain, options: RunOptions) -> W<eventfull_store::StoreWriter> {
    let mut w = W::new(store.begin_run(&common::run_record(7), options).expect("begin"));
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let h = w.add_events_track_with(&rx(), EventsOptions { window: None, chain }).expect("track");
    w.events.insert(1, h);
    store.set_current(w.id()).expect("current");
    w
}

pub(crate) fn set(store: &Store, run: RunId, track: TrackId, rule: Option<KeepRule>) {
    store.call(CallOwned::SetKeepRule(SetKeepRule { run, track, rule })).expect("a rule");
}

/// Push items `from..to`, item `n` at tick `10 n` with 1 KiB of payload that starts with `n`.
pub(crate) fn push(w: &mut W<eventfull_store::StoreWriter>, from: u64, to: u64) {
    let mut payload = [7u8; 1024];
    for n in from..to {
        payload[..8].copy_from_slice(&n.to_le_bytes());
        let t = i64::try_from(10 * n).expect("small");
        w.push(1, Tick(t), Tick(t + 5), 0, &payload).expect("push");
    }
}

/// The numbers of the items the timeline gives, each the one its payload names, and its holes.
pub(crate) fn read(store: &Store) -> (Vec<u64>, Vec<HoleWhy>) {
    let track = store.timeline().expect("timeline").track(rx_id()).expect("track");
    let got = track.items(None).expect("items");
    let number = |p: &[u8]| u64::from_le_bytes(p[..8].try_into().expect("eight"));
    for i in &got.items {
        assert_eq!(i.start, 10 * i64::try_from(number(&i.payload)).expect("small"), "the item its number says");
    }
    assert_eq!(track.holes(None), got.holes, "the holes known without a read are the read's");
    (got.items.iter().map(|i| number(&i.payload)).collect(), got.holes.iter().map(|h| h.why).collect())
}

/// Checks that what is read of [rx] is one hole from item `from`, then every item up to `to`; the hole.
fn one_hole_then_all(store: &Store, run: RunId, from: u64, to: u64) -> KeepHole {
    let (items, holes) = read(store);
    let [HoleWhy::Dropped(h)] = holes[..] else {
        panic!("one hole: {holes:?}")
    };
    assert_eq!(store.dropped_by_rules(run, rx_id()), [h], "the entries say the same");
    assert_eq!(h.items.0, from, "{h:?}");
    let expect: Vec<u64> = (0..from).chain(h.items.1..to).collect();
    assert_eq!(items, expect, "every item outside the hole, once: {h:?}");
    h
}

/// A window of bytes: the newest stay, the hole names the rule and the window, readers and holes agree while it is written and
/// once closed, and a closed run lets go of nothing more.
#[test]
fn a_window_of_bytes_keeps_the_newest_and_tells_the_rest() {
    let store = memory();
    let mut w = begin(&store);
    let run = w.id();
    let rule = window(None, Some(4 * MIB));
    let set = store.set_keep_rule(None, (run, rx_id()), rule.clone()).expect("a rule");
    assert_eq!(set.kept_by, None, "it takes effect");
    let by = store.run_state(run).expect("run").keep.rule(rx_id()).expect("a rule").by;
    push(&mut w, 0, 20_000);
    let h = one_hole_then_all(&store, run, 0, 20_000);
    assert_eq!((h.rule, h.why), (by, KeepHoleWhy::PastWindow(rule.window)));
    assert!(20_000 - h.items.1 >= 4 * 1024, "the window is held whole: {h:?}");
    push(&mut w, 20_000, 24_000);
    let later = one_hole_then_all(&store, run, 0, 24_000);
    assert!(later.items.1 > h.items.1, "it goes on: {later:?}");
    w.close(CloseAs::Closed).expect("close");
    let closed = one_hole_then_all(&store, run, 0, 24_000);
    assert_eq!(closed, later, "closed, it reads the same");
}

/// A window of time counts back from the track's newest item.
#[test]
fn a_window_of_time_keeps_what_is_younger() {
    let store = memory();
    let mut w = begin(&store);
    let run = w.id();
    // a tick is a nanosecond, items are 10 ticks apart: 5000 of them
    let age = 50_000;
    set(&store, run, rx_id(), Some(window(Some(age), None)));
    push(&mut w, 0, 60_000);
    let h = one_hole_then_all(&store, run, 0, 60_000);
    assert!(h.items.1 <= 55_000, "nothing younger went: {h:?}");
    assert!(h.items.1 > 20_000, "what is older goes: {h:?}");
}

/// A track without a rule loses nothing, in pieces of its own too, and one in the shared pieces takes none and says why.
#[test]
fn nothing_goes_without_a_rule() {
    let store = memory();
    let mut w = begin(&store);
    push(&mut w, 0, 12_000);
    assert_eq!(read(&store), ((0..12_000).collect(), vec![]));
    drop(w);
    let store = memory();
    let mut w = begin_in(&store, EventsChain::Shared);
    push(&mut w, 0, 100);
    let refused = store.call(CallOwned::SetKeepRule(SetKeepRule {
        run: w.id(),
        track: rx_id(),
        rule: Some(window(None, Some(MIB))),
    }));
    assert!(
        matches!(refused, Err(StoreError::Refused(Refused::NoKeepRule { why: NoKeepRule::SharedChain, .. }))),
        "{refused:?}"
    );
}

/// What keeps [rx] over its rule in `store`, and whether it is more than `bytes`.
fn kept_over(store: &Store, bytes: u64) -> Option<KeptBy> {
    let held = store.held_past_rule();
    assert!(held.len() <= 1, "one track: {held:?}");
    held.first().filter(|h| h.track == rx_id() && h.bytes > bytes).map(|h| h.by)
}

/// A rule covers nothing recorded before it, sealed or not: that stays, which the store tells, while what comes after it goes.
#[test]
fn a_rule_covers_only_what_comes_after_it() {
    let store = memory();
    let mut w = begin(&store);
    let run = w.id();
    push(&mut w, 0, 3001);
    let rule = window(None, Some(2 * MIB));
    let set = store.set_keep_rule(None, (run, rx_id()), rule).expect("a rule");
    assert_eq!(set.kept_by, Some(KeptBy::NoRule), "the call says it at once");
    assert_eq!(kept_over(&store, 2 * MIB), None, "about 3 MiB from before the rule, 2 of them its window");
    push(&mut w, 3001, 15_000);
    let next = store.run_state(run).expect("run").keep.rule(rx_id()).expect("a rule").next.expect("its first item");
    assert!((3001..3100).contains(&next), "from the first chunk after it: {next}");
    let h = one_hole_then_all(&store, run, next, 15_000);
    assert!(h.items.1 > 10_000, "past the window it goes: {h:?}");
    assert_eq!(kept_over(&store, 3 * MIB), Some(KeptBy::NoRule));
    assert_eq!(kept_over(&store, 4 * MIB), None, "no more than was there before it");
    w.close(CloseAs::Closed).expect("close");
    assert_eq!(store.held_past_rule(), [], "a closed run keeps what it has");
}

/// The call that sets a rule on a track with one item, in no chunk yet, says that it stays. A rule in place of
/// another covers the whole track.
#[test]
fn a_rule_says_at_once_whether_it_takes_effect() {
    let store = memory();
    let mut w = begin(&store);
    let run = w.id();
    push(&mut w, 0, 1);
    let set = store.set_keep_rule(None, (run, rx_id()), window(None, Some(MIB))).expect("a rule");
    assert_eq!(set.kept_by, Some(KeptBy::NoRule));
    let store = memory();
    let mut w = begin(&store);
    let run = w.id();
    for (from, mib) in [(0, 1), (3000, 2)] {
        let set = store.set_keep_rule(None, (run, rx_id()), window(None, Some(mib * MIB))).expect("a rule");
        assert_eq!(set.kept_by, None, "{mib} MiB");
        push(&mut w, from, from + 3000);
    }
}

/// Turned off, a rule lets go of nothing recorded after, and what it covered goes no further than its window.
#[test]
fn a_rule_turned_off_lets_go_of_nothing_new() {
    let store = memory();
    let mut w = begin(&store);
    let run = w.id();
    set(&store, run, rx_id(), Some(window(None, Some(2 * MIB))));
    push(&mut w, 0, 15_000);
    let h = one_hole_then_all(&store, run, 0, 15_000);
    set(&store, run, rx_id(), None);
    push(&mut w, 15_000, 27_000);
    let off = one_hole_then_all(&store, run, 0, 27_000);
    assert_eq!(off, h, "off, nothing goes");
}

/// Adds the entries of run `run` that say what went to `seen`, by their ordinal: the items of each piece of each. The store holds
/// those since its last cut only, so a test looks as it goes.
fn see_dropped(store: &Store, run: RunId, seen: &mut BTreeMap<u64, Vec<(u64, u64)>>) {
    let from = seen.last_key_value().map_or(0, |(n, _)| n + 1);
    for ordinal in from..from + 200 {
        if let Some(CallOwned::Dropped(d)) = store.project().call_of(EntryRef::Fact(FactRef { run, ordinal })) {
            seen.insert(ordinal, d.spans.iter().map(|s| (s.first, s.end)).collect());
        }
    }
}

/// One entry never names more pieces than a batch, nor more than a quarter of the window, and entries name every number once.
#[test]
fn an_entry_names_one_batch() {
    for (bytes, pieces) in [(1, 1), (64, DROP_BATCH_PIECES)] {
        let store = memory();
        let mut w = begin(&store);
        set(&store, w.id(), rx_id(), Some(window(None, Some(bytes * MIB))));
        let mut entries = BTreeMap::new();
        for at in (0..(bytes * 1024) * 2 + 20_000).step_by(256) {
            push(&mut w, at, at + 256);
            see_dropped(&store, w.id(), &mut entries);
        }
        assert!(entries.len() > 1, "{bytes} MiB: {entries:?}");
        assert!(entries.values().all(|e| !e.is_empty() && e.len() <= pieces), "{bytes} MiB: {entries:?}");
        let mut next = 0;
        for (first, end) in entries.into_values().flatten() {
            assert_eq!(first, next, "each number once, none left out");
            next = end;
        }
    }
}

/// Undone, a rule covers nothing recorded from then on; made again, it covers what comes after that.
#[test]
fn undo_and_redo_of_a_rule_reach_its_writer() {
    let store = memory();
    let mut w = begin(&store);
    let run = w.id();
    set(&store, run, rx_id(), Some(window(None, Some(MIB))));
    push(&mut w, 0, 8000);
    let first = one_hole_then_all(&store, run, 0, 8000);
    store.undo().expect("undo");
    assert_eq!(store.run_state(run).expect("run").keep.rule(rx_id()), None);
    push(&mut w, 8000, 16_000);
    assert_eq!(one_hole_then_all(&store, run, 0, 16_000), first, "undone, nothing goes");
    store.redo().expect("redo");
    push(&mut w, 16_000, 32_000);
    let next = store.run_state(run).expect("run").keep.rule(rx_id()).expect("a rule").next.expect("its first item");
    assert!((16_000..17_024).contains(&next), "it covers what comes after the redo: {next}");
    let (items, holes) = read(&store);
    let [HoleWhy::Dropped(before), HoleWhy::Dropped(after)] = holes[..] else {
        panic!("two holes: {holes:?}")
    };
    assert!(before.items.1 <= 8100, "nothing of the time without a rule went: {before:?}");
    assert!(after.items.0 == next && after.items.1 > 30_000, "what came after the redo went: {after:?}");
    let expect: Vec<u64> = (before.items.1..next).chain(after.items.1..32_000).collect();
    assert_eq!(items, expect, "every item outside the holes, once");
    assert_eq!(kept_over(&store, 7 * MIB), Some(KeptBy::NoRule));
}

crate::common::on_both_layouts! {
/// A series keeps the newest samples of its window; its merge has the hole, then the samples.
fn a_series_keeps_its_window() {
    let store = memory();
    let mut w = W::new(store.begin_run(&common::run_record(8), RunOptions::deterministic()).expect("begin"));
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let def = crate::refresh::ms_series(0);
    let id = crate::series::id(&def);
    w.chain = SeriesChain::Pieces;
    w.add_series_track(&def, Tick(0), eventfull_store::default_codec(ElementDesc::of(Element::I32)))
        .expect("series");
    let run = w.id();
    store.set_current(run).expect("current");
    let rule = window(None, Some(MIB));
    set(&store, run, id, Some(rule.clone()));
    for s in 0..3000 {
        w.push_samples(20, &crate::series::wave_i32(1000, s)).expect("samples");
    }
    let track = store.timeline().expect("timeline").track(id).expect("track");
    let m = track.series_merge().expect("a series");
    let [hole] = m.holes[..] else { panic!("one hole: {:?}", m.holes) };
    let HoleWhy::Dropped(h) = hole.why else { panic!("{hole:?}") };
    assert_eq!((h.items.0, h.why), (0, KeepHoleWhy::PastWindow(rule.window)));
    let held: Vec<(u64, u64)> = m.stretches.iter().map(|s| (s.stretch.first_item.get(), s.stretch.end_item.get())).collect();
    assert_eq!(held.first().map(|s| s.0), Some(h.items.1), "from the hole on: {held:?}");
    assert_eq!(held.last().map(|s| s.1), Some(3_000_000), "{held:?}");
    let count: u64 = held.iter().map(|(a, b)| b - a).sum();
    assert_eq!(count, 3_000_000 - (h.items.1 - h.items.0), "all but the hole: {held:?}");
    let all = TickSpan::new(Tick(0), Tick(i64::MAX)).expect("a span");
    let read: usize = track
        .series()
        .expect("series")
        .samples::<i32>(all)
        .expect("samples")
        .iter()
        .flat_map(|p| &p.read.runs)
        .map(|r| r.values.len())
        .sum();
    assert_eq!(read as u64, count, "the samples held read");
    w.close(CloseAs::Closed).expect("close");
}
}

/// A store of a run with [rx] past a window of 2 MiB, then the hole of [rx].
fn past_its_window() -> (Store, W<eventfull_store::StoreWriter>, KeepHole) {
    let store = memory();
    let mut w = begin(&store);
    let run = w.id();
    set(&store, run, rx_id(), Some(window(None, Some(2 * MIB))));
    push(&mut w, 0, 9000);
    let h = one_hole_then_all(&store, run, 0, 9000);
    (store, w, h)
}

/// Every item from `from` to `to` is in the store of the file at `path`, and what went before reads as the hole `h`.
fn assert_in_file(path: &std::path::Path, run: RunId, (h, to): (&KeepHole, u64)) {
    let store = Store::open(path, StoreOptions::deterministic()).expect("open");
    let read = one_hole_then_all(&store, run, 0, to);
    assert_eq!((read.span, read.items, read.why), (h.span, h.items, h.why));
    let opened = store.opened_run(run).expect("run");
    assert_eq!(opened.events.damage(), [], "nothing is told lost");
}

/// A move to a file takes a track in pieces of its own along: its numbers, its hole, its items, its writer going on, and nothing
/// goes from then on.
#[test]
fn a_move_to_a_file_takes_the_track_along() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let (store, mut w, h) = past_its_window();
    let run = w.id();
    let before = store.timeline().expect("timeline").track(rx_id()).expect("track");
    let held = before.items(None).expect("items").items.len();
    store.spill(&path).expect("moved");
    assert_eq!(one_hole_then_all(&store, run, 0, 9000), h);
    push(&mut w, 9000, 20_000);
    assert_eq!(one_hole_then_all(&store, run, 0, 20_000), h, "in a file nothing goes");
    assert_eq!(before.items(None).expect("a reader from before the move").items.len(), held);
    let set = store.set_keep_rule(None, (run, rx_id()), window(None, Some(MIB))).expect("kept for later");
    assert_eq!(set.kept_by, Some(KeptBy::File));
    w.close(CloseAs::Closed).expect("close");
    assert_eq!(one_hole_then_all(&store, run, 0, 20_000), h);
    store.close().expect("closed");
    assert_in_file(&path, run, (&h, 20_000));
}

/// The first reader of a run that moved meets what one before the move does.
#[test]
fn a_track_that_moved_is_whole_for_its_first_reader() {
    for reopened in [false, true] {
        let dir = tempfile::tempdir().expect("a folder");
        let store = memory();
        let mut w = begin(&store);
        let run = w.id();
        set(&store, run, rx_id(), Some(window(None, Some(2 * MIB))));
        push(&mut w, 0, 9000);
        if reopened {
            w.close(CloseAs::Closed).expect("close");
            w = W::new(store.reopen(run, RunOptions::deterministic()).expect("taken up again"));
            let again = w.events(w.track_number(rx_id()).expect("a number")).expect("its track");
            w.events.insert(1, again);
            push(&mut w, 9000, 14_000);
        }
        let to = if reopened { 14_000 } else { 9000 };
        store.spill(&dir.path().join("p.wwt")).expect("moved");
        one_hole_then_all(&store, run, 0, to);
        push(&mut w, to, to + 3000);
        one_hole_then_all(&store, run, 0, to + 3000);
    }
}

/// A reader from before pieces went and the track moved reads on in the file, with nothing left out.
#[test]
fn a_reader_from_before_a_drop_and_a_move_reads_on() {
    let dir = tempfile::tempdir().expect("a folder");
    let (store, mut w, h) = past_its_window();
    let run = w.id();
    push(&mut w, 9000, 14_000);
    store.spill(&dir.path().join("p.wwt")).expect("moved");
    let on = one_hole_then_all(&store, run, 0, 14_000);
    assert!(on.items.1 > h.items.1, "pieces went between: {on:?}");
}

/// A closed run's track moves too.
#[test]
fn a_closed_run_moves_to_a_file() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let (store, w, h) = past_its_window();
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    store.spill(&path).expect("moved");
    assert_eq!(one_hole_then_all(&store, run, 0, 9000), h);
    store.close().expect("closed");
    assert_in_file(&path, run, (&h, 9000));
}

/// What the series `id` of `store` shows: the items gone and why, its samples and the counts its first summary level holds.
fn series_shown(store: &Store, id: TrackId) -> ((u64, u64), Vec<i32>, u64) {
    let track = store.timeline().expect("timeline").track(id).expect("track");
    let m = track.series_merge().expect("a series");
    let [hole] = m.holes[..] else { panic!("one hole: {:?}", m.holes) };
    let HoleWhy::Dropped(h) = hole.why else { panic!("{hole:?}") };
    let all = TickSpan::new(Tick(0), Tick(i64::MAX)).expect("a span");
    let series = track.series().expect("series");
    let samples = series.samples::<i32>(all).expect("samples");
    let values = samples.iter().flat_map(|p| &p.read.runs).flat_map(|r| r.values.iter().copied()).collect();
    let summaries = series.summaries(1, all).expect("summaries");
    let summed = summaries.iter().flat_map(|p| &p.read.nodes).map(|n| n.items).sum();
    (h.items, values, summed)
}

crate::common::on_both_layouts! {
/// A series moves to a file with its samples, their summaries and its hole, its writer goes on, and the file opened anew shows
/// the same.
fn a_series_moves_to_a_file() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let store = memory();
    let mut w = W::new(store.begin_run(&common::run_record(8), RunOptions::deterministic()).expect("begin"));
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let def = crate::refresh::ms_series(0);
    let id = crate::series::id(&def);
    w.chain = SeriesChain::Pieces;
    w.add_series_track(&def, Tick(0), eventfull_store::default_codec(ElementDesc::of(Element::I32)))
        .expect("series");
    let run = w.id();
    store.set_current(run).expect("current");
    set(&store, run, id, Some(window(None, Some(MIB))));
    for s in 0..2000 {
        w.push_samples(20, &crate::series::wave_i32(1000, s)).expect("samples");
    }
    let before = series_shown(&store, id);
    assert!(before.0.1 > 0, "some went");
    assert!(before.2 > 0, "it has summaries");
    store.spill(&path).expect("moved");
    let moved = series_shown(&store, id);
    assert!((moved.0, &moved.1) == (before.0, &before.1), "the same samples and hole");
    assert!(moved.2 >= before.2, "the summaries of all that is sealed: {} of {}", moved.2, before.2);
    for s in 2000..2500 {
        w.push_samples(20, &crate::series::wave_i32(1000, s)).expect("samples");
    }
    let on = series_shown(&store, id);
    assert_eq!((on.0, on.1.len()), (before.0, before.1.len() + 500_000), "in a file nothing goes");
    w.close(CloseAs::Closed).expect("close");
    let closed = series_shown(&store, id);
    assert!((&closed.0, &closed.1) == (&on.0, &on.1), "closed, the same");
    store.close().expect("closed");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("open");
    let opened = series_shown(&store, id);
    assert!((opened.0, &opened.1) == (closed.0, &closed.1), "opened anew, the same");
    assert_eq!(opened.2, opened.1.len() as u64, "summaries of every sample");
}
}

/// A track added while the project moves into a file is in the file, whichever comes first.
#[test]
fn a_track_added_during_a_move_is_in_the_file() {
    for _ in 0..10 {
        let dir = tempfile::tempdir().expect("a folder");
        let path = dir.path().join("p.wwt");
        let store = memory();
        let mut w = W::new(store.begin_run(&common::run_record(7), RunOptions::deterministic()).expect("begin"));
        w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
        let both = std::sync::Barrier::new(2);
        std::thread::scope(|s| {
            s.spawn(|| {
                both.wait();
                store.spill(&path).expect("moved");
            });
            both.wait();
            let options = EventsOptions { window: None, chain: EventsChain::Pieces };
            let h = w.add_events_track_with(&rx(), options).expect("track");
            w.events.insert(1, h);
            push(&mut w, 0, 600);
        });
        // a run is current with the tracks it has
        store.set_current(w.id()).expect("current");
        push(&mut w, 600, 1200);
        w.close(CloseAs::Closed).expect("close");
        store.close().expect("closed");
        let store = Store::open(&path, StoreOptions::deterministic()).expect("open");
        assert_eq!(read(&store), ((0..1200).collect(), vec![]));
    }
}

/// A trim of a project folder counts its own pieces: a track being written in a stream file keeps all its chunks.
#[test]
fn a_trim_leaves_a_stream_files_live_chunks() {
    let dir = tempfile::tempdir().expect("a folder");
    let project = ProjectOptions { layout: ProjectLayout::Pieces, ..ProjectOptions::deterministic() };
    let store = Store::open(&dir.path().join("p"), StoreOptions { project, ..StoreOptions::deterministic() }).expect("open");
    store.cut().expect("cut");
    store.cut().expect("cut");
    let mut w = begin_in(&store, EventsChain::Own);
    push(&mut w, 0, 3000);
    store.cut().expect("cut");
    let before = read(&store);
    assert_eq!(before.0.len(), 3000);
    assert!(store.project().trim(2).expect("trimmed").removed > 0, "pieces went");
    assert_eq!(read(&store), before);
    push(&mut w, 3000, 4000);
    assert_eq!(read(&store).0.len(), 4000);
}

/// The bytes of a project file hold the track too, and the store goes on as if none were taken: its rule lets go on.
#[test]
fn the_bytes_of_a_file_hold_the_track() {
    let (store, mut w, h) = past_its_window();
    let run = w.id();
    let mut bytes = Vec::new();
    store.write_file_bytes(&mut bytes).expect("written");
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    std::fs::write(&path, &bytes).expect("a file");
    let copy = Store::open(&path, StoreOptions::deterministic()).expect("open");
    let sealed = read(&copy).0;
    assert_eq!(sealed.first(), Some(&h.items.1));
    assert!(sealed.windows(2).all(|p| p[0] + 1 == p[1]), "each item once");
    assert!(sealed.len() > 1500, "all but the open ones: {}", sealed.len());
    push(&mut w, 9000, 12_000);
    let on = one_hole_then_all(&store, run, 0, 12_000);
    assert!(on.items.1 > h.items.1, "the rule lets go on: {on:?}");
}

/// Bytes are refused where the project's limit has no room for the copies of the tracks in pieces of their own; all stays.
#[test]
fn bytes_without_room_are_refused() {
    let store = Store::memory(StoreOptions::deterministic(), MemoryBound::keeping(8 * MIB, 7 * MIB)).expect("memory");
    let mut w = begin(&store);
    push(&mut w, 0, 5000);
    let before = read(&store);
    let mut bytes = Vec::new();
    let refused = store.write_file_bytes(&mut bytes).expect_err("no room");
    assert!(matches!(refused, StoreError::Refused(Refused::AboveMemoryBound { .. })), "{refused:?}");
    assert!(bytes.is_empty(), "nothing written");
    assert_eq!(read(&store), before);
    push(&mut w, 5000, 5100);
}

/// A run taken up again in memory goes on in the pieces of its track: the numbers go on, the rule lets go on.
#[test]
fn a_run_taken_up_again_keeps_its_window() {
    let (store, w, h) = past_its_window();
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    let mut w = W::new(store.reopen(run, RunOptions::deterministic()).expect("taken up again"));
    let again = w.events(w.track_number(rx_id()).expect("a number")).expect("its track");
    w.events.insert(1, again);
    push(&mut w, 9000, 14_000);
    let on = one_hole_then_all(&store, run, 0, 14_000);
    assert!(on.items.1 > h.items.1 + 3000, "the rule lets go on: {on:?}");
    w.close(CloseAs::Closed).expect("close");
    let closed = one_hole_then_all(&store, run, 0, 14_000);
    assert!(closed.items.1 >= on.items.1, "the close seals the last items, so a piece may go: {closed:?}");
}

/// The piece that a close starts for its last words alone goes with the one before it: once it is gone nothing of a run taken up
/// again is missing.
#[test]
fn a_piece_that_a_close_started_leaves_no_gap() {
    let store = memory();
    let mut w = begin(&store);
    let run = w.id();
    set(&store, run, rx_id(), Some(window(None, Some(MIB))));
    let mut to = 0;
    // whole pieces, so that each close finds the last one full
    for _ in 0..4 {
        push(&mut w, to, to + 2048);
        to += 2048;
        w.close(CloseAs::Closed).expect("close");
        w = W::new(store.reopen(run, RunOptions::deterministic()).expect("taken up again"));
        let again = w.events(w.track_number(rx_id()).expect("a number")).expect("its track");
        w.events.insert(1, again);
    }
    w.close(CloseAs::Closed).expect("close");
    let h = one_hole_then_all(&store, run, 0, to);
    assert!(h.items.1 > 2048, "pieces of the run taken up again went: {h:?}");
}

/// Late items of [rx], each marked in its payload: item `n` at tick `at`.
fn push_late(w: &mut W<eventfull_store::StoreWriter>, n: u64, at: i64) {
    let mut payload = [9u8; 1024];
    payload[..8].copy_from_slice(&n.to_le_bytes());
    w.push(1, Tick(at), Tick(at + 1), 0, &payload).expect("a late push");
}

/// The run that holds the late items of `run`.
fn late_run(store: &Store, run: RunId) -> RunId {
    let has = |r: &RunId| *r != run && store.run_state(*r).is_some_and(|s| s.tracks.contains(&rx_id()));
    store.project().state().runs.keys().copied().find(has).expect("a run of late items")
}

/// Items open as a rule is set stay, also when the run is closed before the next push and a change before that one still waited
/// for its first chunk.
#[test]
fn items_open_at_a_rule_stay_through_a_close() {
    // the lengths let a chunk end at different places of the stretch without a rule
    for len in (100..=900).step_by(100) {
        let store = memory();
        let mut w = begin(&store);
        let run = w.id();
        let rule = window(None, Some(MIB));
        set(&store, run, rx_id(), Some(rule.clone()));
        push(&mut w, 0, 3000);
        set(&store, run, rx_id(), None);
        let end = 3000 + len;
        push(&mut w, 3000, end);
        set(&store, run, rx_id(), Some(rule));
        w.close(CloseAs::Closed).expect("close");
        let mut w = W::new(store.reopen(run, RunOptions::deterministic()).expect("taken up again"));
        let again = w.events(w.track_number(rx_id()).expect("a number")).expect("its track");
        w.events.insert(1, again);
        push(&mut w, end, 12_000);
        let (items, holes) = read(&store);
        assert!(holes.len() > 1, "gone before and behind them: {holes:?}");
        assert!((3000..end).all(|n| items.contains(&n)), "{len} recorded while no rule was in force: {holes:?}");
    }
}

/// Late items recorded before a rule, or while none was in force, stay: no change of the rule takes them along.
#[test]
fn late_items_from_before_a_rule_stay() {
    for turned_off in [false, true] {
        let store = memory();
        let mut w = begin(&store);
        let run = w.id();
        push(&mut w, 0, 2000);
        let rule = window(None, Some(MIB));
        if turned_off {
            set(&store, run, rx_id(), Some(rule.clone()));
            push_late(&mut w, 0, 3);
            set(&store, run, rx_id(), None);
        }
        for n in 1..=20 {
            push_late(&mut w, n, i64::try_from(10 * n).expect("small") + 3);
        }
        set(&store, run, rx_id(), Some(rule));
        for n in 21..5000 {
            push_late(&mut w, n, 10_003);
        }
        assert!(!store.dropped_by_rules(late_run(&store, run), rx_id()).is_empty(), "the rule lets late items go");
        let track = store.timeline().expect("timeline").track(rx_id()).expect("track");
        let items = track.items(None).expect("items").items;
        let held: BTreeSet<i64> = items.iter().map(|i| i.start).collect();
        for n in 1..=20 {
            assert!(held.contains(&(10 * n + 3)), "late item {n} was there before the rule: {turned_off}");
        }
    }
}

/// Late items go by the same rule, from pieces of their own in any order of tick: some entry names each number that went, and a
/// reader that asks for the ticks of one gets its hole.
#[test]
fn late_items_go_by_the_rule_too() {
    let store = memory();
    let mut w = begin(&store);
    let run = w.id();
    let rule = window(None, Some(MIB));
    set(&store, run, rx_id(), Some(rule.clone()));
    push(&mut w, 0, 1000);
    let mut ticks = Vec::new();
    let mut entries = BTreeMap::new();
    for n in 0..6000u64 {
        push(&mut w, 1000 + n, 1001 + n);
        // 100 to 900 items back, past those still open, in no order
        let at = i64::try_from(10 * (900 + n - (n * 7919) % 800)).expect("small") + 3;
        push_late(&mut w, n, at);
        ticks.push(at);
        // the store holds the newest entry of what went only, the track's own among them
        if n % 16 == 0 && n > 0 {
            see_dropped(&store, late_run(&store, run), &mut entries);
        }
    }
    let late = late_run(&store, run);
    see_dropped(&store, late, &mut entries);
    let state = store.run_state(late).expect("its state");
    assert_eq!(state.keep.rule(rx_id()).map(|r| &r.rule), Some(&rule), "the rule of the track's own run");
    let mut next = 0;
    for (first, end) in entries.into_values().flatten() {
        assert_eq!(first, next, "each number once, none left out");
        next = end;
    }
    assert!((3000..6000).contains(&next), "most of 6 MiB went: {next}");
    let track = store.timeline().expect("timeline").track(rx_id()).expect("track");
    let all = track.items(None).expect("items").items;
    let of_late: Vec<_> = all.iter().filter(|i| i.name.run() == late).collect();
    let sealed: BTreeSet<u64> = of_late
        .iter()
        .filter_map(|i| if let ItemName::Sealed(r) = i.name { Some(r.ordinal) } else { None })
        .collect();
    let numbered = next + of_late.len() as u64;
    assert_eq!(numbered, 6000, "each late item is held or named as gone");
    assert!(sealed.iter().copied().eq(next..next + sealed.len() as u64), "from the last hole on");
    let held: BTreeSet<u64> = of_late.iter().map(|i| u64::from_le_bytes(i.payload[..8].try_into().expect("eight"))).collect();
    let gone: Vec<i64> = (0..6000).zip(&ticks).filter(|(n, _)| !held.contains(n)).map(|(_, at)| *at).collect();
    assert_eq!(gone.len() as u64, next);
    for at in gone.iter().step_by(97) {
        let span = TickSpan::new(Tick(*at), Tick(at + 1)).expect("a span");
        let read = track.items(Some(span)).expect("items");
        let told = read
            .holes
            .iter()
            .any(|h| matches!(h.why, HoleWhy::Dropped(k) if k.why == KeepHoleWhy::PastWindow(rule.window)));
        assert!(told, "tick {at}: {:?}", read.holes);
    }
    w.close(CloseAs::Closed).expect("close");
}

/// At the limit of kept stretches the oldest that holds nothing gives way, one with a late item left never: with none the new one
/// is refused, and told as not kept.
#[test]
fn a_late_item_keeps_its_stretch_at_the_limit() {
    let store = memory();
    let mut w = begin(&store);
    let run = w.id();
    set(&store, run, rx_id(), Some(window(None, Some(2 * MIB))));
    push(&mut w, 0, 9000);
    push_late(&mut w, 0, 5);
    let keep = |from: i64| {
        let span = TickSpan::new(Tick(from), Tick(from + 10)).expect("a span");
        store.call(CallOwned::KeptStretch(KeptStretchOwned {
            run,
            spans: vec![KeptSpan { track: rx_id(), span }],
            by: NamedByOwned::Hand,
            item: None,
            why: None,
            instead_of: None,
        }))
    };
    let kept = |from: i64| match keep(from).expect("kept") {
        EntryRef::Fact(at) => at,
        other @ EntryRef::Project(_) => panic!("a fact: {other:?}"),
    };
    let (with_late, empty) = (kept(0), kept(20));
    for n in 2..i64::try_from(KEPT_STRETCHES_MAX).expect("small") {
        kept(1_000_000 + 20 * n);
    }
    let last = kept(5_000_000);
    let now = |at| store.run_state(run).expect("run").keep.kept.contains_key(&at);
    assert_eq!((now(with_late), now(empty), now(last)), (true, false, true));
    let refused = keep(6_000_000).expect_err("none gives way");
    assert!(matches!(refused, StoreError::Project(_)), "{refused:?}");
    assert!(now(with_late), "the late item keeps its stretch");
    let told = &store.run_state(run).expect("run").keep.not_kept[&rx_id()];
    assert_eq!(told.iter().map(|n| (n.count, n.why)).collect::<Vec<_>>(), [(1, NotKeptWhy::TooMany)]);
}

/// Over many windows the bytes held stay under what [KeepRule] states: the window, a batch and two pieces with their definitions,
/// counted at each push; the entries of what went are counted apart.
#[test]
fn many_windows_stay_under_the_bound() {
    for (bytes, piece, batch) in [(2 * MIB, MIB, 1), (64 * MIB, 2 * MIB, 8)] {
        let store = memory();
        let mut w = begin(&store);
        set(&store, w.id(), rx_id(), Some(window(None, Some(bytes))));
        let held = || store.memory_held().expect("a memory store").expect("held").bytes;
        let empty = held();
        // a piece is counted past its definitions, and ends with the chunk that fills it
        let whole = piece + 2 * MIB / 8;
        let bound = bytes + (batch + 2) * whole;
        let (mut most, items) = (0, 6 * bytes / 1024 + 20_000);
        for at in (0..items).step_by(64) {
            push(&mut w, at, at + 64);
            most = most.max(held() - empty);
        }
        let entries = store.dropped_by_rules(w.id(), rx_id());
        assert_eq!(entries.len(), 1, "all that went is one hole");
        assert!(most > bytes, "the window is held whole: {most}");
        assert!(most <= bound, "{} MiB: {most} held, {bound} at most", bytes / MIB);
    }
}

/// A reader at work while the pieces it reads go: each read gives every item outside the hole it tells of, once, and none of
/// other bytes.
#[test]
fn a_reader_inside_the_part_that_goes_reads_items_or_the_hole() {
    let store = memory();
    let mut w = begin(&store);
    set(&store, w.id(), rx_id(), Some(window(None, Some(MIB))));
    push(&mut w, 0, 200);
    let done = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|s| {
        let reader = s.spawn(|| {
            let mut holes = 0;
            loop {
                let last = done.load(std::sync::atomic::Ordering::Acquire);
                let track = store.timeline().expect("timeline").track(rx_id()).expect("track");
                let got = match track.items(None) {
                    // a piece went after the timeline was taken: a reader takes it anew
                    Err(StoreError::NoLongerHeld { .. }) if !last => continue,
                    got => got.expect("items"),
                };
                let numbers: Vec<u64> = got.items.iter().map(|i| u64::from_le_bytes(i.payload[..8].try_into().expect("eight"))).collect();
                assert!(numbers.windows(2).all(|p| p[0] + 1 == p[1]), "one after the other");
                let end = got.holes.iter().map(|h| match h.why {
                    HoleWhy::Dropped(k) => k.items.1,
                    why => panic!("nothing else is missing: {why:?}"),
                });
                let end = end.max().unwrap_or(0);
                assert_eq!(numbers.first(), Some(&end), "from the hole on");
                holes += u64::from(end > 0);
                if last {
                    return holes;
                }
            }
        });
        for at in (200..20_000).step_by(50) {
            push(&mut w, at, at + 50);
        }
        done.store(true, std::sync::atomic::Ordering::Release);
        assert!(reader.join().expect("the reader") > 0, "it met the hole");
    });
}

/// What a kept stretch holds stays and the store says how much that is, while what comes after it goes; once let go it goes too.
#[test]
fn a_kept_stretch_stays_and_is_told() {
    let store = memory();
    let mut w = begin(&store);
    let run = w.id();
    set(&store, run, rx_id(), Some(window(None, Some(MIB))));
    push(&mut w, 0, 100);
    let span = TickSpan::new(Tick(100), Tick(200)).expect("a span");
    let kept = store.call(CallOwned::KeptStretch(KeptStretchOwned {
        run,
        spans: vec![KeptSpan { track: rx_id(), span }],
        by: NamedByOwned::Hand,
        item: None,
        why: None,
        instead_of: None,
    }));
    let EntryRef::Fact(kept) = kept.expect("kept") else {
        panic!("a fact")
    };
    push(&mut w, 100, 9000);
    let (_, holes) = read(&store);
    let [HoleWhy::Dropped(h)] = holes[..] else {
        panic!("one hole: {holes:?}")
    };
    assert_eq!(one_hole_then_all(&store, run, h.items.0, 9000), h);
    assert!((20..2100).contains(&h.items.0) && h.items.1 > 6000, "all but its piece and the window: {h:?}");
    let [held] = store.held_past_rule()[..] else {
        panic!("told: {:?}", store.held_past_rule())
    };
    assert_eq!((held.track, held.by, held.kept_max), (rx_id(), KeptBy::Stretch(Some(kept)), 64 * MIB));
    assert!((MIB / 2..3 * MIB).contains(&held.bytes), "what the stretch holds: {held:?}");
    store.call(CallOwned::HoldKept(HoldKept { of: kept, held: false })).expect("let go");
    push(&mut w, 9000, 12_000);
    let h = one_hole_then_all(&store, run, 0, 12_000);
    assert!(h.items.1 > 9000, "{h:?}");
    assert_eq!(store.held_past_rule(), []);
}

/// An entry written, its bytes still in the file, as a kill between the two leaves it: they are never read again, at any open.
/// The store's own entries end where a chunk does, as at 1024; one that ends within a chunk hides its items from the timeline.
#[test]
fn bytes_left_after_their_entry_are_never_read() {
    for end in [1000, 1024] {
        bytes_left(end);
    }
}

fn bytes_left(end: u64) {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let store = memory();
    let mut w = begin(&store);
    let run = w.id();
    store.spill(&path).expect("moved");
    let rule = window(None, Some(MIB));
    let EntryRef::Fact(by) = store.set_keep_rule(None, (run, rx_id()), rule.clone()).expect("a rule").entry else {
        panic!("a fact")
    };
    store
        .call(CallOwned::KeepRuleFrom(KeepRuleFrom { run, track: rx_id(), next: 0 }))
        .expect("from the first");
    push(&mut w, 0, 3000);
    let spans = vec![DroppedSpan {
        span: TickSpan::new(Tick(0), Tick(i64::try_from(10 * end).expect("small"))).expect("a span"),
        first: 0,
        end,
        bytes: Bytes::new(MIB),
    }];
    let gone = DroppedOwned {
        run,
        track: rx_id(),
        rule: by,
        spans,
        why: DropWhyOwned::PastWindow(rule.window),
        overview: None,
    };
    store.call(CallOwned::Dropped(gone)).expect("an entry");
    store.project().flush().expect("in the file");
    // the file as a kill leaves it here
    let left = dir.path().join("left.wwt");
    std::fs::copy(&path, &left).expect("a copy");
    for _ in 0..2 {
        let again = Store::open(&left, StoreOptions::deterministic()).expect("open");
        let (items, holes) = read(&again);
        assert_eq!(items.first(), Some(&end), "nothing before the hole's end");
        let HoleWhy::Dropped(h) = holes[0] else { panic!("{holes:?}") };
        assert_eq!((h.items, h.why), ((0, end), KeepHoleWhy::PastWindow(rule.window)));
        // a track's own chain too
        let opened = again.read_run(run).expect("the run");
        let chain = opened.chain_of(rx_id());
        let all = TickSpan::new(Tick(0), Tick(i64::MAX)).expect("a span");
        let count = chain.event_reads(rx_id()).expect("reads").count(all).expect("a count");
        let (held, gone) = if end == 1024 {
            (1024, std::iter::once(0..1024).collect())
        } else {
            (2048, vec![])
        };
        assert_eq!((count.items, count.lost, count.lost_at_ends, count.dropped_between), (held, 0, vec![], gone));
        drop(opened);
        again.close().expect("closed");
    }
}

/// A move that finds no room on the disk leaves the store in memory as it was: readable, written on, its rule at work.
#[cfg(unix)]
#[test]
fn a_move_without_room_changes_nothing() {
    let dir = tempfile::tempdir().expect("a folder");
    let (store, mut w, h) = past_its_window();
    let run = w.id();
    let full = eventfull_testfork::FileSizeMax::set(MIB);
    store.spill(&dir.path().join("full.wwt")).expect_err("no room");
    drop(full);
    assert_eq!(store.spilled_to(), None);
    assert_eq!(one_hole_then_all(&store, run, 0, 9000), h);
    push(&mut w, 9000, 13_000);
    let on = one_hole_then_all(&store, run, 0, 13_000);
    assert!(on.items.1 > 9000, "the rule lets go on: {on:?}");
    let path = dir.path().join("p.wwt");
    store.spill(&path).expect("moved");
    w.close(CloseAs::Closed).expect("close");
    store.close().expect("closed");
    assert_in_file(&path, run, (&on, 13_000));
}
