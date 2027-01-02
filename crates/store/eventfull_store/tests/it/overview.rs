//! The overview left of what a keep rule let go of (CORE-277): what the samples lay between and how many items there were, its
//! bytes, and that no read takes it for data.

use std::num::NonZeroU32;
use std::path::Path;

use eventfull_core::{CallOwned, KeepRule, KeepWindow, OverviewHeldOwned, RunId, SetKeepRule, TrackId};
use eventfull_store::{CloseAs, Follow, HoleWhy, OverviewRead, RunOptions, SeriesChain, Store, StoreOptions, StoreWriter};
use eventfull_time::{Tick, TickSpan};
use exact_units::{Bytes, Nanos};
use ww_tape::{Element, ElementDesc};

use crate::common::{self, W};
use crate::keep_window::{MIB, begin, memory, push, read, rx_id, window};

const MS: i64 = 1_000_000;
const MINUTE: u64 = 60_000_000_000;
const HOUR: i64 = 3_600_000 * MS;

fn open(root: &Path) -> Store {
    Store::open(&common::project_path(root), StoreOptions::deterministic()).expect("the project")
}

fn span(from: i64, to: i64) -> TickSpan {
    TickSpan::new(Tick(from), Tick(to)).expect("a span")
}

fn columns(n: u32) -> NonZeroU32 {
    NonZeroU32::new(n).expect("some")
}

/// All of the overview of `ticks`, asked for until no more comes.
fn overview(store: &Store, key: (RunId, TrackId), ticks: TickSpan, n: u32) -> OverviewRead {
    for _ in 0..100 {
        let read = store.overview(key, ticks, columns(n));
        if !read.has_more {
            assert!(!read.lacks_some, "all of it reads");
            return read;
        }
    }
    panic!("it never ends");
}

fn set(store: &Store, (run, track): (RunId, TrackId), rule: KeepRule) {
    store.call(CallOwned::SetKeepRule(SetKeepRule { run, track, rule: Some(rule) })).expect("a rule");
}

/// Sample `n` of a millisecond's series: a fast wave whose height goes up and down over some minutes.
fn sample(n: i64) -> i32 {
    let height = i32::try_from((n / 1000) % 600 + 10).expect("small");
    let wave = i32::try_from((n * 37) % 21 - 10).expect("small");
    height * wave
}

fn samples(from: i64, to: i64) -> Vec<i32> {
    (from..to).map(sample).collect()
}

/// A run of `store` with a series of a sample each millisecond in pieces of its own, nothing in it.
pub(crate) fn series(store: &Store, rule: KeepRule) -> (W<StoreWriter>, (RunId, TrackId)) {
    let mut w = W::new(store.begin_run(&common::run_record(8), RunOptions::deterministic()).expect("begin"));
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let def = crate::refresh::ms_series(0);
    w.chain = SeriesChain::Pieces;
    w.add_series_track(&def, Tick(0), eventfull_store::default_codec(ElementDesc::of(Element::I32)))
        .expect("series");
    let key = (w.id(), crate::series::id(&def));
    store.set_current(key.0).expect("current");
    set(store, key, rule);
    (w, key)
}

/// The one hole of the series `key`, by its rule, and how many samples are read besides.
fn hole(store: &Store, key: (RunId, TrackId)) -> (TickSpan, u64) {
    let track = store.timeline().expect("timeline").track(key.1).expect("track");
    let m = track.series_merge().expect("a series");
    let [hole] = m.holes[..] else { panic!("one hole: {:?}", m.holes) };
    // the same while it is followed from its chain, as a lane reads it
    let chain = store.read_run(key.0).expect("the run reads");
    let followed = track.series_merge_with(&[(key.0, chain.chain_of(key.1))]).expect("a series");
    assert_eq!(followed.holes, m.holes, "a run followed has its hole too");
    assert!(matches!(hole.why, HoleWhy::Dropped(_)), "{hole:?}");
    let all = track.series().expect("series").samples::<i32>(span(0, i64::MAX)).expect("samples");
    let read = all.iter().map(|p| p.read.runs.iter().map(|r| r.values.len() as u64).sum::<u64>()).sum();
    assert!(
        track.series().expect("series").samples::<i32>(hole.span).expect("samples").iter().all(|p| p
            .read
            .runs
            .iter()
            .all(|r| r.values.is_empty())),
        "a read of what went answers with no sample"
    );
    (hole.span, read)
}

