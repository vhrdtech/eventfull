//! The timeline: layers of runs over ranges merged on read, live and from disk, read again in a fresh process.

use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::process::{Command, Stdio};

use eventfull_core::{ClockSpan, Ends, EventsDef, ItemRef, RunId, RunRecordOwned};
use eventfull_store::{
    Aborted, CloseAs, Covered, HoleWhy, ItemName, Owner, ReadMode, Resolved, RunOptions, RunRefused, Store, StoreError, StoreOptions,
    Timeline, TimelineItem, TrackState,
};
use eventfull_time::{Tick, TickSpan, Ticks};
use proptest::prelude::*;

use crate::common::on_both;
use crate::common::{self, DEV, HOST, Layer};
use crate::live::{options, track_id};

const ROLE: &str = "EVENTFULL_TEST_TIMELINE_ROOT";
const SPANS: EventsDef = EventsDef { ends: Ends::Spans, flags: false };

fn open(at: &common::At, _n: u64) -> common::Opened {
    at.store(StoreOptions::deterministic())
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

fn refused(e: StoreError) -> RunRefused {
    match e {
        StoreError::Runs(r) => r,
        other => panic!("not a refusal of the runs: {other}"),
    }
}

/// A run of `record` with one spans track `rx` holding each of `items` (start, end) in the order given, on clock
/// `clock` (1 host, 2 device). Not finished.
fn begin_on(
    store: &Store,
    record: &RunRecordOwned,
    opts: RunOptions,
    items: &[(i64, i64)],
    clock: u32,
) -> (common::W<eventfull_store::StoreWriter>, Vec<(i64, i64)>) {
    let mut w = common::W::new(store.begin_run(record, opts).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_clock(&common::clock(DEV, "dev")).expect("clock");
    w.add_events_track(&common::track(1, clock, "rx", "a", SPANS)).expect("track");
    let payload = record.producer.git_sha.clone();
    let mut taken = Vec::new();
    for (s, e) in items {
        w.push(1, Tick(*s), Tick(*e), 0, payload.as_bytes()).expect("no item is refused");
        taken.push((*s, *e));
    }
    (w, taken)
}

fn begin(store: &Store, record: &RunRecordOwned, opts: RunOptions, starts: &[i64]) -> common::W<eventfull_store::StoreWriter> {
    let items: Vec<(i64, i64)> = starts.iter().map(|s| (*s, *s)).collect();
    begin_on(store, record, opts, &items, 1).0
}

fn write(store: &Store, record: &RunRecordOwned, starts: &[i64]) -> RunId {
    let w = begin(store, record, options(4, 0), starts);
    let id = w.id();
    w.close(CloseAs::Closed).expect("close");
    id
}

fn write_spans(store: &Store, record: &RunRecordOwned, items: &[(i64, i64)]) -> RunId {
    let (w, _) = begin_on(store, record, options(4, 0), items, 1);
    let id = w.id();
    w.close(CloseAs::Closed).expect("close");
    id
}

fn read(t: &Timeline, range: Option<TickSpan>) -> eventfull_store::TimelineItems {
    t.track(track_id()).expect("track").items(range).expect("items")
}

fn starts_and_runs(t: &Timeline) -> Vec<(i64, RunId)> {
    let items = read(t, None);
    assert_eq!(items.holes, [], "nothing missing");
    items.items.iter().map(|i| (i.start, i.run())).collect()
}

fn starts(items: &[TimelineItem]) -> Vec<i64> {
    items.iter().map(|i| i.start).collect()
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
    let store = Store::open(&common::project_path(std::path::Path::new(&root)), StoreOptions::deterministic()).expect("open");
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

#[expect(clippy::unnecessary_wraps, reason = "builds the optional owner a coverage span carries")]
fn present(run: RunId) -> Option<Owner> {
    Some(Owner { run, state: TrackState::Present })
}

fn layers(store: &Store, l: &[Layer]) {
    common::set_layers(store, track_id(), l, Aborted::Refuse);
}

fn whole(run: RunId) -> Layer {
    Layer { run, range: None }
}

fn ranged(run: RunId, a: i64, b: i64) -> Layer {
    Layer { run, range: Some(on_host(a, b)) }
}

#[test]
fn a_range_rerun_layers_over_the_old_run() {
    let root = common::At::file();
    let store = open(&root, 1);
    let old = write(&store, &record(1, None), &(0..20).collect::<Vec<_>>());
    let rerun = write(&store, &record(2, None), &[8, 9, 10, 11, 30]);
    layers(&store, &[whole(old), ranged(rerun, 5, 15)]);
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
    let track = t.track(track_id()).expect("track");
    assert_eq!(track.current(), [rerun, old]);
    assert_eq!(starts(&track.items(Some(span(9, 16))).expect("items").items), [9, 10, 11, 15]);
    drop(track);
    drop(t);
    store.close().expect("close");
    let query = span(0, 40);
    assert_eq!(read_elsewhere(root.path(), query), as_read(&open(&root, 2).timeline().expect("timeline"), query));
}

#[test]
fn a_live_run_over_older_data_shows_both() {
    let root = common::At::file();
    let store = open(&root, 1);
    let old = write(&store, &record(1, None), &(0..10).collect::<Vec<_>>());
    let w = begin(&store, &record(2, None), options(4, 0), &(6..16).collect::<Vec<_>>());
    let live = w.id();
    layers(&store, &[whole(old), ranged(live, 6, 16)]);
    let mut want: Vec<(i64, RunId)> = (0..6).map(|s| (s, old)).collect();
    want.extend((6..16).map(|s| (s, live)));
    let t = store.timeline().expect("timeline");
    assert_eq!(starts_and_runs(&t), want, "sealed and open items of the live run");
    let items = read(&t, None).items;
    assert!(
        items.iter().any(|i| i.name.is_provisional()) && items.iter().any(|i| i.run() == live && !i.name.is_provisional()),
        "open items are marked"
    );
    assert_eq!(
        t.track(track_id()).expect("track").layers[1].reach,
        Some(span(6, 16)),
        "a live run reaches what it holds"
    );
    drop(t);
    w.close(CloseAs::Closed).expect("close");
    store.close().expect("close");
    let (items, cover) = read_elsewhere(root.path(), span(0, 20));
    assert_eq!(items, want.iter().map(|(s, r)| (*s, run_name(*r))).collect::<Vec<_>>());
    assert_eq!(cover, [(0, 6, run_name(old)), (6, 16, run_name(live)), (16, 20, "none".into())]);
}

#[test]
fn late_items_read_in_place_from_the_backfill_run() {
    let root = common::At::file();
    let store = open(&root, 1);
    let w = begin(&store, &record(1, None), options(2, 0), &[0, 10, 20, 30, 40, 50, 5, 15, 25, 60]);
    let main = w.id();
    store.set_current(main).expect("current");
    let get = |t: &Timeline| starts_and_runs(t).into_iter().map(|(s, r)| (s, r == main)).collect::<Vec<_>>();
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
    assert_eq!(get(&store.timeline().expect("timeline")), want, "live, with the backfill run inside its run");
    w.close(CloseAs::Closed).expect("close");
    store.close().expect("close");
    assert_eq!(
        get(&open(&root, 2).timeline().expect("timeline")),
        want,
        "from the files, the backfill run found by its id"
    );
    let (items, _) = read_elsewhere(root.path(), span(0, 1));
    assert_eq!(items.iter().map(|(s, _)| *s).collect::<Vec<_>>(), want.iter().map(|(s, _)| *s).collect::<Vec<_>>());
}

on_both! {
fn equal_starts_in_a_run_and_its_backfill_come_run_first(b) {
    let root = common::At::new(b);
    let store = open(&root, 1);
    let w = begin(&store, &record(1, None), options(2, 0), &[0, 10, 20, 30, 10]);
    let main = w.id();
    w.close(CloseAs::Closed).expect("close");
    store.set_current(main).expect("current");
    drop(store);
    let items = read(&open(&root, 2).timeline().expect("timeline"), None).items;
    assert_eq!(starts(&items), [0, 10, 10, 20, 30]);
    assert_eq!(items[1].run(), main);
    assert_ne!(items[2].run(), main, "the late one, from the backfill run");
}
}

on_both! {
fn spans_across_a_layer_edge_stay_whole_with_the_run_owning_their_start(b) {
    let root = common::At::new(b);
    let store = open(&root, 1);
    let old = write_spans(&store, &record(1, None), &[(0, 4), (8, 14), (12, 18), (20, 25)]);
    let new = write_spans(&store, &record(2, None), &[(9, 11), (11, 22)]);
    layers(&store, &[whole(old), ranged(new, 10, 20)]);
    let t = store.timeline().expect("timeline");
    let got: Vec<(i64, i64, bool)> = read(&t, None).items.iter().map(|i| (i.start, i.end, i.run() == new)).collect();
    assert_eq!(
        got,
        [(0, 4, false), (8, 14, false), (11, 22, true), (20, 25, false)],
        "9 is old's tick, 12 the new run's"
    );
    let at_13: Vec<i64> = starts(&read(&t, Some(span(13, 13))).items);
    assert_eq!(at_13, [8, 11], "both spans that hold tick 13 show");
}
}

#[test]
fn an_instant_query_gives_the_items_that_contain_its_tick() {
    let root = common::At::file();
    let store = open(&root, 1);
    let run = write_spans(&store, &record(1, None), &[(3, 8), (5, 5), (8, 8), (8, 9)]);
    store.set_current(run).expect("current");
    let t = store.timeline().expect("timeline");
    let got = |q: i64| read(&t, Some(span(q, q))).items.iter().map(|i| (i.start, i.end)).collect::<Vec<_>>();
    assert_eq!(got(5), [(3, 8), (5, 5)], "an instant at the tick and a span over it");
    assert_eq!(got(8), [(8, 8), (8, 9)], "a span ending at the tick doesn't hold it");
    let r = common::RunAt::new(root.path(), run).open(eventfull_store::ReadMode::Prefix).expect("read");
    let from_chain: Vec<i64> = r.events.items(track_id(), Some(span(5, 5))).expect("items").items.iter().map(|i| i.start).collect();
    assert_eq!(from_chain, [3, 5], "the chain reader takes an instant the same way");
}

/// `record` with an input of run `of` naming no track: what a backfill run's record looks like.
fn shaped_like_a_backfill(record: &RunRecordOwned, of: RunId) -> RunRecordOwned {
    let mut r = record.clone();
    r.inputs.push(eventfull_core::InputReadOwned { run: of, tracks: Vec::new(), last_close: None });
    r
}

on_both! {
fn a_derived_run_whose_input_names_no_track_is_not_a_backfill_run(b) {
    let root = common::At::new(b);
    let store = open(&root, 1);
    let base = record(1, None);
    let r = write(&store, &base, &[0, 1, 2]);
    // the very record and nonce a backfill run of `r` would have: its id is the backfill run's
    let d = write(&store, &shaped_like_a_backfill(&base, r), &[1, 5]);
    store.set_current(r).expect("current");
    let t = store.timeline().expect("timeline");
    assert_eq!(starts_and_runs(&t), [(0, r), (1, r), (2, r)], "d's items are not read as late items of r");
    drop(t);
    store.close().expect("close");
    let store = open(&root, 2);
    store.delete_run(d).expect("d goes alone, it is no backfill run");
    assert!(!store.project().state().runs[&r].hidden, "r stays");
    assert_eq!(starts(&read(&store.timeline().expect("timeline"), None).items), [0, 1, 2]);
}
}

#[test]
fn damage_in_an_older_layer_leaves_a_hole_and_the_rest_reads() {
    let root = common::At::file();
    let store = open(&root, 1);
    let old = write(&store, &record(1, None), &(0..16).collect::<Vec<_>>());
    let new = write(&store, &record(2, None), &[5, 6]);
    layers(&store, &[whole(old), ranged(new, 5, 7)]);
    store.close().expect("close");
    // flip a byte inside the old run's second chunk (items 4 to 7)
    let r = common::RunAt::new(root.path(), old).open(eventfull_store::ReadMode::Prefix).expect("read");
    let c = r.events.chunks(track_id()).unwrap()[1];
    let piece = common::project_path(root.path());
    let mut bytes = std::fs::read(&piece).expect("piece");
    bytes[(c.offset + u64::from(c.len) / 2) as usize] ^= 0xff;
    std::fs::write(&piece, bytes).expect("damaged");
    let t = open(&root, 2).timeline().expect("timeline");
    let r = read(&t, None);
    assert_eq!(
        starts(&r.items),
        [0, 1, 2, 3, 5, 6, 8, 9, 10, 11, 12, 13, 14, 15],
        "only the old run's part of the damaged chunk is missing"
    );
    let holes: Vec<(RunId, TickSpan)> = r.holes.iter().map(|h| (h.run, h.span)).collect();
    assert_eq!(holes, [(old, span(4, 5)), (old, span(7, 8))], "cut around the newer layer's [5, 7)");
    assert!(r.holes.iter().all(|h| matches!(h.why, HoleWhy::Damaged(_))));
    let r = read(&t, Some(span(6, 12)));
    assert_eq!(r.holes.iter().map(|h| h.span).collect::<Vec<_>>(), [span(7, 8)], "and to the range read");
}

#[test]
fn a_read_that_fails_gives_what_it_found_then_the_error_then_goes_on() {
    let root = common::At::file();
    let store = open(&root, 1);
    let run = write(&store, &record(1, None), &(0..16).collect::<Vec<_>>());
    store.set_current(run).expect("current");
    store.close().expect("close");
    let store = open(&root, 2);
    let track = store.timeline().expect("timeline").track(track_id()).expect("track");
    let piece = common::project_path(root.path());
    let bytes = std::fs::read(&piece).expect("piece");
    let r = common::RunAt::new(root.path(), run).open(eventfull_store::ReadMode::Prefix).expect("read");
    // cut the file inside the third chunk (items 8 to 11): reading it fails, it is not damage
    let c = r.events.chunks(track_id()).unwrap()[2];
    std::fs::OpenOptions::new()
        .write(true)
        .open(&piece)
        .expect("open")
        .set_len(c.offset + 1)
        .expect("cut");
    let mut cursor = track.cursor(None).expect("cursor");
    let step = NonZeroUsize::new(100).expect("hundred");
    let first = cursor.next_batch(step).expect("what was read before").expect("items");
    assert_eq!((starts(&first.items), first.holes), ((0..8).collect::<Vec<_>>(), vec![]));
    assert!(cursor.next_batch(step).is_err(), "the chunk fails");
    assert!(cursor.next_batch(step).is_err(), "and again");
    std::fs::write(&piece, bytes).expect("put back");
    let rest = cursor.next_batch(step).expect("reads on").expect("items");
    assert_eq!(starts(&rest.items), (8..16).collect::<Vec<_>>(), "from where it failed, nothing twice");
    assert_eq!(cursor.next_batch(step).expect("done"), None);
}

on_both! {
fn a_put_on_another_clock_is_refused(b) {
    let root = common::At::new(b);
    let store = open(&root, 1);
    let host = write(&store, &record(1, None), &[0, 1, 2]);
    let (w, _) = begin_on(&store, &record(2, None), options(4, 0), &[(5, 5)], 2);
    let dev = w.id();
    w.close(CloseAs::Closed).expect("close");
    store.put(host, &[track_id()], None, Aborted::Refuse).expect("put");
    assert!(matches!(
        refused(store.put(dev, &[track_id()], None, Aborted::Refuse).expect_err("two clocks")),
        RunRefused::OtherClock { clock: HOST, .. }
    ));
    let dev_range = Layer {
        run: host,
        range: Some(ClockSpan { clock: DEV, span: span(0, 5) }),
    };
    assert!(matches!(
        refused(
            store
                .put(dev_range.run, &[track_id()], dev_range.range, Aborted::Refuse)
                .expect_err("a range on another clock")
        ),
        RunRefused::OtherClock { .. }
    ));
    assert_eq!(store.layers(track_id()).len(), 1, "no refused put went in");
}
}

on_both! {
fn what_a_run_covers_hides_older_items_it_found_nothing_in(b) {
    let root = common::At::new(b);
    let store = open(&root, 1);
    let old = write(&store, &record(1, None), &(0..10).collect::<Vec<_>>());
    let rerun = write(&store, &record(2, Some(on_host(0, 100))), &[2]);
    layers(&store, &[whole(old), whole(rerun)]);
    assert_eq!(starts_and_runs(&store.timeline().expect("timeline")), [(2, rerun)]);
}
}

on_both! {
fn a_track_holds_its_runs_after_the_timeline_is_dropped(b) {
    let root = common::At::new(b);
    let store = open(&root, 1);
    let a = write(&store, &record(1, None), &(0..8).collect::<Vec<_>>());
    let b = write(&store, &record(2, None), &[1]);
    store.set_current(a).expect("current");
    let track = store.timeline().expect("timeline").track(track_id()).expect("track");
    store.set_current(b).expect("current");
    common::withdraw_run(&store, a);
    store.delete_run(a).expect("delete");
    assert_eq!(starts(&track.items(None).expect("items").items), (0..8).collect::<Vec<_>>(), "the track holds it");
}
}

on_both! {
fn a_read_in_progress_keeps_its_pointers(b) {
    let root = common::At::new(b);
    let store = open(&root, 1);
    let a = write(&store, &record(1, None), &(0..40).collect::<Vec<_>>());
    let b = write(&store, &record(2, None), &[5]);
    store.set_current(a).expect("current");
    let mut cursor = store.timeline().expect("timeline").track(track_id()).expect("track").cursor(None).expect("cursor");
    let mut got = cursor.next_batch(NonZeroUsize::new(10).expect("ten")).expect("batch").expect("items").items;
    // between two steps of one cursor: another put, the run deleted
    store.set_current(b).expect("current");
    common::withdraw_run(&store, a);
    store.delete_run(a).expect("delete");
    while let Some(batch) = cursor.next_batch(NonZeroUsize::new(7).expect("seven")).expect("batch") {
        got.extend(batch.items);
    }
    assert_eq!(starts(&got), (0..40).collect::<Vec<_>>());
    assert!(got.iter().all(|i| i.run() == a), "the cursor holds its layers");
}
}

on_both! {
fn a_read_holds_about_one_chunk_per_source(b) {
    let root = common::At::new(b);
    let store = open(&root, 1);
    // every 100th tick, an item 50 ticks late: the backfill run's chunks of 64 each span about 100 of the run's
    let mut starts = Vec::new();
    for s in 0..20_000i64 {
        starts.push(s * 2);
        if s % 100 == 99 {
            starts.push(s * 2 - 101);
        }
    }
    let w = begin(&store, &record(1, None), options(64, 0), &starts);
    let a = w.id();
    w.close(CloseAs::Closed).expect("close");
    let b = write(&store, &record(2, None), &(10_000..10_100).collect::<Vec<_>>());
    layers(&store, &[whole(a), ranged(b, 10_000, 10_100)]);
    store.close().expect("close");
    let store = open(&root, 2);
    let track = store.timeline().expect("timeline").track(track_id()).expect("track");
    assert_eq!(track.layers[0].state, TrackState::Present);
    let mut cursor = track.cursor(None).expect("cursor");
    let (mut got, mut largest, mut late) = (Vec::new(), 0, 0);
    while let Some(batch) = cursor.next_batch(NonZeroUsize::new(100).expect("hundred")).expect("batch") {
        largest = largest.max(batch.items.len());
        late += batch.items.iter().filter(|i| i.run() != a && i.layer == a).count();
        got.extend(batch.items.iter().map(|i| i.start));
    }
    let mut want: Vec<i64> = starts.iter().copied().filter(|s| !(10_000..10_100).contains(s)).chain(10_000..10_100).collect();
    want.sort_unstable();
    assert_eq!((got.len(), largest), (want.len(), 100));
    assert_eq!(got, want, "in order of start");
    // those not past the newest sealed item went to the run's open chunk
    assert!(late > 128, "more than two backfill chunks, each over many of the run's: {late}");
    let held = cursor.stats().parts_held_max;
    assert!(held <= 3, "held {held} chunks at once");
}
}

/// The record of run `seed`, which read `ranges` of the track `reads` of run `input`, all of it for none.
pub(crate) fn derived_record(seed: u64, input: RunId, ranges: &[Option<(i64, i64)>], reads: &str) -> eventfull_core::RunRecordOwned {
    let mut rec = record(seed, None);
    let key = ww_tape::track_key(0xabc, &[ww_tape::Segment::Name(reads)]);
    let identity = eventfull_core::TrackIdentityOwned::new(key.get(), [("input".into(), "a".into())]).expect("unique names");
    rec.inputs.push(eventfull_core::InputReadOwned {
        run: input,
        tracks: ranges
            .iter()
            .map(|r| eventfull_core::TrackReadOwned { identity: identity.clone(), range: r.map(|(a, b)| on_host(a, b)) })
            .collect(),
        last_close: None,
    });
    rec
}

/// The run of `rec` begun with one item on the events track `label`, shown.
pub(crate) fn begin_derived(
    store: &Store,
    (rec, storage): (&eventfull_core::RunRecordOwned, eventfull_store::Storage),
    label: &str,
) -> common::W<eventfull_store::StoreWriter> {
    let options = eventfull_store::RunOptions { storage, ..options(4, 0) };
    let mut w = common::W::new(store.begin_run(rec, options).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&common::track(2, 1, label, "a", EventsDef::INSTANTS)).expect("track");
    w.push(2, Tick(1), Tick(1), 0, b"d").expect("push");
    w
}

/// A run of track `det` that read track `rx` of `input` over each of `ranges`, None for all of it.
fn derived(store: &Store, seed: u64, input: RunId, ranges: &[Option<(i64, i64)>], label: &str, reads: &str) -> RunId {
    let rec = derived_record(seed, input, ranges, reads);
    let w = begin_derived(store, (&rec, eventfull_store::Storage::default()), label);
    let id = w.id();
    w.close(CloseAs::Closed).expect("close");
    id
}

pub(crate) fn id_of(label: &str) -> eventfull_core::TrackId {
    eventfull_store::describe::track_def_id(&common::track(2, 1, label, "a", EventsDef::INSTANTS))
}

on_both! {
fn a_derived_run_being_written_says_how_far_it_has_come_through_its_inputs(b) {
    let root = common::At::new(b);
    let store = open(&root, 1);
    let capture = write(&store, &record(1, None), &(0..20).collect::<Vec<_>>());
    let mut rec = record(2, None);
    let key = ww_tape::track_key(0xabc, &[ww_tape::Segment::Name("rx")]);
    let identity = eventfull_core::TrackIdentityOwned::new(key.get(), [("input".into(), "a".into())]).expect("unique names");
    let read = |a, b| eventfull_core::TrackReadOwned { identity: identity.clone(), range: Some(on_host(a, b)) };
    rec.inputs.push(eventfull_core::InputReadOwned { run: capture, tracks: vec![read(0, 10), read(10, 20)], last_close: None });
    let mut w = common::W::new(store.begin_run(&rec, options(4, 0)).expect("begin"));
    let host = common::clock(HOST, "host");
    w.add_clock(&host).expect("clock");
    let run = w.id();
    let progress = || store.timeline().expect("timeline").progress(run).expect("a derived run being written");
    let before = progress();
    assert_eq!((before.edge, before.fraction()), (None, 0.0), "{before:?}");
    w.cover_to(&host, Tick(4));
    let first = progress();
    assert_eq!((first.input, first.reads), (track_id(), on_host(10, 20)), "the read furthest behind: {first:?}");
    assert_eq!((first.fraction(), first.remaining()), (0.0, Some(span(10, 20))));
    w.cover_to(&host, Tick(14));
    let second = progress();
    assert_eq!((second.done(), second.fraction(), second.remaining()), (Ticks(5), 0.5, Some(span(15, 20))));
    w.cover_to(&host, Tick(30));
    assert_eq!((progress().fraction(), progress().remaining()), (1.0, None), "past the end of what it reads");
    w.close(CloseAs::Closed).expect("close");
    assert_eq!(store.timeline().expect("timeline").progress(run), None, "a closed run has no progress");
    assert_eq!(store.timeline().expect("timeline").progress(capture), None, "nor a run that reads nothing");
}
}

on_both! {
fn an_input_is_stale_only_over_the_range_a_rerun_replaced(b) {
    let root = common::At::new(b);
    let store = open(&root, 1);
    let capture = write(&store, &record(1, None), &(0..20).collect::<Vec<_>>());
    store.set_current(capture).expect("current");
    let det = derived(&store, 2, capture, &[Some((0, 4)), Some((6, 9))], "det", "rx");
    let all = derived(&store, 3, capture, &[None], "all", "rx");
    store.set_current(det).expect("current");
    store.set_current(all).expect("current");
    assert_eq!(store.timeline().expect("timeline").stale(id_of("det")).expect("stale"), []);
    assert_eq!(
        store.timeline().expect("timeline").stale(id_of("all")).expect("stale"),
        [],
        "read all of a finished run"
    );
    let rerun = write(&store, &record(4, None), &[7]);
    layers(&store, &[whole(capture), ranged(rerun, 7, 12)]);
    store.close().expect("close");
    let fresh = open(&root, 2);
    let replaced = eventfull_store::Stale::Replaced(vec![Covered { span: span(7, 9), owner: present(rerun) }]);
    let t = fresh.timeline().expect("timeline");
    assert_eq!(
        t.stale(id_of("det")).expect("stale"),
        [eventfull_store::StaleInput { run: det, input: capture, track: track_id(), why: replaced }],
        "only the second range read is replaced, and only from 7"
    );
    let all_stale = t.stale(id_of("all")).expect("stale");
    assert_eq!(all_stale.len(), 1);
    assert_eq!(
        all_stale[0].why,
        eventfull_store::Stale::Replaced(vec![Covered { span: span(7, 12), owner: present(rerun) }])
    );
}
}

/// Why the results on the track `label` are stale.
pub(crate) fn whys(store: &Store, label: &str) -> Vec<eventfull_store::Stale> {
    let t = store.timeline().expect("timeline");
    t.stale(id_of(label)).expect("stale").into_iter().map(|s| s.why).collect()
}

on_both! {
fn a_result_that_follows_its_input_to_the_end_is_never_stale(b) {
    let root = common::At::new(b);
    let store = open(&root, 1);
    let mut input = begin(&store, &record(1, None), options(4, 0), &[0, 1]);
    store.set_current(input.id()).expect("current");
    // one reads all of the input, one a range it has not recorded yet
    let storage = eventfull_store::Storage::default;
    let all = begin_derived(&store, (&derived_record(2, input.id(), &[None], "rx"), storage()), "all");
    let ahead = begin_derived(&store, (&derived_record(3, input.id(), &[Some((0, 40))], "rx"), storage()), "ahead");
    store.set_current(all.id()).expect("current");
    store.set_current(ahead.id()).expect("current");
    assert_eq!((whys(&store, "all"), whys(&store, "ahead")), (vec![], vec![]), "waiting for the next live piece");
    input.push(1, Tick(10), Tick(10), 0, b"i").expect("push");
    input.push(1, Tick(11), Tick(11), 0, b"i").expect("push");
    input.close(CloseAs::Closed).expect("close");
    assert_eq!((whys(&store, "all"), whys(&store, "ahead")), (vec![], vec![]), "writing the rest");
    all.close(CloseAs::Closed).expect("close");
    ahead.close(CloseAs::Closed).expect("close");
    assert_eq!((whys(&store, "all"), whys(&store, "ahead")), (vec![], vec![]), "read to its end");
    store.close().expect("close");
    let again = open(&root, 2);
    assert_eq!((whys(&again, "all"), whys(&again, "ahead")), (vec![], vec![]), "in the next open");
}
}

on_both! {
fn an_input_written_on_after_a_result_ended_grew(b) {
    let root = common::At::new(b);
    let store = open(&root, 1);
    let mut input = begin(&store, &record(1, None), options(4, 0), &[0, 1]);
    input.seal_all().expect("seal");
    store.set_current(input.id()).expect("current");
    let all = derived(&store, 2, input.id(), &[None], "all", "rx");
    store.set_current(all).expect("current");
    assert_eq!(whys(&store, "all"), [], "the input is open, and holds what it held");
    input.push(1, Tick(10), Tick(10), 0, b"i").expect("push");
    input.seal_all().expect("seal");
    assert_eq!(whys(&store, "all"), [eventfull_store::Stale::Grew], "the input went on");
    input.close(CloseAs::Closed).expect("close");
    assert_eq!(whys(&store, "all"), [eventfull_store::Stale::Grew]);
    store.close().expect("close");
    assert_eq!(whys(&open(&root, 2), "all"), [eventfull_store::Stale::Grew], "in the next open");
}
}

on_both! {
fn an_input_closed_after_a_result_with_nothing_more_leaves_it_fresh(b) {
    let root = common::At::new(b);
    let store = open(&root, 1);
    let mut input = begin(&store, &record(1, None), options(4, 0), &[0, 1]);
    input.seal_all().expect("seal");
    store.set_current(input.id()).expect("current");
    let all = derived(&store, 2, input.id(), &[None], "all", "rx");
    store.set_current(all).expect("current");
    input.close(CloseAs::Closed).expect("close");
    assert_eq!(whys(&store, "all"), []);
    store.close().expect("close");
    assert_eq!(whys(&open(&root, 2), "all"), [], "in the next open");
}
}

on_both! {
fn a_result_aborted_while_its_input_was_written_may_have_read_less(b) {
    let root = common::At::new(b);
    let store = open(&root, 1);
    let input = begin(&store, &record(1, None), options(4, 0), &[0, 1]);
    store.set_current(input.id()).expect("current");
    let w = begin_derived(&store, (&derived_record(2, input.id(), &[None], "rx"), eventfull_store::Storage::default()), "all");
    store.set_current(w.id()).expect("current");
    input.close(CloseAs::Closed).expect("close");
    w.close(CloseAs::Aborted { why: "stopped" }).expect("close");
    assert_eq!(whys(&store, "all"), [eventfull_store::Stale::RangeUnknown]);
}
}

on_both! {
fn an_unranged_input_is_still_known_in_the_next_open(b) {
    let root = common::At::new(b);
    let store = open(&root, 1);
    let capture = write(&store, &record(1, None), &(0..20).collect::<Vec<_>>());
    store.set_current(capture).expect("current");
    let all = derived(&store, 3, capture, &[None], "all", "rx");
    store.set_current(all).expect("current");
    let rerun = write(&store, &record(4, None), &[7]);
    layers(&store, &[whole(capture), ranged(rerun, 7, 12)]);
    store.close().expect("close");
    let t = open(&root, 3).timeline().expect("timeline");
    let stale = t.stale(id_of("all")).expect("stale");
    assert_eq!(stale.len(), 1);
    assert_eq!(
        stale[0].why,
        eventfull_store::Stale::Replaced(vec![Covered { span: span(7, 12), owner: present(rerun) }]),
        "the start and finish read back: not RangeUnknown"
    );
}
}

on_both! {
fn an_input_track_with_no_pointer_is_its_own_answer(b) {
    let root = common::At::new(b);
    let store = open(&root, 1);
    let a = write(&store, &record(1, None), &[0, 1]);
    let b = derived(&store, 2, a, &[Some((0, 2))], "mid", "rx");
    let c = derived(&store, 3, b, &[Some((0, 2))], "top", "mid");
    store.set_current(c).expect("only the top is current");
    let stale = store.timeline().expect("timeline").stale(id_of("top")).expect("stale");
    assert_eq!(
        stale,
        [eventfull_store::StaleInput {
            run: c,
            input: b,
            track: id_of("mid"),
            why: eventfull_store::Stale::NoPointer
        }]
    );
}
}

on_both! {
fn a_join_matches_items_of_two_runs_by_overlap(b) {
    let root = common::At::new(b);
    let store = open(&root, 1);
    let a = write(&store, &record(1, None), &[0, 10, 20]);
    let b = write(&store, &record(2, None), &[10, 21, 30]);
    store.close().expect("close");
    let fresh = open(&root, 2);
    let join = fresh.timeline().expect("timeline").join(track_id(), a, b, None, Ticks(1)).expect("join");
    assert_eq!(join.states, (TrackState::Present, TrackState::Present));
    let join = join.collect().expect("results");
    let at = |r: &ItemName| r.sealed().expect("a finished run's items are sealed").ordinal;
    assert_eq!(join.matched.iter().map(|(x, y)| (at(x), at(y))).collect::<Vec<_>>(), [(1, 0), (2, 1)]);
    assert_eq!(join.dropped.iter().map(at).collect::<Vec<_>>(), [0]);
    assert_eq!(join.added.iter().map(at).collect::<Vec<_>>(), [2]);
    assert!(join.matched.iter().all(|(x, y)| x.run() == a && y.run() == b));
}
}

on_both! {
fn a_run_read_then_written_on_then_finished_reads_anew(b) {
    let root = common::At::new(b);
    let writer = open(&root, 1);
    let far = write(&writer, &record(9, None), &[1000]);
    let mut w = begin(&writer, &record(1, None), options(4, 0), &(0..8).collect::<Vec<_>>());
    let run = w.id();
    // the one opener of the project reads the run's sealed chunks as they are written
    let reader = &writer;
    let sealed = |r: &Store| -> Vec<u64> {
        let join = r.timeline().expect("timeline").join(track_id(), run, far, None, Ticks(0)).expect("join");
        let mut got: Vec<u64> = join
            .collect()
            .expect("results")
            .dropped
            .iter()
            .filter_map(ItemName::sealed)
            .map(|r| r.ordinal)
            .collect();
        got.sort_unstable();
        got
    };
    assert_eq!(sealed(reader), (0..8).collect::<Vec<_>>(), "two sealed chunks");
    for s in 8..16 {
        w.push(1, Tick(s), Tick(s), 0, b"x").expect("push");
    }
    assert_eq!(sealed(reader), (0..16).collect::<Vec<_>>(), "the chunks sealed since are read");
    w.push(1, Tick(16), Tick(16), 0, b"x").expect("push");
    w.close(CloseAs::Closed).expect("close");
    assert_eq!(sealed(reader), (0..17).collect::<Vec<_>>(), "and the last one, sealed at finish");
    let t = reader.timeline().expect("timeline");
    reader.set_current(run).expect("whole now");
    assert_eq!(starts(&read(&reader.timeline().expect("timeline"), None).items), (0..17).collect::<Vec<_>>());
    drop(t);
}
}

on_both! {
fn a_join_with_a_missing_run_is_refused(b) {
    let root = common::At::new(b);
    let store = open(&root, 1);
    let a = write(&store, &record(1, None), &[0]);
    let gone = RunId { record: [9; 16], nonce: 9 };
    let Err(e) = store.timeline().expect("timeline").join(track_id(), a, gone, None, Ticks(0)) else {
        panic!("a run that is not here")
    };
    assert_eq!(refused(e), RunRefused::NotFound { run: gone });
}
}

/// One item of the ground truth: the run folder holding it, the run of the layer it shows in, its depth below that
/// run (0 for the run's own) and the item.
#[derive(Debug, Clone)]
struct Truth {
    run: RunId,
    layer: RunId,
    depth: usize,
    item: eventfull_store::EventItem,
}

/// Every item of [track_id] in every run of the project under `root`, read from the file alone; a backfill run is
/// placed below its run by the store's note in its files.
fn ground_truth(root: &std::path::Path) -> Vec<Truth> {
    let mut parent = BTreeMap::new();
    let mut items = BTreeMap::new();
    let project = common::project(root);
    let runs: Vec<RunId> = project.state().runs.keys().copied().collect();
    project.close().expect("close");
    for run in runs {
        let dir = common::RunAt::new(root, run);
        let r = dir.open(eventfull_store::ReadMode::Prefix).expect("read");
        for n in &r.events.described().notes {
            if let eventfull_core::StoreNote::Backfill { of } = n {
                parent.insert(dir.id(), *of);
            }
        }
        items.insert(dir.id(), r.events.items(track_id(), None).map(|i| i.items).unwrap_or_default());
    }
    let mut out = Vec::new();
    for (run, its) in items {
        let (mut layer, mut depth) = (run, 0);
        while let Some(p) = parent.get(&layer) {
            layer = *p;
            depth += 1;
        }
        out.extend(its.into_iter().map(|item| Truth { run, layer, depth, item }));
    }
    out
}

/// The run of the newest layer reaching tick `t`, as the naive model has it: an unranged layer reaches from the
/// first start to past the last start and the latest end of its run's items, backfill runs' included.
fn naive_owner(truth: &[Truth], layers: &[Layer], t: i64) -> Option<RunId> {
    let reach = |l: &Layer| -> Option<(i64, i64)> {
        if let Some(r) = l.range {
            Some((r.span.start().0, r.span.end().0))
        } else {
            let mine = truth.iter().filter(|x| x.layer == l.run);
            let first = mine.clone().map(|x| x.item.start).min()?;
            let end = mine.map(|x| x.item.end.max(x.item.start + 1)).max()?;
            Some((first, end))
        }
    };
    layers.iter().rev().find(|l| reach(l).is_some_and(|(a, b)| a <= t && t < b)).map(|l| l.run)
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 48, ..ProptestConfig::default() })]

    /// Runs of random spans pushed in random order (late ones to the backfill run), under random
    /// layers: the timeline gives exactly the items the naive model takes from the files, in its order, and a join
    /// of two runs exactly the pairs a scan finds.
    #[test]
    fn the_timeline_matches_a_naive_model(
        runs in prop::collection::vec(prop::collection::vec((0i64..60, 0i64..6), 1..30), 1..4),
        ranges in prop::collection::vec(prop::option::of((0i64..60, 0i64..60)), 1..5),
        query in (0i64..70, 0i64..70),
        slack in 0i64..3,
    ) {
        let root = common::At::file();
        let store = open(&root, 1);
        let mut ids = Vec::new();
        for (i, items) in runs.iter().enumerate() {
            let items: Vec<(i64, i64)> = items.iter().map(|(s, len)| (*s, s + len)).collect();
            let (w, _) = begin_on(&store, &record(10 + i as u64, None), options(4, 0), &items, 1);
            ids.push(w.id());
            w.close(CloseAs::Closed).expect("close");
        }
        let layers: Vec<Layer> = ranges
            .iter()
            .enumerate()
            .map(|(i, r)| Layer { run: ids[i % ids.len()], range: r.map(|(a, b)| on_host(a.min(b), a.max(b))) })
            .collect();
        common::set_layers(&store, track_id(), &layers, Aborted::Refuse);
        // an unranged put hides every put before it
        let layers = layers[layers.iter().rposition(|l| l.range.is_none()).unwrap_or(0)..].to_vec();
        store.close().expect("close");
        let truth = ground_truth(root.path());
        let store = open(&root, 2);
        let q = span(query.0.min(query.1), query.0.max(query.1));
        let t = store.timeline().expect("timeline");
        let got = read(&t, Some(q));
        prop_assert_eq!(&got.holes, &vec![]);
        // a layer's run takes the slot of its first layer, as the merge does
        let slot = |run: RunId| layers.iter().position(|l| l.run == run).expect("a layer's run");
        let got: Vec<(i64, i64, RunId, RunId, u64)> =
            got.items.iter().map(|i| (i.start, i.end, i.run(), i.layer, i.name.sealed().expect("written whole").ordinal)).collect();
        let mut want: Vec<&Truth> = truth
            .iter()
            .filter(|x| naive_owner(&truth, &layers, x.item.start) == Some(x.layer) && span(x.item.start, x.item.end).overlaps(q))
            .collect();
        want.sort_by_key(|x| (x.item.start, slot(x.layer), x.depth, x.item.ordinal));
        let want: Vec<(i64, i64, RunId, RunId, u64)> =
            want.iter().map(|x| (x.item.start, x.item.end, x.run, x.layer, x.item.ordinal)).collect();
        prop_assert_eq!(got, want, "exactly these items, in this order");
        for c in t.coverage(track_id(), span(0, 70)).expect("coverage") {
            for tick in c.span.start().0..c.span.end().0 {
                prop_assert_eq!(c.owner.map(|o| o.run), naive_owner(&truth, &layers, tick), "tick {}", tick);
            }
        }
        // the join of the first and last run, each with its backfill runs, against every pair a scan finds
        let (a, b) = (ids[0], *ids.last().expect("one"));
        let join = t.join(track_id(), a, b, None, Ticks(slack)).expect("join").collect().expect("results");
        prop_assert_eq!(&join.holes, &vec![]);
        let key = |x: &Truth| (x.run, x.item.ordinal);
        let ticks = |x: &Truth| (x.item.start, if x.item.end > x.item.start { x.item.end - 1 } else { x.item.start });
        let matches = |x: &Truth, y: &Truth| {
            let ((xl, xh), (yl, yh)) = (ticks(x), ticks(y));
            xl - slack <= yh && yl <= xh + slack
        };
        let left: Vec<&Truth> = truth.iter().filter(|x| x.layer == a).collect();
        let right: Vec<&Truth> = truth.iter().filter(|x| x.layer == b).collect();
        let r = |j: &ItemName| { let s = j.sealed().expect("written whole"); (s.run, s.ordinal) };
        let mut pairs: Vec<_> = join.matched.iter().map(|(x, y)| (r(x), r(y))).collect();
        pairs.sort_unstable();
        let mut want_pairs: Vec<_> =
            left.iter().flat_map(|x| right.iter().filter(|y| matches(x, y)).map(|y| (key(x), key(y)))).collect();
        want_pairs.sort_unstable();
        prop_assert_eq!(pairs, want_pairs, "the pairs, by run and ordinal");
        let mut dropped: Vec<_> = join.dropped.iter().map(r).collect();
        dropped.sort_unstable();
        let mut want_dropped: Vec<_> = left.iter().filter(|x| !right.iter().any(|y| matches(x, y))).map(|x| key(x)).collect();
        want_dropped.sort_unstable();
        prop_assert_eq!(dropped, want_dropped);
        let mut added: Vec<_> = join.added.iter().map(r).collect();
        added.sort_unstable();
        let mut want_added: Vec<_> = right.iter().filter(|y| !left.iter().any(|x| matches(x, y))).map(|y| key(y)).collect();
        want_added.sort_unstable();
        prop_assert_eq!(added, want_added);
    }
}

