//! The timeline: layers of runs over ranges merged on read, live and from disk, read again in a fresh process.

use std::collections::BTreeMap;
use std::process::{Command, Stdio};

use eventfull_core::{ClockSpan, EventsDef, Layer, RunId, RunRecordOwned};
use eventfull_store::{Aborted, Covered, Missing, Owner, RunOptions, Store, StoreOptions, StoreRoots, Timeline, TrackState};
use eventfull_time::{Tick, TickSpan};
use proptest::prelude::*;

use crate::common::{self, HOST};
use crate::live::{options, track_id};

const ROLE: &str = "EVENTFULL_TEST_TIMELINE_ROOT";

fn session(n: u64) -> StoreOptions {
    StoreOptions { session: Some(n), ..StoreOptions::deterministic() }
}

fn span(a: i64, b: i64) -> TickSpan {
    TickSpan::new(Tick(a), Tick(b)).expect("ordered")
}

fn on_host(a: i64, b: i64) -> ClockSpan {
    ClockSpan { clock: HOST, span: span(a, b) }
}

fn record(seed: u64, covers: Option<ClockSpan>) -> RunRecordOwned {
    RunRecordOwned { covers, ..common::run_record(seed) }
}

/// A run of `record` with one events track holding an instant at each of `starts`, in the order given, its payload
/// the seed; not finished.
fn begin(store: &Store, record: &RunRecordOwned, opts: RunOptions, starts: &[i64]) -> common::W<eventfull_store::StoreWriter> {
    let mut w = common::W::new(store.begin_run(record, opts).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&common::track(1, 1, "rx", "a", EventsDef::INSTANTS)).expect("track");
    let payload = record.producer.git_sha.clone();
    for s in starts {
        w.push(1, Tick(*s), Tick(*s), 0, payload.as_bytes()).expect("push");
    }
    w
}

fn write(store: &Store, record: &RunRecordOwned, starts: &[i64]) -> RunId {
    let w = begin(store, record, options(4, 0), starts);
    let id = w.dir().id();
    w.finish().expect("finish");
    id
}

fn starts_and_runs(t: &Timeline) -> Vec<(i64, RunId)> {
    let items = t.track(track_id()).expect("track").items(None).expect("items");
    assert_eq!(items.stopped, None);
    items.items.iter().map(|i| (i.item.start, i.run)).collect()
}

/// A timeline as text: (start, run) of every item, and (start, end, run) of each covered span.
type Seen = (Vec<(i64, String)>, Vec<(i64, i64, String)>);

fn run_name(r: RunId) -> String {
    format!("{:02x}{:02x}.{}", r.record[0], r.record[1], r.nonce)
}

/// The timeline of [track_id] in the store at `root` as a fresh process reads it: (start, run) of every item, then
/// the coverage of `query`.
fn read_elsewhere(root: &std::path::Path, query: TickSpan) -> Seen {
    let mut cmd = Command::new(std::env::current_exe().expect("the test binary"));
    cmd.args(["timeline::reader_child", "--exact", "--ignored", "--nocapture", "--test-threads=1"]);
    for (k, _) in std::env::vars_os() {
        if k.to_str().is_some_and(|k| k.starts_with("CARGO") || k.starts_with("NEXTEST")) {
            cmd.env_remove(k);
        }
    }
    cmd.env(ROLE, root).env("EVENTFULL_TEST_QUERY", format!("{} {}", query.start().0, query.end().0));
    let out = cmd.stdin(Stdio::null()).stderr(Stdio::null()).output().expect("run the reader");
    assert!(out.status.success(), "the reader failed");
    let text = String::from_utf8(out.stdout).expect("text");
    let (mut items, mut cover) = (Vec::new(), Vec::new());
    for line in text.lines() {
        let w: Vec<&str> = line.split_whitespace().collect();
        match w[..] {
            ["item", s, r] => items.push((s.parse().expect("a tick"), r.to_owned())),
            ["cover", a, b, r] => cover.push((a.parse().expect("a tick"), b.parse().expect("a tick"), r.to_owned())),
            _ => {}
        }
    }
    (items, cover)
}