/// Checks that `read` tells of each sample from 0 up to `end` once, and of each span what the samples in it lay between.
fn tells_the_samples(read: &OverviewRead, from: i64, end: i64) {
    assert_eq!(read.numbers(), 1);
    let mut at = from;
    for (i, s) in read.spans().iter().enumerate() {
        assert_eq!(s.span.start().0, at * MS, "span {i} follows");
        let next = s.span.end().0 / MS;
        assert_eq!(s.count, u64::try_from(next - at).expect("forward"), "span {i}");
        let of = samples(at, next);
        let (min, max) = (of.iter().min().expect("one"), of.iter().max().expect("one"));
        let r = read.range(i, 0).expect("a range");
        assert_eq!((r.min, r.max), (f64::from(*min), f64::from(*max)), "span {i}");
        let mean = of.iter().map(|v| f64::from(*v)).sum::<f64>() / of.len() as f64;
        assert!((r.mean - mean).abs() < 0.01, "span {i}: {} is {mean}", r.mean);
        at = next;
    }
    assert_eq!(at, end, "up to the end");
}

/// An hour of a series with a minute held: what went has its envelope, in few bytes, and is a hole to every read.
fn an_hour_with_a_minute_held(store: &Store, again: impl FnOnce(W<StoreWriter>) -> Option<Store>) {
    let rule = window(Some(MINUTE), None);
    let (mut w, key) = series(store, rule);
    for minute in 0..60 {
        w.push_samples(20, &samples(minute * 60_000, (minute + 1) * 60_000)).expect("samples");
        w.seal_all().expect("sealed");
    }
    let (gone, held) = hole(store, key);
    assert!(gone.start().0 == 0 && gone.end().0 >= 56 * 60_000 * MS, "all but some minutes went: {gone:?}");
    let all = overview(store, key, span(0, HOUR), 1000);
    assert!((400..=2002).contains(&all.spans().len()), "{} spans", all.spans().len());
    tells_the_samples(&all, 0, gone.end().0 / MS);
    // zoomed in, its nodes themselves: a 64th of the window at most
    let near = overview(store, key, span(20 * 60_000 * MS, 21 * 60_000 * MS), 1000);
    assert!(near.spans().iter().all(|s| s.count <= 60_000 / 64), "{:?}", near.spans().first());
    tells_the_samples(&near, near.spans()[0].span.start().0 / MS, near.spans().last().expect("one").span.end().0 / MS);
    // 32 bytes for each 512 samples, and where a piece ends one more
    let bytes = store.overview_bytes(key).get();
    let nodes = u64::try_from(gone.end().0 / MS / 512).expect("forward");
    assert!((nodes * 32..nodes * 32 * 11 / 10).contains(&bytes), "{bytes} bytes for {nodes} nodes");
    if let Some(store) = again(w) {
        let (gone_now, held_now) = hole(&store, key);
        assert!(gone_now.end() >= gone.end() && held_now <= held, "nothing came back");
        tells_the_samples(&overview(&store, key, span(0, HOUR), 1000), 0, gone_now.end().0 / MS);
    }
}

#[test]
fn an_hour_in_memory_leaves_its_envelope() {
    let store = memory();
    an_hour_with_a_minute_held(&store, |w| {
        w.close(CloseAs::Closed).expect("close");
        None
    });
}

#[test]
fn an_hour_in_a_file_leaves_its_envelope_and_reads_it_opened_anew() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    an_hour_with_a_minute_held(&store, |w| {
        w.close(CloseAs::Closed).expect("close");
        Some(Store::open_read(&common::project_path(root.path()), StoreOptions::deterministic(), Follow::OnRefresh).expect("read"))
    });
}

/// A memory project moved to a file takes its overview along.
#[test]
fn a_project_that_moves_to_a_file_keeps_its_overview() {
    let root = tempfile::tempdir().expect("scratch");
    let store = memory();
    let (mut w, key) = series(&store, window(Some(MINUTE), None));
    for minute in 0..30 {
        w.push_samples(20, &samples(minute * 60_000, (minute + 1) * 60_000)).expect("samples");
        w.seal_all().expect("sealed");
    }
    let before = overview(&store, key, span(0, HOUR), 500);
    assert!(before.spans().len() > 100, "{}", before.spans().len());
    let path = root.path().join("p.wwt");
    store.spill(&path).expect("moved");
    assert_eq!(overview(&store, key, span(0, HOUR), 500), before);
    w.close(CloseAs::Closed).expect("close");
    store.close().expect("closed");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("open");
    assert_eq!(overview(&store, key, span(0, HOUR), 500), before, "opened anew");
}