/// Every item of a read as (start, end, payload), and whether the starts never go back.
fn sorted_view(items: &[TimelineItem]) -> (Vec<(i64, i64, Vec<u8>)>, bool) {
    let in_order = items.windows(2).all(|w| w[0].start <= w[1].start);
    let mut all: Vec<(i64, i64, Vec<u8>)> = items.iter().map(|i| (i.start, i.end, i.payload.clone())).collect();
    all.sort();
    (all, in_order)
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 64, ..ProptestConfig::default() })]

    /// Items pushed in any order, with any lateness, under any chunk size, window and flushes: none is refused, and
    /// the timeline gives every one back in order of start, live and from the files, whole and over ranges (instant
    /// ones too), under any read budget: 0 lets every chunk go as soon as another is held.
    #[test]
    fn items_in_any_order_read_back_in_order(
        items in prop::collection::vec((-1000i64..1000, 0i64..50), 1..400),
        chunk in 1u32..9,
        window in 0u32..5,
        seal_every in 0usize..60,
        cut_chunks in 0u64..4,
        ranges in prop::collection::vec((-1100i64..1100, 0i64..300), 0..4),
        budget in prop_oneof![Just(0usize), Just(600), Just(eventfull_store::READ_ALLOC_BYTES_MAX_DEFAULT)],
    ) {
        let root = common::At::file();
        let store = open_with_read_bytes(root.path(), 1, budget);
        let mut o = options(chunk, window);
        o.cut.chunks = exact_units::Count::new(cut_chunks);
        let mut w = common::W::new(store.begin_run(&record(1, None), o).expect("begin"));
        w.add_clock(&common::clock(HOST, "host")).expect("clock");
        w.add_events_track(&common::track(1, 1, "rx", "a", SPANS)).expect("track");
        let mut want: Vec<(i64, i64, Vec<u8>)> = Vec::new();
        for (i, (s, len)) in items.iter().enumerate() {
            let payload = (i as u32).to_le_bytes().to_vec();
            w.push(1, Tick(*s), Tick(s + len), 0, &payload).expect("never refused");
            want.push((*s, s + len, payload));
            if seal_every > 0 && i % seal_every == seal_every - 1 {
                w.seal_all().expect("seal");
            }
        }
        want.sort();
        let main = w.id();
        store.set_current(main).expect("current");
        let ranges: Vec<TickSpan> = ranges.iter().map(|(a, len)| TickSpan::new(Tick(*a), Tick(a + len)).expect("ordered")).collect();
        let check = |t: &Timeline, at: &str| -> Result<(), TestCaseError> {
            for range in std::iter::once(None).chain(ranges.iter().copied().map(Some)) {
                let read = read(t, range);
                prop_assert_eq!(&read.holes, &vec![]);
                let (got, in_order) = sorted_view(&read.items);
                prop_assert!(in_order, "{}: in order of start, {:?}", at, range);
                let shown: Vec<(i64, i64, Vec<u8>)> = want.iter().filter(|(s, e, _)| shows(*s, *e, range)).cloned().collect();
                prop_assert_eq!(&got, &shown, "{}: every item once, {:?}", at, range);
            }
            Ok(())
        };
        check(&store.timeline().expect("timeline"), "live")?;
        let done = w.close(CloseAs::Closed).expect("close");
        prop_assert!(done.backfill.as_ref().is_none_or(|b| b.backfill.is_none()), "one backfill run at most");
        store.close().expect("close");
        check(&open_with_read_bytes(root.path(), 2, budget).timeline().expect("timeline"), "files")?;
    }
}