#[test]
#[ignore = "the child of the fresh-process tests; does nothing when run alone"]
fn reader_child() {
    let Some(root) = std::env::var_os(ROLE) else { return };
    let q: Vec<i64> = std::env::var("EVENTFULL_TEST_QUERY")
        .expect("a query")
        .split(' ')
        .map(|s| s.parse().expect("a tick"))
        .collect();
    let store = Store::open(StoreRoots::one(root), session(99)).expect("open");
    let t = store.timeline().expect("timeline");
    // libtest starts the line this one ends
    println!();
    for (s, r) in starts_and_runs(&t) {
        println!("item {s} {}", run_name(r));
    }
    for c in t.coverage(track_id(), span(q[0], q[1])).expect("coverage") {
        let who = c.owner.map_or("none".into(), |o| run_name(o.run));
        println!("cover {} {} {who}", c.span.start().0, c.span.end().0);
    }
}

/// What [read_elsewhere] gives for this process's timeline.
fn as_read(t: &Timeline, query: TickSpan) -> Seen {
    let items = starts_and_runs(t).into_iter().map(|(s, r)| (s, run_name(r))).collect();
    let cover = t
        .coverage(track_id(), query)
        .expect("coverage")
        .into_iter()
        .map(|c| (c.span.start().0, c.span.end().0, c.owner.map_or("none".into(), |o| run_name(o.run))))
        .collect();
    (items, cover)
}

fn present(run: RunId) -> Option<Owner> {
    Some(Owner { run, state: TrackState::Present })
}

#[test]
fn a_range_rerun_layers_over_the_old_run() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let old = write(&store, &record(1, None), &(0..20).collect::<Vec<_>>());
    let rerun = write(&store, &record(2, None), &[8, 9, 10, 11, 30]);
    let layers = [Layer { run: old, range: None }, Layer { run: rerun, range: Some(on_host(5, 15)) }];
    store.set_pointer(&[track_id()], &layers, Aborted::Refuse).expect("pointer");
    let t = store.timeline().expect("timeline");
    let mut want: Vec<(i64, RunId)> = (0..5).map(|s| (s, old)).collect();
    want.extend([8, 9, 10, 11].map(|s| (s, rerun)));
    want.extend((15..20).map(|s| (s, old)));
    assert_eq!(starts_and_runs(&t), want, "the rerun owns its range, the old run the rest; 30 is nobody's");
    assert_eq!(
        t.coverage(track_id(), span(0, 40)).expect("coverage"),
        [
            Covered { span: span(0, 5), owner: present(old) },
            Covered { span: span(5, 15), owner: present(rerun) },
            Covered { span: span(15, 20), owner: present(old) },
            Covered { span: span(20, 40), owner: None },
        ]
    );
    let t = t.track(track_id()).expect("track");
    assert_eq!(t.current(), [rerun, old]);
    let ranged = t.items(Some(span(9, 16))).expect("items");
    assert_eq!(ranged.items.iter().map(|i| i.item.start).collect::<Vec<_>>(), [9, 10, 11, 15]);
    store.close().expect("close");
    let query = span(0, 40);
    assert_eq!(
        read_elsewhere(root.path(), query),
        as_read(
            &Store::open(StoreRoots::one(root.path()), session(2)).expect("open").timeline().expect("timeline"),
            query
        )
    );
}