/// The bytes of a memory project and a compact of a project file take the overview along.
#[test]
fn written_bytes_and_a_compact_keep_the_overview() {
    let root = tempfile::tempdir().expect("scratch");
    let fill = |w: &mut W<StoreWriter>, from: i64| {
        for minute in from..from + 30 {
            w.push_samples(20, &samples(minute * 60_000, (minute + 1) * 60_000)).expect("samples");
            w.seal_all().expect("sealed");
        }
    };
    let store = memory();
    let (mut w, key) = series(&store, window(Some(MINUTE), None));
    fill(&mut w, 0);
    w.close(CloseAs::Closed).expect("close");
    let all = |store: &Store| overview(store, key, span(0, HOUR), 500);
    let before = all(&store);
    assert!(before.spans().len() > 100, "{}", before.spans().len());
    let path = root.path().join("bytes.wwt");
    let mut bytes = Vec::new();
    store.write_file_bytes(&mut bytes).expect("written");
    std::fs::write(&path, bytes).expect("a file");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("open");
    assert_eq!(all(&store), before, "in the bytes");

    // a run hidden gives a compact something to do
    let options = RunOptions { nonce: 1, ..RunOptions::deterministic() };
    let mut w = store.begin_run(&common::run_record(8), options).expect("begin");
    let other = w.id();
    w.close(CloseAs::Closed).expect("close");
    store.delete_run(other).expect("hidden");
    assert_eq!(store.compact().expect("compacted").runs, [other]);
    assert_eq!(all(&store), before, "after a compact");
    store.close().expect("closed");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("open");
    assert_eq!(all(&store), before, "opened anew");
}

/// Items leave their number in each stretch of time, and nothing of what they said.
fn items_leave_their_counts(store: &Store) {
    let mut w = begin(store);
    let key = (w.id(), rx_id());
    set(store, key, window(None, Some(4 * MIB)));
    push(&mut w, 0, 20_000);
    let (_, holes) = read(store);
    let [HoleWhy::Dropped(h)] = holes[..] else {
        panic!("one hole: {holes:?}")
    };
    let all = overview(store, key, span(0, 200_000), 100);
    assert_eq!(all.numbers(), 0, "no number of theirs");
    assert_eq!(all.range(0, 0), None);
    let mut at = 0;
    for s in all.spans() {
        assert_eq!(s.span.start().0, at, "one follows the other");
        assert_eq!(s.count, u64::try_from((s.span.end().0 - at) / 10).expect("forward"), "{s:?}");
        at = s.span.end().0;
    }
    assert_eq!(at, h.span.end().0, "up to where the data is there again");
    assert_eq!(all.spans().iter().map(|s| s.count).sum::<u64>(), h.items.1);
    let bytes = store.overview_bytes(key).get();
    assert!(bytes > 0 && bytes <= (h.items.1 / 8 + 16) * 12, "{bytes}");
}

#[test]
fn items_leave_their_counts_in_memory() {
    items_leave_their_counts(&memory());
}

#[test]
fn items_leave_their_counts_in_a_file() {
    let root = tempfile::tempdir().expect("scratch");
    items_leave_their_counts(&open(root.path()));
}

/// A rule without an overview leaves none from then on; what was left before stays, and an undo of the entry brings the setting back.
#[test]
fn a_rule_without_an_overview_leaves_none_and_is_undone() {
    let store = memory();
    let mut w = begin(&store);
    let key = (w.id(), rx_id());
    let rule = window(None, Some(4 * MIB));
    assert!(rule.overview, "on by default");
    set(&store, key, KeepRule { overview: false, ..rule.clone() });
    push(&mut w, 0, 20_000);
    assert!(!store.dropped_by_rules(key.0, key.1).is_empty(), "it went");
    assert_eq!(store.overview_bytes(key), Bytes::new(0));
    assert!(overview(&store, key, span(0, i64::MAX), 100).is_empty());
    set(&store, key, rule);
    push(&mut w, 20_000, 30_000);
    let some = overview(&store, key, span(0, i64::MAX), 100);
    assert!(some.spans()[0].span.start().0 > 0, "from the new rule on");
    store.undo().expect("undone");
    assert!(!store.keep_rule(key).expect("a rule").overview, "the setting before");
    let before = store.overview_bytes(key);
    push(&mut w, 30_000, 40_000);
    assert_eq!(store.overview_bytes(key), before, "none added");
    assert!(before.get() > 0, "and none taken away");
}