/// Whether an item from `start` to `end` shows in a read of `range`, by the definition: they share a tick, or the
/// item is an instant inside it; an instant range at `t` holds the items containing `t`.
fn shows(start: i64, end: i64, range: Option<TickSpan>) -> bool {
    let Some(r) = range else { return true };
    let (a, b) = (r.start().0, r.end().0);
    if a == b {
        return if start == end { start == a } else { start <= a && a < end };
    }
    if start == end {
        a <= start && start < b
    } else {
        start < b && a < end
    }
}

/// A store whose reads hold at most about `bytes` decoded.
fn open_with_read_bytes(root: &std::path::Path, _n: u64, bytes: usize) -> Store {
    Store::open(
        &common::project_path(root),
        StoreOptions { read_alloc_bytes_max: bytes, ..StoreOptions::deterministic() },
    )
    .expect("open")
}

/// A run of 1000 items to 100 000 on track `def` and `late` items late by any amount, spread over all of it, in
/// backfill chunks of 8: each tick is under nearly every backfill chunk. Returns the writer and every start.
fn deeply_overlapping(store: &Store, def: EventsDef, late: usize) -> (common::W<eventfull_store::StoreWriter>, Vec<i64>) {
    let mut w = common::W::new(store.begin_run(&record(1, None), options(8, 0)).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&common::track(1, 1, "rx", "a", def)).expect("track");
    let mut want = Vec::new();
    for s in 0..1000i64 {
        w.push(1, Tick(s * 100), Tick(s * 100), 0, b"on time").expect("push");
        want.push(s * 100);
    }
    let mut x = 7u64;
    for _ in 0..late {
        x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        let s = ((x >> 33) % 99_000).cast_signed();
        w.push(1, Tick(s), Tick(s), 0, b"late").expect("never too late");
        want.push(s);
    }
    want.sort_unstable();
    (w, want)
}