#[test]
fn a_live_run_over_older_data_shows_both() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let old = write(&store, &record(1, None), &(0..10).collect::<Vec<_>>());
    let w = begin(&store, &record(2, None), options(4, 0), &(6..16).collect::<Vec<_>>());
    let live = w.dir().id();
    let layers = [Layer { run: old, range: None }, Layer { run: live, range: None }];
    store.set_pointer(&[track_id()], &layers, Aborted::Refuse).expect("pointer");
    let mut want: Vec<(i64, RunId)> = (0..6).map(|s| (s, old)).collect();
    want.extend((6..16).map(|s| (s, live)));
    assert_eq!(starts_and_runs(&store.timeline().expect("timeline")), want, "sealed and open items of the live run");
    let t = store.timeline().expect("timeline").track(track_id()).expect("track");
    assert_eq!(t.layers[1].reach, Some(span(6, 16)), "a live run reaches what it holds");
    w.finish().expect("finish");
    store.close().expect("close");
    let query = span(0, 20);
    let (items, cover) = read_elsewhere(root.path(), query);
    assert_eq!(items, want.iter().map(|(s, r)| (*s, run_name(*r))).collect::<Vec<_>>());
    assert_eq!(cover, [(0, 6, run_name(old)), (6, 16, run_name(live)), (16, 20, "none".into())]);
}

#[test]
fn late_items_read_in_place_from_the_backfill_run() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let w = begin(&store, &record(1, None), options(2, 0), &[0, 10, 20, 30, 40, 50, 5, 15, 25, 60]);
    let main = w.dir().id();
    store.set_current(main).expect("current");
    let read = |t: &Timeline| starts_and_runs(t).into_iter().map(|(s, r)| (s, r == main)).collect::<Vec<_>>();
    let want: Vec<(i64, bool)> = [
        (0, true),
        (5, false),
        (10, true),
        (15, false),
        (20, true),
        (25, false),
        (30, true),
        (40, true),
        (50, true),
        (60, true),
    ]
    .into();
    assert_eq!(read(&store.timeline().expect("timeline")), want, "live, with the backfill run inside its run");
    w.finish().expect("finish");
    store.close().expect("close");
    let fresh = Store::open(StoreRoots::one(root.path()), session(2)).expect("open");
    assert_eq!(read(&fresh.timeline().expect("timeline")), want, "from the files, the backfill run found by its id");
    let (items, _) = read_elsewhere(root.path(), span(0, 1));
    assert_eq!(items.iter().map(|(s, _)| *s).collect::<Vec<_>>(), want.iter().map(|(s, _)| *s).collect::<Vec<_>>());
}

#[test]
fn a_run_that_is_gone_keeps_its_range_as_a_hole() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let old = write(&store, &record(1, None), &(0..10).collect::<Vec<_>>());
    let gone = write(&store, &record(2, None), &[3, 4]);
    let other = write(&store, &record(3, None), &[7]);
    let layers = [
        Layer { run: old, range: None },
        Layer { run: gone, range: Some(on_host(2, 5)) },
        Layer { run: other, range: None },
    ];
    store.set_pointer(&[track_id()], &layers, Aborted::Refuse).expect("pointer");
    std::fs::remove_dir_all(root.path().join(eventfull_store::layout::run_dir_name(&gone))).expect("lost by hand");
    let t = store.timeline().expect("timeline");
    let starts: Vec<i64> = starts_and_runs(&t).into_iter().map(|(s, _)| s).collect();
    assert_eq!(starts, [0, 1, 5, 6, 7, 8, 9], "nothing of the gone run, and no old data in its place");
    let track = t.track(track_id()).expect("track");
    assert_eq!(track.layers[1].state, TrackState::Missing(Missing::Gone));
    assert_eq!(
        t.coverage(track_id(), span(2, 5)).expect("coverage"),
        [Covered {
            span: span(2, 5),
            owner: Some(Owner { run: gone, state: TrackState::Missing(Missing::Gone) })
        }]
    );
    assert_eq!(
        t.coverage(track_id(), span(7, 7)).expect("instant")[0].owner,
        present(other),
        "an instant asks one tick"
    );
}