/// However much is recorded, an overview grows by the logarithm of it past its share, and its parts stay few.
#[test]
fn an_overview_stays_within_its_bound() {
    let store = memory();
    let mut w = begin(&store);
    let key = (w.id(), rx_id());
    // the share of a small window is 64 KiB
    set(&store, key, window(None, Some(MIB)));
    let mut bytes = Vec::new();
    for k in 0..40 {
        push(&mut w, k * 10_000, (k + 1) * 10_000);
        bytes.push(store.overview_bytes(key).get());
    }
    let gone = store.dropped_by_rules(key.0, key.1).iter().map(|h| h.items.1).max().expect("some");
    let all = overview(&store, key, span(0, i64::MAX), 1000);
    assert_eq!(all.spans().iter().map(|s| s.count).sum::<u64>(), gone, "none is left out");
    let most = *bytes.last().expect("one");
    assert!(most > 64 << 10, "past its share: {bytes:?}");
    assert!(most < (64 * 3) << 10, "{bytes:?}");
    let (first, last) = (bytes[19] - bytes[9], bytes[39] - bytes[29]);
    assert!(last * 2 <= first.max(1) * 2, "it grows no faster than before: {bytes:?}");
    let state = store.run_state(key.0).expect("its run");
    let parts = &state.keep.overviews[&key.1];
    assert!(parts.len() < 32, "{} parts", parts.len());
    let here = parts.values().filter(|p| matches!(p.held, OverviewHeldOwned::Here(_))).count();
    assert!(here <= 9, "{here} in entries");
}

/// A window of time and of bytes goes by the one reached first: its nodes are as fine as that asks for.
#[test]
fn a_rule_of_time_and_bytes_makes_the_finer_nodes() {
    let store = memory();
    let window = KeepWindow { age: Some(Nanos::new(MINUTE)), bytes: Some(Bytes::new(MIB)) };
    let rule = KeepRule::new(window, Bytes::new(1), Bytes::new(64 * MIB));
    let (mut w, key) = series(&store, rule);
    for minute in 0..20 {
        w.push_samples(20, &samples(minute * 60_000, (minute + 1) * 60_000)).expect("samples");
        w.seal_all().expect("sealed");
    }
    let (gone, _) = hole(&store, key);
    let near = overview(&store, key, span(0, 60_000 * MS), 60_000);
    assert!(near.spans().iter().all(|s| s.count <= 60_000 / 64), "{:?}", near.spans().first());
    tells_the_samples(&overview(&store, key, span(0, HOUR), 300), 0, gone.end().0 / MS);
}

/// Two channels keep apart, and their values are in the unit: the scale is taken.
#[test]
fn channels_keep_apart_in_their_unit() {
    let store = memory();
    let mut w = W::new(store.begin_run(&common::run_record(8), RunOptions::deterministic()).expect("begin"));
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let ms = exact_units::Ratio64::new(1_000_000, 1).expect("positive");
    let two = ww_tape::SampleShape::new(ElementDesc::of(Element::I16), 2);
    let def = crate::series::series_track(20, 1, "two", two, ms, exact_units::Magnitude::pow10(-3));
    w.chain = SeriesChain::Pieces;
    w.add_series_track(&def, Tick(0), eventfull_store::default_codec(ElementDesc::of(Element::I16)))
        .expect("series");
    let key = (w.id(), crate::series::id(&def));
    store.set_current(key.0).expect("current");
    set(&store, key, window(Some(MINUTE), None));
    for _ in 0..20 {
        let frames: Vec<i16> = (0..60_000)
            .map(|n| i16::try_from(n % 100).expect("small"))
            .flat_map(|n| [n, -5000 - n % 50])
            .collect();
        w.push_samples(20, &frames).expect("samples");
        w.seal_all().expect("sealed");
    }
    let all = overview(&store, key, span(0, HOUR), 200);
    assert_eq!(all.numbers(), 2);
    assert!(all.spans().len() > 50, "{}", all.spans().len());
    for i in 0..all.spans().len() {
        let (a, b) = (all.range(i, 0).expect("the first"), all.range(i, 1).expect("the second"));
        assert!((a.min - 0.0).abs() < 1e-9 && (a.max - 0.099).abs() < 1e-9, "{a:?}");
        assert!((b.min + 5.049).abs() < 1e-9 && (b.max + 5.0).abs() < 1e-9, "{b:?}");
        assert!(all.range(i, 2).is_none(), "no third");
    }
}

/// The bytes of an overview count as the other bytes of a memory project do.
#[test]
fn an_overview_lies_in_the_budget_of_its_project() {
    let grown = |overview: bool| {
        let store = memory();
        let (mut w, key) = series(&store, KeepRule { overview, ..window(Some(MINUTE), None) });
        for minute in 0..30 {
            w.push_samples(20, &samples(minute * 60_000, (minute + 1) * 60_000)).expect("samples");
            w.seal_all().expect("sealed");
        }
        (store.memory_held().expect("in memory").expect("held").bytes, store.overview_bytes(key).get())
    };
    let ((without, none), (with, bytes)) = (grown(false), grown(true));
    assert_eq!(none, 0);
    assert!(bytes > 32 * 1000, "{bytes}");
    assert!(with - without >= bytes, "{with} bytes, {without} without the {bytes} of the overview");
}