/// Every start a read of `range` gives, in the order given, and what it decoded.
fn read_starts(store: &Store, range: Option<TickSpan>) -> (Vec<i64>, eventfull_store::ReadStats) {
    let track = store.timeline().expect("timeline").track(track_id()).expect("track");
    let mut cursor = track.cursor(range).expect("cursor");
    let mut got = Vec::new();
    while let Some(b) = cursor.next_batch(NonZeroUsize::new(64).expect("64")).expect("batch") {
        assert_eq!(b.holes, []);
        got.extend(b.items.iter().map(|i| i.start));
    }
    (got, cursor.stats())
}

/// A backfill run whose chunks all overlap each other: a read holds at most about `read_alloc_bytes_max` at once, live
/// (plus the open chunks) and from the files, and gives every item in order.
#[test]
fn a_read_of_heavily_overlapping_chunks_holds_a_bounded_number_of_bytes() {
    const BUDGET: usize = 4096;
    let root = common::At::file();
    let store = open_with_read_bytes(root.path(), 1, BUDGET);
    let (w, want) = deeply_overlapping(&store, SPANS, 4000);
    let main = w.id();
    store.set_current(main).expect("current");
    // a chunk of 8 items and the two open chunks fit in a quarter of the budget; a chunk let go takes its place and
    // what decodes it again, under 256 bytes
    let bound = |s: &eventfull_store::ReadStats| BUDGET + BUDGET / 4 + s.parts_parked_max * 256;
    let (got, stats) = read_starts(&store, None);
    assert_eq!(got, want, "live, in order");
    assert!(stats.bytes_held_max <= bound(&stats), "live: {stats:?}");
    w.close(CloseAs::Closed).expect("close");
    store.close().expect("close");
    let store = open_with_read_bytes(root.path(), 2, BUDGET);
    let (got, stats) = read_starts(&store, None);
    assert_eq!(got, want, "from the files, in order");
    assert!(stats.bytes_held_max <= bound(&stats), "files: {stats:?}");
    assert!(stats.bytes_held_max >= BUDGET / 2, "the overlap is deep enough to reach the bound: {stats:?}");
    assert!(stats.decode_bytes_max > 0, "a decode's block counts: {stats:?}");
    let depth = store.timeline().expect("timeline").track(track_id()).expect("track").overlap_depth();
    assert!(depth > 100, "the track says how deep: {depth}");
}