#[test]
fn what_a_run_covers_hides_older_items_it_found_nothing_in() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let old = write(&store, &record(1, None), &(0..10).collect::<Vec<_>>());
    let rerun = write(&store, &record(2, Some(on_host(0, 100))), &[2]);
    store
        .set_pointer(
            &[track_id()],
            &[Layer { run: old, range: None }, Layer { run: rerun, range: None }],
            Aborted::Refuse,
        )
        .expect("pointer");
    assert_eq!(starts_and_runs(&store.timeline().expect("timeline")), [(2, rerun)]);
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 12, ..ProptestConfig::default() })]

    /// Runs of random items in random order, under random layers: the timeline matches the naive model, the newest
    /// layer reaching an item's start owning it.
    #[test]
    fn the_timeline_matches_a_naive_model(
        runs in prop::collection::vec(prop::collection::vec(0i64..60, 1..30), 1..4),
        ranges in prop::collection::vec(prop::option::of((0i64..60, 0i64..60)), 1..5),
        query in (0i64..70, 0i64..70),
    ) {
        let root = tempfile::tempdir().expect("scratch");
        let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
        let mut runs = runs;
        // in order: items out of order go to backfill runs, at most four deep
        runs.iter_mut().for_each(|r| r.sort_unstable());
        let ids: Vec<RunId> = runs.iter().enumerate().map(|(i, starts)| write(&store, &record(10 + i as u64, None), starts)).collect();
        let layers: Vec<Layer> = ranges
            .iter()
            .enumerate()
            .map(|(i, r)| Layer { run: ids[i % ids.len()], range: r.map(|(a, b)| on_host(a.min(b), a.max(b))) })
            .collect();
        store.set_pointer(&[track_id()], &layers, Aborted::Refuse).expect("pointer");
        store.close().expect("close");
        let store = Store::open(StoreRoots::one(root.path()), session(2)).expect("fresh");
        let by_run: BTreeMap<RunId, &Vec<i64>> = ids.iter().copied().zip(runs.iter()).collect();
        let reach = |l: &Layer| -> Option<(i64, i64)> {
            match l.range {
                Some(r) => Some((r.span.start().0, r.span.end().0)),
                None => by_run.get(&l.run).map(|s| (*s.iter().min().expect("one"), s.iter().max().expect("one") + 1)),
            }
        };
        let owner = |t: i64| layers.iter().rev().find(|l| reach(l).is_some_and(|(a, b)| a <= t && t < b)).map(|l| l.run);
        let q = span(query.0.min(query.1), query.0.max(query.1));
        let mut naive: Vec<(i64, RunId)> = Vec::new();
        for (run, starts) in &by_run {
            for s in starts.iter() {
                if owner(*s) == Some(*run) && q.overlaps(TickSpan::instant(Tick(*s))) {
                    naive.push((*s, *run));
                }
            }
        }
        naive.sort();
        let t = store.timeline().expect("timeline");
        let got: Vec<(i64, RunId)> = t.track(track_id()).expect("track").items(Some(q)).expect("items").items.iter().map(|i| (i.item.start, i.run)).collect();
        let mut got_sorted = got.clone();
        got_sorted.sort();
        prop_assert_eq!(&got, &got_sorted, "in order of start then run");
        prop_assert_eq!(got, naive);
        for c in t.coverage(track_id(), span(0, 70)).expect("coverage") {
            for tick in c.span.start().0..c.span.end().0 {
                prop_assert_eq!(c.owner.map(|o| o.run), owner(tick), "tick {}", tick);
            }
        }
    }
}

fn rx_identity() -> eventfull_core::TrackIdentityOwned {
    let key = ww_tape::track_key(0xabc, &[ww_tape::Segment::Name("rx")]);
    eventfull_core::TrackIdentityOwned::new(key, [("input".into(), "a".into())]).expect("unique names")
}

fn det_id() -> eventfull_core::TrackId {
    eventfull_store::describe::track_def_id(&common::track(2, 1, "det", "a", EventsDef::INSTANTS))
}