/// A read counts what it allocates: the lz4 payloads column a chunk decode fills and the payloads it keeps.
#[test]
fn a_read_counts_the_lz4_column_and_the_payloads_it_holds() {
    const PAYLOAD: usize = 1024;
    let root = common::At::file();
    let store = open_with_read_bytes(root.path(), 1, eventfull_store::READ_ALLOC_BYTES_MAX_DEFAULT);
    let mut w = common::W::new(store.begin_run(&record(1, None), options(8, 0)).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&common::track(1, 1, "rx", "a", SPANS)).expect("track");
    // zeros: lz4 shrinks them, so the chunks hold lz4 payloads columns
    for s in 0..64i64 {
        w.push(1, Tick(s * 10), Tick(s * 10 + 1), 0, &[0u8; PAYLOAD]).expect("push");
    }
    let main = w.id();
    w.close(CloseAs::Closed).expect("close");
    store.set_current(main).expect("current");
    let (got, stats) = read_starts(&store, None);
    assert_eq!(got.len(), 64);
    assert!(stats.decode_bytes_max >= 8 * PAYLOAD, "a chunk's decoded lz4 column: {stats:?}");
    assert!(stats.bytes_decompressed >= 64 * PAYLOAD as u64, "every column decompressed: {stats:?}");
    assert!(stats.bytes_read < 8 * PAYLOAD as u64, "the blocks hold them compressed: {stats:?}");
    assert!(stats.bytes_held_max >= 8 * PAYLOAD, "a chunk's payloads held: {stats:?}");
}

/// 1000 backfill chunks over one range: with the default budget a read decodes each chunk it reaches once, and only
/// the items it gives; a small range decodes the items in it, not the chunks' others.
#[test]
fn a_read_of_1000_overlapping_chunks_decodes_each_item_once() {
    let root = common::At::file();
    let store = open(&root, 1);
    let (w, want) = deeply_overlapping(&store, EventsDef::INSTANTS, 8000);
    let main = w.id();
    let done = w.close(CloseAs::Closed).expect("close");
    store.set_current(main).expect("current");
    let backfill = common::RunAt::new(root.path(), done.backfill.as_ref().expect("a backfill run").id);
    let mut all = Vec::new();
    for dir in [backfill, common::RunAt::new(root.path(), main)] {
        let r = dir.open(ReadMode::Prefix).expect("open");
        all.extend(r.events.chunks(track_id()).unwrap().iter().map(|c| (c.first_tick, c.last_tick, u64::from(c.len))));
    }
    assert!(all.len() >= 1000 + 125, "{} chunks", all.len());
    // instants: a chunk reaches from its first start to its last
    let reached = |a: i64, b: i64| -> (u64, u64) {
        let hit: Vec<_> = all.iter().filter(|c| c.0 < b && c.1 >= a).collect();
        (hit.len() as u64, hit.iter().map(|c| c.2).sum())
    };

    let (got, stats) = read_starts(&store, None);
    assert_eq!(got, want);
    assert_eq!(stats.items, want.len() as u64);
    assert_eq!(stats.items_decoded, stats.items, "each item decoded once: {stats:?}");
    assert_eq!(
        (stats.chunk_decodes, stats.bytes_read),
        reached(i64::MIN, i64::MAX),
        "each chunk read once: {stats:?}"
    );

    // a small range costs a decode of every chunk reaching into it: its block read, its lz4 column decompressed
    let range = span(50_000, 50_200);
    let (got, stats) = read_starts(&store, Some(range));
    let inside: Vec<i64> = want.iter().copied().filter(|s| (50_000..50_200).contains(s)).collect();
    assert_eq!(got, inside);
    assert_eq!(stats.items_decoded, stats.items, "only the items in range decoded: {stats:?}");
    let (decodes, bytes) = reached(50_000, 50_200);
    assert!(decodes > 900, "nearly every backfill chunk reaches into it: {decodes}");
    assert_eq!((stats.chunk_decodes, stats.bytes_read), (decodes, bytes), "each of those once: {stats:?}");
    assert!(
        stats.bytes_decompressed <= stats.chunk_decodes * 8 * 8,
        "at most 8 payloads of 8 bytes each: {stats:?}"
    );
}