/// A run of track `det` that read track `rx` of `input` over each of `ranges`.
fn derived(store: &Store, seed: u64, input: RunId, ranges: &[(i64, i64)]) -> RunId {
    let mut rec = record(seed, None);
    rec.inputs.push(eventfull_core::InputReadOwned {
        run: input,
        tracks: ranges
            .iter()
            .map(|(a, b)| eventfull_core::TrackReadOwned { identity: rx_identity(), range: Some(on_host(*a, *b)) })
            .collect(),
    });
    let mut w = common::W::new(store.begin_run(&rec, options(4, 0)).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&common::track(2, 1, "det", "a", EventsDef::INSTANTS)).expect("track");
    w.push(2, Tick(1), Tick(1), 0, b"d").expect("push");
    let id = w.dir().id();
    w.finish().expect("finish");
    id
}

#[test]
fn an_input_is_stale_only_over_the_range_a_rerun_replaced() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    assert_eq!(rx_identity().id(), track_id());
    let capture = write(&store, &record(1, None), &(0..20).collect::<Vec<_>>());
    store.set_current(capture).expect("current");
    let det = derived(&store, 2, capture, &[(0, 4), (6, 9)]);
    store.set_current(det).expect("current");
    assert_eq!(store.timeline().expect("timeline").stale(det_id()).expect("stale"), []);
    let rerun = write(&store, &record(3, None), &[7]);
    store
        .set_pointer(
            &[track_id()],
            &[
                Layer { run: capture, range: None },
                Layer { run: rerun, range: Some(on_host(7, 12)) },
            ],
            Aborted::Refuse,
        )
        .expect("pointer");
    store.close().expect("close");
    let fresh = Store::open(StoreRoots::one(root.path()), session(2)).expect("open");
    let stale = fresh.timeline().expect("timeline").stale(det_id()).expect("stale");
    assert_eq!(
        stale,
        [eventfull_store::StaleInput {
            run: det,
            input: capture,
            track: track_id(),
            why: eventfull_store::Stale::Replaced(vec![Covered { span: span(7, 9), owner: present(rerun) }]),
        }],
        "only the second range read is replaced, and only from 7"
    );
}

#[test]
fn a_join_matches_items_of_two_runs_by_overlap() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let a = write(&store, &record(1, None), &[0, 10, 20]);
    let b = write(&store, &record(2, None), &[10, 21, 30]);
    store.close().expect("close");
    let fresh = Store::open(StoreRoots::one(root.path()), session(2)).expect("open");
    let join = fresh
        .timeline()
        .expect("timeline")
        .join(track_id(), a, b, None, eventfull_time::Ticks(1))
        .expect("join");
    let at = |r: &eventfull_core::ItemRef| r.ordinal;
    assert_eq!(join.matched.iter().map(|(x, y)| (at(x), at(y))).collect::<Vec<_>>(), [(1, 0), (2, 1)]);
    assert_eq!(join.dropped.iter().map(at).collect::<Vec<_>>(), [0]);
    assert_eq!(join.added.iter().map(at).collect::<Vec<_>>(), [2]);
    assert!(join.matched.iter().all(|(x, y)| x.run == a && y.run == b));
}

#[test]
fn a_pointer_merges_ticks_of_one_clock_only() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let a = write(&store, &record(1, None), &[0, 1]);
    let dev = ClockSpan { clock: common::DEV, span: span(0, 5) };
    let Err(e) = store.set_pointer(&[track_id()], &[Layer { run: a, range: Some(dev) }], Aborted::Refuse) else {
        panic!("a range on another clock")
    };
    assert!(
        matches!(
            e,
            eventfull_store::StoreError::Runs(eventfull_store::RunRefused::OtherClock { clock: common::DEV, .. })
        ),
        "{e}"
    );
    let covers = write(&store, &record(2, Some(dev)), &[3]);
    let Err(e) = store.set_pointer(&[track_id()], &[Layer { run: covers, range: None }], Aborted::Refuse) else {
        panic!("covers another clock")
    };
    assert!(
        matches!(e, eventfull_store::StoreError::Runs(eventfull_store::RunRefused::OtherClock { .. })),
        "{e}"
    );
    assert!(store.pointers().expect("pointers").is_empty());
}