/// Starts rising by `step` from `from` to `to`, with every fourth one late, anywhere in the range: a run with a
/// backfill run.
fn rising_with_late(from: i64, to: i64, step: i64) -> Vec<i64> {
    (from..to)
        .step_by(step as usize)
        .enumerate()
        .map(|(i, s)| {
            if i % 4 == 3 {
                from + ((i as u64).cast_signed() * 37) % (to - from)
            } else {
                s
            }
        })
        .collect()
}

#[test]
fn backfill_items_show_under_several_layers_where_their_layer_owns_them() {
    let root = common::At::file();
    let store = open_with_read_bytes(root.path(), 1, 0);
    let old_starts: Vec<i64> = (0..1000).step_by(10).collect();
    let mid_starts = rising_with_late(300, 700, 7);
    let top_starts = rising_with_late(450, 550, 3);
    let old = write(&store, &record(1, None), &old_starts);
    let mid = write(&store, &record(2, None), &mid_starts);
    let top = write(&store, &record(3, None), &top_starts);
    layers(&store, &[whole(old), ranged(mid, 300, 700), ranged(top, 450, 550)]);
    let owner = |s: i64| match s {
        450..550 => top,
        300..700 => mid,
        _ => old,
    };
    let mut want: Vec<(i64, RunId)> = [(old, &old_starts), (mid, &mid_starts), (top, &top_starts)]
        .into_iter()
        .flat_map(|(run, starts)| starts.iter().filter(move |s| owner(**s) == run).map(move |s| (*s, run)))
        .collect();
    want.sort_by_key(|(s, run)| (*s, record_of(&[old, mid, top], *run)));
    let timeline = store.timeline().expect("timeline");
    for range in [None, Some(span(400, 600)), Some(span(549, 551))] {
        let got = read(&timeline, range);
        assert_eq!(got.holes, [], "{range:?}");
        let got: Vec<(i64, RunId)> = got.items.iter().map(|i| (i.start, i.layer)).collect();
        let shown: Vec<(i64, RunId)> = want.iter().copied().filter(|(s, _)| shows(*s, *s, range)).collect();
        assert!(got.windows(2).all(|w| w[0].0 <= w[1].0), "{range:?}: in order of start");
        let mut sorted = got.clone();
        sorted.sort_by_key(|(s, run)| (*s, record_of(&[old, mid, top], *run)));
        assert_eq!(sorted, shown, "{range:?}");
    }
    let late = read(&timeline, None).items.iter().filter(|i| i.run() != i.layer).count();
    assert!(late > 10, "backfill items of mid and top show: {late}");
}

/// The place of `run` among `runs`: a sort key that doesn't depend on run ids.
fn record_of(runs: &[RunId], run: RunId) -> usize {
    runs.iter().position(|r| *r == run).expect("one of the runs")
}

/// The name of the item starting at `start` in a read of the current layers of the test track.
fn name_at(t: &Timeline, start: i64) -> ItemName {
    let items = read(t, None).items;
    items.iter().find(|i| i.start == start).map(|i| i.name).expect("an item starting there")
}

on_both! {
fn an_open_item_is_provisional_until_sealed_and_resolves_after_a_reorder(b) {
    let root = common::At::new(b);
    let store = open(&root, 1);
    let mut w = begin(&store, &record(1, None), options(4, 4), &[0, 10, 20, 30, 40, 50]);
    let main = w.id();
    store.set_current(main).expect("current");
    let t = store.timeline().expect("timeline");
    assert!(read(&t, None).items.iter().all(|i| i.name.is_provisional()), "nothing sealed: no item reference");
    let ItemName::Provisional(p) = name_at(&t, 40) else {
        panic!("open")
    };
    assert_eq!((p.run(), p.track(), p.start()), (main, track_id(), 40));
    // a later item with an earlier start goes before it: its ordinal moves
    w.push(1, Tick(35), Tick(35), 0, b"x").expect("push");
    let Resolved::Open(moved) = store.resolve(&p).expect("resolve") else {
        panic!("still open")
    };
    assert_ne!(moved, p, "a provisional is of the read that gave it");
    assert_eq!(moved.start(), 40);
    // 0..30 sealed, 35 on still open
    for s in [60, 70] {
        w.push(1, Tick(s), Tick(s), 0, b"x").expect("push");
    }
    let t = store.timeline().expect("timeline");
    let sealed = w.live().snapshot().tracks[&track_id()].sealed_items();
    assert_eq!(sealed, 4);
    for i in read(&t, None).items {
        match i.name {
            ItemName::Sealed(r) => assert!(r.ordinal < sealed, "{r:?} is sealed"),
            ItemName::Provisional(_) => assert!(i.start >= 35),
        }
    }
    assert!(matches!(store.resolve(&p).expect("resolve"), Resolved::Open(_)));
    w.close(CloseAs::Closed).expect("close");
    let Resolved::Sealed(r) = store.resolve(&p).expect("resolve") else {
        panic!("sealed at the finish")
    };
    assert_eq!(r, ItemRef { run: main, track: track_id(), ordinal: 5 }, "after 0, 10, 20, 30 and 35");
    assert_eq!(name_at(&store.timeline().expect("timeline"), 40), ItemName::Sealed(r));
}
}

on_both! {
fn a_late_item_open_in_the_backfill_run_is_provisional_and_seals_naming_that_run(b) {
    let root = common::At::new(b);
    let store = open(&root, 1);
    let mut w = begin(&store, &record(1, None), options(2, 0), &[0, 10, 20, 30, 40, 50, 5]);
    let main = w.id();
    store.set_current(main).expect("current");
    let t = store.timeline().expect("timeline");
    let ItemName::Provisional(p) = name_at(&t, 5) else {
        panic!("open in the backfill run")
    };
    let backfill = p.run();
    assert_ne!(backfill, main);
    assert!(matches!(name_at(&t, 10), ItemName::Sealed(r) if r.run == main), "the run's own sealed item");
    // an earlier late item goes before it and seals the backfill run's chunk
    w.push(1, Tick(3), Tick(3), 0, b"x").expect("push");
    let Resolved::Sealed(r) = store.resolve(&p).expect("resolve") else {
        panic!("sealed")
    };
    assert_eq!(r, ItemRef { run: backfill, track: track_id(), ordinal: 1 });
    let t = store.timeline().expect("timeline");
    assert_eq!(name_at(&t, 5), ItemName::Sealed(r));
    w.close(CloseAs::Closed).expect("close");
    assert_eq!(name_at(&store.timeline().expect("timeline"), 5), ItemName::Sealed(r), "stable after the finish");
}
}

#[test]
fn an_open_item_a_stopped_writer_never_sealed_is_gone_after_recovery() {
    // the project's next open recovers the run: a project file's
    let root = common::At::file();
    let first = open(&root, 1);
    let w = begin(&first, &record(1, None), options(8, 0), &(0..20).collect::<Vec<_>>());
    let id = w.id();
    first.set_current(id).expect("current");
    let ItemName::Provisional(p) = name_at(&first.timeline().expect("timeline"), 18) else {
        panic!("open")
    };
    drop(w);
    drop(first);
    let second = open(&root, 2);
    assert!(second.project().state().runs[&id].recovered, "recovered at the open");
    assert_eq!(second.resolve(&p).expect("resolve"), Resolved::Gone);
}

on_both! {
fn a_run_whose_track_holds_no_data_is_present_and_empty(b) {
    let root = common::At::new(b);
    let store = open(&root, 1);
    let old = write(&store, &record(1, None), &[0, 10, 20]);
    // the track is added and given nothing: no piece of the run defines it, its manifest lists it
    let empty = write(&store, &record(2, None), &[]);
    layers(&store, &[whole(old), whole(empty)]);
    let items = read(&store.timeline().expect("timeline"), None);
    assert_eq!(items.holes, [], "an empty track is present and empty");
    assert_eq!(starts(&items.items), [0; 0], "the unranged put hides the older run");
    layers(&store, &[whole(old), ranged(empty, 5, 15)]);
    let items = read(&store.timeline().expect("timeline"), None);
    assert_eq!(items.holes, [], "an empty track is present and empty");
    assert_eq!(starts(&items.items), [0, 20], "the empty run owns its range");
}
}

/// (start, payload) of every item of the state track the timeline gives, through a cursor; no holes.
fn state_items(t: &Timeline) -> Vec<(i64, Vec<u8>, bool)> {
    let mut cursor = t.track(common::state_id()).expect("track").cursor(None).expect("cursor");
    let mut out = Vec::new();
    while let Some(b) = cursor.next_batch(NonZeroUsize::new(2).expect("2")).expect("batch") {
        assert_eq!(b.holes, [], "nothing missing");
        out.extend(b.items.into_iter().map(|i| (i.start, i.payload, i.suspect)));
    }
    out
}

on_both! {
fn a_state_track_reads_in_the_timeline_live_and_finished(b) {
    let root = common::At::new(b);
    let store = open(&root, 1);
    let mut w = begin(&store, &record(1, None), options(4, 0), &[1, 2]);
    w.add_events_track(&common::state_track()).expect("state track");
    for (t, p) in [(5, b"a"), (8, b"b"), (12, b"a")] {
        w.push(2, Tick(t), Tick(t), 0, p).expect("put");
    }
    let run = w.id();
    store.put(run, &[common::state_id()], None, Aborted::Refuse).expect("put");
    let want = vec![(5, b"a".to_vec(), false), (8, b"b".to_vec(), false), (12, b"a".to_vec(), false)];
    assert_eq!(state_items(&store.timeline().expect("timeline")), want, "live, from the writer");
    w.close(CloseAs::Closed).expect("close");
    store.close().expect("close");
    assert_eq!(state_items(&open(&root, 2).timeline().expect("timeline")), want, "finished, from the files");
}
}

#[test]
fn a_state_whose_newer_put_was_lost_is_suspect_in_the_timeline() {
    let root = common::At::file();
    let store = open(&root, 1);
    let mut w = begin(&store, &record(1, None), options(1, 0), &[]);
    w.add_events_track(&common::state_track()).expect("state track");
    w.push(2, Tick(10), Tick(10), 0, b"a").expect("put");
    // a sealed chunk puts what the piece holds so far: the next state goes to a block of its own
    for t in [11, 12] {
        w.push(1, Tick(t), Tick(t), 0, b"x").expect("push");
    }
    w.push(2, Tick(30), Tick(30), 0, b"b").expect("put");
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    store.put(run, &[common::state_id()], None, Aborted::Refuse).expect("put");
    store.close().expect("close");
    let piece = common::project_path(root.path());
    let number = common::RunAt::new(root.path(), run)
        .open(ReadMode::Prefix)
        .expect("open")
        .events
        .described()
        .track_by_id(common::state_id())
        .expect("the state track")
        .number
        .get();
    let mut bytes = std::fs::read(&piece).expect("piece");
    let at = {
        let t = ww_tape::TapeReader::open(bytes.as_slice()).expect("tape");
        (0..t.pieces().len())
            .find_map(|i| {
                let puts = t.state_entries(i).expect("state entries");
                let (e, _) = puts
                    .iter()
                    .find(|(_, s)| s.slot == ww_tape::Slot::State { track: ww_tape::TrackNum::new(number) } && s.ticks == 30)?;
                Some(t.pieces()[i].start + e.offset + u64::from(e.len) / 2)
            })
            .expect("the newer state's entry")
    };
    bytes[usize::try_from(at).expect("small")] ^= 0x10;
    std::fs::write(&piece, bytes).expect("damaged");
    let t = open(&root, 2).timeline().expect("timeline");
    assert_eq!(state_items(&t), [(10, b"a".to_vec(), true)], "the older state reads, and may have ended at 30");
}

on_both! {
/// A pin shows its run above every put of the track over its range; undone, the puts show again.
fn a_pin_shows_its_run_over_the_puts(b) {
    let root = common::At::new(b);
    let store = open(&root, 1);
    let old = write(&store, &record(1, None), &(0..20).collect::<Vec<_>>());
    let rerun = write(&store, &record(2, None), &(0..20).collect::<Vec<_>>());
    layers(&store, &[whole(old), whole(rerun)]);
    let pin = eventfull_core::Pin { track: track_id(), run: old, range: Some(on_host(5, 15)) };
    store.call(eventfull_core::CallOwned::Pin(pin)).expect("pinned");
    let t = store.timeline().expect("timeline");
    let mut want: Vec<(i64, RunId)> = (0..5).map(|s| (s, rerun)).collect();
    want.extend((5..15).map(|s| (s, old)));
    want.extend((15..20).map(|s| (s, rerun)));
    assert_eq!(starts_and_runs(&t), want, "the pinned run owns its range");
    assert_eq!(t.track(track_id()).expect("track").layers.last().map(|l| l.put), Some(None), "a pin is no put");
    drop(t);
    store.undo().expect("the pin undone");
    let t = store.timeline().expect("timeline");
    assert_eq!(starts_and_runs(&t), (0..20).map(|s| (s, rerun)).collect::<Vec<_>>());
    drop(t);
    store.redo().expect("the pin again");
    store.close().expect("close");
    let store = open(&root, 2);
    assert_eq!(store.layers(track_id()).last().map(|l| (l.run, l.put())), Some((old, None)), "the pin read back");
    store.close().expect("close");
}
}
