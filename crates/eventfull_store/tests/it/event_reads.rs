//! Reads on packed chunks and the stored item tree, against a naive model of the items written.

use eventfull_core::{Ends, EventsDef};
use eventfull_store::{
    ChainReader, CloseAs, Damage, EventItem, EventReads, EventSummary, ItemTimes, ReadMode, RunOptions, StoreError, TreeNode,
    tree_node_items,
};
use eventfull_time::{Tick, TickSpan};
use ww_tape_summary::EventNode;

use crate::common::{self, HOST};
use crate::live::{cache, track_id, writer};

/// What the reads are meant to give, done the plain way over the items written.
struct Naive<'a>(&'a [EventItem]);

impl Naive<'_> {
    fn lower_bound(&self, t: i64) -> u64 {
        self.0.partition_point(|i| i.start < t) as u64
    }

    fn last_at_or_before(&self, t: i64) -> Option<u64> {
        (self.0.partition_point(|i| i.start <= t) as u64).checked_sub(1)
    }

    fn count(&self, a: i64, b: i64) -> u64 {
        self.0.iter().filter(|i| i.start >= a && i.start < b).count() as u64
    }

    fn node(&self, from: u64, to: u64) -> Option<EventSummary> {
        let mut acc: Option<EventNode> = None;
        for i in &self.0[from as usize..to as usize] {
            let n = EventNode::item(i.start, i.end, i.flags);
            match acc.as_mut() {
                Some(a) => a.merge(&n),
                None => acc = Some(n),
            }
        }
        acc.map(EventSummary::from)
    }
}

fn times(i: &EventItem) -> ItemTimes {
    ItemTimes { ordinal: i.ordinal, start: i.start, end: i.end, flags: i.flags }
}

/// Lower bound, last at or before and count of `reads` at `ticks` match the naive model.
fn assert_lookups(reads: &EventReads<'_>, naive: &Naive<'_>, ticks: &[i64], label: &str) {
    for t in ticks {
        assert_eq!(reads.lower_bound(*t).expect("lower bound"), naive.lower_bound(*t), "{label} lower bound {t}");
        assert_eq!(
            reads.last_at_or_before(*t).expect("last at or before"),
            naive.last_at_or_before(*t),
            "{label} at {t}"
        );
    }
    for w in ticks.windows(2) {
        let (a, b) = (w[0].min(w[1]), w[0].max(w[1]));
        let Some(span) = TickSpan::new(Tick(a), Tick(b)) else { continue };
        let want = if a == b {
            naive.count(a, a.saturating_add(1))
        } else {
            naive.count(a, b)
        };
        assert_eq!(reads.count(span).expect("count").items, want, "{label} count {a}..{b}");
    }
}

/// Walks over every item of `reads` match `items`: forward, backward, and from both ends to the middle.
fn assert_walks(reads: &EventReads<'_>, items: &[EventItem], label: &str) {
    let n = items.len() as u64;
    let forward: Vec<ItemTimes> = reads.iter_times(0..n).collect::<Result<_, _>>().expect("forward");
    assert_eq!(forward, items.iter().map(times).collect::<Vec<_>>(), "{label} forward");
    let back: Vec<ItemTimes> = reads.iter_times(0..n).rev().collect::<Result<_, _>>().expect("backward");
    assert_eq!(back, items.iter().rev().map(times).collect::<Vec<_>>(), "{label} backward");
    // both ends of one walk meet in the middle without losing or repeating an item
    let mut both = reads.iter_times(100..n - 100);
    let (mut f, mut b) = (Vec::new(), Vec::new());
    loop {
        match (both.next(), both.next_back()) {
            (Some(x), Some(y)) => {
                f.push(x.expect("front"));
                b.push(y.expect("back"));
            }
            (Some(x), None) => f.push(x.expect("front")),
            (None, _) => break,
        }
    }
    f.extend(b.into_iter().rev());
    assert_eq!(f, items[100..(n - 100) as usize].iter().map(times).collect::<Vec<_>>(), "{label} both ends");
}

/// Every query of `reads` at ticks around and between the items matches the naive model.
fn assert_matches(reads: &EventReads<'_>, items: &[EventItem], label: &str) {
    let naive = Naive(items);
    let n = items.len() as u64;
    assert_eq!(reads.len(), n, "{label}");
    assert_eq!(reads.end_ordinal(), n, "{label}");
    let mut rng = eventfull_datagen::Rng::new(5);
    let (lo, hi) = (items[0].start - 10, items[items.len() - 1].start + 10);
    let mut ticks: Vec<i64> = (0..2000).map(|_| rng.range(lo, hi)).collect();
    // ticks right at, before and after item starts, where off-by-one hides
    for k in (0..items.len()).step_by(97) {
        ticks.extend([items[k].start - 1, items[k].start, items[k].start + 1]);
    }
    ticks.extend([i64::MIN, i64::MAX, lo, hi]);
    assert_lookups(reads, &naive, &ticks, label);
    for k in (0..n).step_by(13).chain([0, n - 1]) {
        assert_eq!(reads.get(k).expect("get").as_ref(), Some(&items[k as usize]), "{label} get {k}");
    }
    assert_eq!(reads.get(n).expect("get past the end"), None);
    assert_walks(reads, items, label);
    let some: Vec<EventItem> = reads.iter_items(500..700).collect::<Result<_, _>>().expect("items");
    assert_eq!(some, items[500..700], "{label} items");
    for (a, b) in [(0, n), (1, 2), (100, 4100), (127, 129), (2047, 2049), (3000, n)] {
        let b = b.min(n);
        assert_eq!(reads.node(a..b).expect("node"), naive.node(a, b), "{label} node {a}..{b}");
    }
    assert_eq!(reads.node(n..n + 5).expect("node past the end"), None);
}

#[test]
fn event_reads_match_a_naive_model() {
    let root = tempfile::tempdir().expect("scratch");
    let mut options = RunOptions::deterministic();
    options.chunk_items = 512;
    let (done, written) = common::write(root.path(), 20_000, 21, options);
    let r = common::read_dir(&done.dir.as_ref().expect("a folder").events());
    for w in &written {
        let id = eventfull_store::describe::track_def_id(&w.def);
        let reads = r.event_reads(id).expect("reads");
        assert_matches(&reads, &w.items, &w.def.label);
        // reads keeping no chunk parse each one per call and give the same answers
        let reads = r.event_reads(id).expect("reads").without_cache();
        assert_matches(&reads, &w.items, &w.def.label);
    }
}

#[test]
fn event_tree_levels_match_a_naive_model() {
    let root = tempfile::tempdir().expect("scratch");
    let mut options = RunOptions::deterministic();
    options.chunk_items = 512;
    let n = 40_000u64;
    let (done, written) = common::write(root.path(), n as usize, 22, options);
    let r = common::read_dir(&done.dir.as_ref().expect("a folder").events());
    for w in &written {
        let id = eventfull_store::describe::track_def_id(&w.def);
        let naive = Naive(&w.items);
        let levels = r.event_tree_levels(id).expect("levels");
        // the finish ends every level up to a node holding all the items
        assert_eq!(levels, vec![(0, 2048), (1, 32_768), (2, 524_288)], "{}", w.def.label);
        for level in [0u8, 1, 2] {
            let per = tree_node_items(level).expect("a level");
            for range in [0..n, 5000..9000, n - 1..n] {
                let read = r.event_tree(id, level, range.clone()).expect("tree");
                assert!(read.uncovered.is_empty() && read.stopped.is_none(), "{} level {level}: {read:?}", w.def.label);
                // the nodes tile the range, each the naive summary of its items
                let first = range.start / per * per;
                assert_eq!(read.nodes.first().map(|t| t.first_item), Some(first));
                for (a, b) in read.nodes.iter().zip(read.nodes.iter().skip(1)) {
                    assert_eq!(a.first_item + a.items, b.first_item);
                }
                for TreeNode { level: l, first_item, items, node } in &read.nodes {
                    assert_eq!(*l, level);
                    assert_eq!(
                        Some(*node),
                        naive.node(*first_item, first_item + items),
                        "{} level {level} at {first_item}",
                        w.def.label
                    );
                }
            }
        }
        // a level the chain has no blocks of falls back to the highest below it
        let read = r.event_tree(id, 4, 0..n).expect("tree");
        assert!(read.nodes.iter().all(|t| t.level == 2));
        assert_eq!(r.event_tree_level(id, 10_000).expect("level"), Some(0));
        assert_eq!(r.event_tree_level(id, 100).expect("level"), None);
    }
}

#[test]
fn snapshot_reads_hold_sealed_and_open_items() {
    let root = tempfile::tempdir().expect("scratch");
    let mut options = RunOptions::deterministic();
    options.chunk_items = 256;
    options.window = 16;
    let mut w = writer(root.path(), 3, options);
    let load = eventfull_datagen::bursty(3000, 3);
    let items: Vec<EventItem> = load
        .starts
        .iter()
        .enumerate()
        .map(|(i, s)| EventItem {
            ordinal: i as u64,
            start: *s,
            end: *s,
            flags: (i % 5 == 0) as u32,
            payload: vec![i as u8; i % 4],
            suspect: false,
        })
        .collect();
    for it in &items {
        w.push(1, Tick(it.start), Tick(it.end), it.flags, &it.payload).expect("push");
    }
    let snap = w.live().snapshot();
    let tracks = snap.tracks.get(&track_id()).expect("the track");
    assert!(!tracks.open.is_empty() && tracks.sealed_items() > 0, "some items sealed, some open");
    let reads = tracks.reads(cache()).expect("reads");
    assert_matches(&reads, &items, "live");
    w.close(CloseAs::Closed).expect("close");
}

#[test]
fn a_track_whose_chunks_overlap_is_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let mut options = RunOptions::deterministic();
    options.chunk_items = 4;
    options.window = 0;
    let mut w = writer(root.path(), 4, options);
    for t in [10, 20, 30, 40, 50, 60, 70, 80] {
        w.push(1, Tick(t), Tick(t), 0, &[]).expect("push");
    }
    // late: to the backfill run, whose chunks may overlap
    for t in [15, 5, 25, 12, 1] {
        w.push(1, Tick(t), Tick(t), 0, &[]).expect("push");
    }
    let done = w.close(CloseAs::Closed).expect("close");
    let backfill = done.backfill.as_ref().expect("a backfill run");
    let r = common::read_dir(&backfill.dir.as_ref().expect("a folder").events());
    let e = r.event_reads(track_id()).expect_err("overlapping chunks");
    assert!(
        matches!(e, eventfull_store::StoreError::Refused(eventfull_store::Refused::UnorderedTrack { .. })),
        "{e:?}"
    );
}

/// A span track with flags, number 1 on the host clock.
fn span_def() -> ww_tape::TrackDefOwned {
    common::track(1, 1, "rx", "a", EventsDef { ends: Ends::Spans, flags: true })
}

fn span_writer(root: &std::path::Path, options: RunOptions) -> common::W {
    let mut w = common::W::create(root, &common::run_record(9), options).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&span_def()).expect("track");
    w
}

/// Lower bound, last at or before, count and walks of `reads` at each of `ticks`, and over the spans between them.
fn check_ticks(reads: &EventReads<'_>, naive: &Naive<'_>, ticks: &[i64], label: &str) {
    let items = naive.0;
    for &t in ticks {
        assert_eq!(reads.lower_bound(t).expect("lower bound"), naive.lower_bound(t), "{label} lower bound {t}");
        assert_eq!(reads.last_at_or_before(t).expect("at or before"), naive.last_at_or_before(t), "{label} at {t}");
        // an instant span counts and walks the items starting at its tick
        let instant = TickSpan::new(Tick(t), Tick(t)).expect("instant");
        let want = naive.count(t, t.saturating_add(1)) + u64::from(t == i64::MAX && items.last().is_some_and(|i| i.start == t));
        assert_eq!(reads.count(instant).expect("count").items, want, "{label} count at {t}");
        assert_eq!(reads.iter_range(instant).expect("range").count() as u64, want, "{label} range at {t}");
    }
    for w in ticks.windows(2) {
        let Some(span) = TickSpan::new(Tick(w[0]), Tick(w[1])) else {
            continue;
        };
        let want = naive.count(w[0], w[1]);
        assert_eq!(reads.count(span).expect("count").items, want, "{label} count {w:?}");
        let walked: Vec<ItemTimes> = reads.iter_range(span).expect("range").collect::<Result<_, _>>().expect("walk");
        let from = naive.lower_bound(w[0]) as usize;
        assert_eq!(
            walked,
            items[from..from + want as usize].iter().map(times).collect::<Vec<_>>(),
            "{label} range {w:?}"
        );
    }
}

/// Every ordinal of `reads` and past its end, both walks and scans both ways, against `items`.
fn check_ordinals(reads: &EventReads<'_>, items: &[EventItem], label: &str) {
    let n = items.len() as u64;
    for (k, it) in items.iter().enumerate() {
        assert_eq!(reads.get(k as u64).expect("get").as_ref(), Some(it), "{label} get {k}");
    }
    for o in [n, n + 1, u64::MAX - 1, u64::MAX] {
        assert_eq!(reads.get(o).expect("get past"), None, "{label} get {o}");
        assert_eq!(reads.times(o).expect("times past"), None, "{label} times {o}");
    }
    let want: Vec<ItemTimes> = items.iter().map(times).collect();
    let f: Vec<ItemTimes> = reads.iter_times(0..n).collect::<Result<_, _>>().expect("forward");
    assert_eq!(f, want, "{label} forward");
    let b: Vec<ItemTimes> = reads.iter_times(0..n).rev().collect::<Result<_, _>>().expect("back");
    assert_eq!(b, want.iter().rev().copied().collect::<Vec<_>>(), "{label} back");
    let with_payloads: Vec<EventItem> = reads.iter_items(0..n).collect::<Result<_, _>>().expect("items");
    assert_eq!(with_payloads, items, "{label} items");
    #[expect(clippy::reversed_empty_ranges, reason = "a reversed range walks nothing")]
    let reversed = reads.iter_times(5..2).count();
    assert_eq!(reversed, 0, "{label} reversed");
    assert_eq!(reads.iter_times(n..u64::MAX).count(), 0, "{label} past");
    for back in [false, true] {
        assert_eq!(scanned(reads, 0..n, back), want, "{label} scan back={back}");
    }
}

/// Nodes of `reads` between ordinals at group and chunk edges, and past the end.
fn check_nodes(reads: &EventReads<'_>, naive: &Naive<'_>, label: &str) {
    let n = naive.0.len() as u64;
    let edges: Vec<u64> = [0, 1, 3, 4, 5, 127, 128, 129, 255, 256, 4095, 4096, 4097, n.saturating_sub(1), n]
        .into_iter()
        .filter(|e| *e <= n)
        .collect();
    for &a in &edges {
        for &b in edges.iter().filter(|b| **b > a) {
            assert_eq!(reads.node(a..b).expect("node"), naive.node(a, b), "{label} node {a}..{b}");
        }
    }
    assert_eq!(reads.node(n..u64::MAX).expect("node past"), None, "{label} node past");
}

/// Every query of `reads` against `items`, which are the whole track: ticks at, before and after each start and at
/// the extremes, every ordinal, both walks, scans both ways, nodes between ordinals at group and chunk edges.
fn check(reads: &EventReads<'_>, items: &[EventItem], label: &str) {
    let naive = Naive(items);
    let n = items.len() as u64;
    assert_eq!(reads.len(), n, "{label} len");
    assert_eq!(reads.end_ordinal(), n, "{label} end");
    let mut ticks: Vec<i64> = items.iter().flat_map(|i| [i.start.saturating_sub(1), i.start, i.start.saturating_add(1)]).collect();
    ticks.extend([i64::MIN, i64::MAX, i64::MIN + 1, i64::MAX - 1, 0]);
    ticks.sort_unstable();
    ticks.dedup();
    check_ticks(reads, &naive, &ticks, label);
    check_ordinals(reads, items, label);
    check_nodes(reads, &naive, label);
    assert_eq!(reads.latest_end(), items.iter().map(|i| i.end.max(i.start)).max(), "{label} latest end");
}

/// The times `scan` gives over `ordinals`, put in order of ordinal.
fn scanned(reads: &EventReads<'_>, ordinals: core::ops::Range<u64>, back: bool) -> Vec<ItemTimes> {
    let mut got: Vec<ItemTimes> = Vec::new();
    reads
        .scan(ordinals, back, |bt| {
            let batch = (0..bt.starts.len()).map(|j| ItemTimes {
                ordinal: bt.first + j as u64,
                start: bt.starts[j],
                end: bt.ends[j],
                flags: bt.flags[j],
            });
            if back {
                drop(got.splice(0..0, batch));
            } else {
                got.extend(batch);
            }
            core::ops::ControlFlow::Continue(())
        })
        .expect("scan");
    got
}

/// Items with runs of equal starts across chunk (`chunk`) and group (128) edges, spans that end past many later
/// starts, negative ticks.
fn edge_items(n: usize, chunk: usize) -> Vec<EventItem> {
    let mut out = Vec::new();
    let mut t = -1_000_000i64;
    for i in 0..n {
        let near = |m: usize| i % m >= m - 3 || i % m < 3;
        if !(near(128) || near(chunk)) {
            t += 7;
        }
        let end = if i % 10 == 0 {
            t + 100_000
        } else {
            t + ((i % 3) as u64).cast_signed()
        };
        out.push(EventItem {
            ordinal: i as u64,
            start: t,
            end,
            flags: if i % 9 == 0 { 1 << (i % 4) } else { 0 },
            payload: vec![i as u8; i % 5],
            suspect: false,
        });
    }
    out
}

/// [edge_items] through a live snapshot, the finished run, and the finished run with no parse kept.
fn edges(n: usize, chunk: u32, window: u32) {
    let root = tempfile::tempdir().expect("scratch");
    let mut options = RunOptions::deterministic();
    options.chunk_items = chunk;
    options.window = window;
    let items = edge_items(n, chunk as usize);
    let mut w = span_writer(root.path(), options);
    for it in &items {
        w.push(1, Tick(it.start), Tick(it.end), it.flags, &it.payload).expect("push");
    }
    let id = eventfull_store::describe::track_def_id(&span_def());
    let snap = w.live().snapshot();
    let reads = snap.tracks.get(&id).expect("the track").reads(cache()).expect("snapshot reads");
    check(&reads, &items, &format!("live n={n} chunk={chunk}"));
    let done = w.close(CloseAs::Closed).expect("close");
    let r = common::read_dir(&done.dir.as_ref().expect("a folder").events());
    check(&r.event_reads(id).expect("reads"), &items, &format!("done n={n} chunk={chunk}"));
    check(
        &r.event_reads(id).expect("reads").without_cache(),
        &items,
        &format!("done, no cache, n={n} chunk={chunk}"),
    );
}

#[test]
fn equal_starts_long_spans_and_negative_ticks_in_chunks_of_4096() {
    edges(9000, 4096, 16);
}

#[test]
fn equal_starts_long_spans_and_negative_ticks_in_chunks_of_128() {
    edges(1000, 128, 0);
}

#[test]
fn a_track_of_one_item_reads() {
    edges(1, 4096, 0);
}

#[test]
fn an_empty_track_reads_as_empty() {
    let root = tempfile::tempdir().expect("scratch");
    let w = span_writer(root.path(), RunOptions::deterministic());
    let id = eventfull_store::describe::track_def_id(&span_def());
    let done = w.close(CloseAs::Closed).expect("close");
    let r = common::read_dir(&done.dir.as_ref().expect("a folder").events());
    let reads = r.event_reads(id).expect("reads");
    check(&reads, &[], "empty");
    assert_eq!(reads.first_ordinal(), None);
    assert_eq!(reads.extent(), None);
}

#[test]
fn ticks_at_the_ends_of_i64_read() {
    let root = tempfile::tempdir().expect("scratch");
    let mut options = RunOptions::deterministic();
    options.chunk_items = 4;
    options.window = 0;
    let mut w = span_writer(root.path(), options);
    let starts = [i64::MIN + 1, i64::MIN + 1, -5, 0, 0, 7, i64::MAX - 10, i64::MAX - 1, i64::MAX - 1];
    let items: Vec<EventItem> = starts
        .iter()
        .enumerate()
        .map(|(i, s)| EventItem {
            ordinal: i as u64,
            start: *s,
            end: *s,
            flags: 0,
            payload: vec![],
            suspect: false,
        })
        .collect();
    for it in &items {
        w.push(1, Tick(it.start), Tick(it.end), 0, &[]).expect("push");
    }
    let id = eventfull_store::describe::track_def_id(&span_def());
    let done = w.close(CloseAs::Closed).expect("close");
    check(
        &common::read_dir(&done.dir.as_ref().expect("a folder").events()).event_reads(id).expect("reads"),
        &items,
        "extreme",
    );
}

/// Items late inside the reorder window: snapshots on the way and the finished run give the naive answers.
#[test]
fn items_reordered_in_the_window_read_live_and_finished() {
    let root = tempfile::tempdir().expect("scratch");
    let mut options = RunOptions::deterministic();
    options.chunk_items = 128;
    options.window = 64;
    let mut w = span_writer(root.path(), options);
    let mut rng = eventfull_datagen::Rng::new(3);
    let mut snapshots = Vec::new();
    for i in 0..3000i64 {
        // starts drift back up to 40 items' worth, ties common
        let s = (i - rng.range(0, 40)).max(0) * 5 / 3;
        let e = s + rng.range(0, 2000);
        w.push(1, Tick(s), Tick(e), (i % 3) as u32, &vec![i as u8; (i % 4) as usize]).expect("push");
        if i % 500 == 499 {
            snapshots.push((i, w.live().snapshot()));
        }
    }
    let id = eventfull_store::describe::track_def_id(&span_def());
    let done = w.close(CloseAs::Closed).expect("close");
    let r = common::read_dir(&done.dir.as_ref().expect("a folder").events());
    let items = r.items(id, None).expect("items").items;
    check(&r.event_reads(id).expect("reads"), &items, "reordered, finished");
    for (i, snap) in &snapshots {
        let t = snap.tracks.get(&id).expect("track");
        let reads = t.reads(cache()).expect("snapshot reads");
        let mut held = Vec::new();
        t.items(None, &cache()).expect("items").items.clone_into(&mut held);
        // the snapshot's items in order of ordinal: sealed by ordinal, then the open ones as numbered
        held.sort_by_key(|it| it.ordinal);
        check(&reads, &held, &format!("reordered, snapshot at {i}"));
        // what was sealed then is what the finished run holds
        let sealed = t.sealed_items() as usize;
        assert_eq!(held[..sealed], items[..sealed], "snapshot at {i}");
    }
}

/// The run [salvage](crate::salvage) damages: three tracks of 2000 items in chunks of 256.
fn damaged_run() -> (tempfile::TempDir, Vec<u8>, Vec<common::Written>) {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = RunOptions::deterministic();
    o.chunk_items = 256;
    let (done, written) = common::write(root.path(), 2000, 41, o);
    let bytes = std::fs::read(done.events[0].path.as_ref().expect("a file")).expect("read");
    (root, bytes, written)
}

#[test]
fn a_bad_chunk_is_damage_to_the_queries_that_reach_it() {
    let (_root, mut bytes, written) = damaged_run();
    let w = &written[2];
    let id = eventfull_store::describe::track_def_id(&w.def);
    let hit = ChainReader::from_bytes(vec![bytes.clone()], ReadMode::Prefix).expect("open").chunks(id)[3];
    let at = (hit.offset + u64::from(hit.len) - 40) as usize;
    bytes[at] ^= 0x10;
    let bad = Damage::new(0, hit.offset, u64::from(hit.len)).with_ordinals(hit.first_item, hit.first_item + hit.count);
    let in_hit = hit.first_item + 5;
    let past_hit = hit.first_item + hit.count;

    let r = ChainReader::from_bytes(vec![bytes.clone()], ReadMode::Prefix).expect("open");
    let reads = r.event_reads(id).expect("reads");
    let damaged = |e: StoreError| matches!(e, StoreError::Damaged(d) if d == bad);
    assert!(damaged(reads.get(in_hit).expect_err("in the bad chunk")));
    assert!(damaged(reads.times(in_hit).expect_err("in the bad chunk")));
    assert!(damaged(reads.node(0..past_hit).expect_err("over the bad chunk")));
    // the walk gives the items before it, then the damage, then ends
    let walk: Vec<_> = reads.iter_times(0..w.items.len() as u64).collect();
    assert_eq!(walk.len() as u64, hit.first_item + 1);
    assert!(walk.last().is_some_and(|e| matches!(e, Err(StoreError::Damaged(d)) if *d == bad)));
    // the other chunks still answer, unlike items(), which stops at the bad chunk
    assert_eq!(reads.get(past_hit).expect("past the bad chunk").as_ref(), w.items.get(past_hit as usize));
    assert_eq!(r.items(id, None).expect("items").stopped, Some(bad));

    // a salvaging read reads the chunk and marks what may be wrong, as items() does
    let r = ChainReader::from_bytes(vec![bytes], ReadMode::Salvage).expect("open");
    let reads = r.event_reads(id).expect("reads");
    let got: Vec<EventItem> = reads.iter_items(0..w.items.len() as u64).collect::<Result<_, _>>().expect("salvaged");
    assert_eq!(got, r.items(id, None).expect("items").items);
    assert!(got.iter().any(|i| i.suspect));
}

/// A salvaging read passes over a chunk whose head is bad: its ordinals are a gap every query steps over.
#[test]
fn a_lost_chunk_is_a_gap_the_queries_step_over() {
    let (_root, mut bytes, written) = damaged_run();
    let w = &written[0];
    let id = eventfull_store::describe::track_def_id(&w.def);
    let hit = ChainReader::from_bytes(vec![bytes.clone()], ReadMode::Prefix).expect("open").chunks(id)[2];
    bytes[hit.offset as usize + 60] ^= 0x01;
    let r = ChainReader::from_bytes(vec![bytes], ReadMode::Salvage).expect("open");
    let reads = r.event_reads(id).expect("reads");
    let (lo, hi) = (hit.first_item, hit.first_item + hit.count);
    let held: Vec<&EventItem> = w.items.iter().filter(|it| it.ordinal < lo || it.ordinal >= hi).collect();
    let n = w.items.len() as u64;
    assert_eq!(reads.len(), held.len() as u64);
    assert_eq!(reads.end_ordinal(), n);
    assert_eq!(reads.get(lo).expect("in the gap"), None);
    let want: Vec<ItemTimes> = held.iter().map(|i| times(i)).collect();
    let forward: Vec<ItemTimes> = reads.iter_times(0..n).collect::<Result<_, _>>().expect("forward");
    assert_eq!(forward, want);
    let back: Vec<ItemTimes> = reads.iter_times(0..n).rev().collect::<Result<_, _>>().expect("back");
    assert_eq!(back, want.iter().rev().copied().collect::<Vec<_>>());
    for b in [false, true] {
        assert_eq!(scanned(&reads, 0..n, b), want, "scan back={b}");
        assert_eq!(scanned(&reads, lo..hi, b), [], "scan of the gap, back={b}");
    }
    // walks starting or ending inside the gap
    let from_gap: Vec<u64> = reads.iter_times(lo + 3..n).map(|t| t.expect("times").ordinal).collect();
    assert_eq!(from_gap.first(), Some(&hi));
    let to_gap: Vec<u64> = reads.iter_times(0..lo + 3).rev().map(|t| t.expect("times").ordinal).collect();
    assert_eq!(to_gap.first(), Some(&(lo - 1)));
    // ticks inside the gap: the last item before it, a count of the items held
    let gap_tick = w.items[(lo + 10) as usize].start;
    assert_eq!(reads.last_at_or_before(gap_tick).expect("at or before"), Some(lo - 1));
    let first = w.items[0].start;
    let span = TickSpan::new(Tick(first), Tick(gap_tick)).expect("span");
    assert_eq!(reads.count(span).expect("count").items, lo);
    assert_eq!(reads.node(lo..hi).expect("node of the gap"), None);
}

/// A writer that stops without finishing: the event reads hold its sealed chunks and the live log's items after them.
#[test]
fn a_stopped_writers_logged_items_are_open_items() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let latency = std::time::Duration::from_millis(50);
    let mut o = crate::live::options(16, 0);
    o.live_log = Some(eventfull_store::LiveLog {
        latency,
        clock: eventfull_store::LiveClock::Manual(Arc::clone(&clock)),
    });
    let mut w = writer(root.path(), 23, o);
    for i in 0..40i64 {
        w.push(1, Tick(i), Tick(i), (i % 2) as u32, &[i as u8]).expect("push");
        clock.fetch_add(u64::try_from(latency.as_nanos()).expect("short"), Ordering::Release);
        w.tick().expect("tick");
    }
    let dir = w.dir().expect("a folder").clone();
    // no finish: the pieces stay partial, as after a kill
    drop(w);
    let r = eventfull_store::RunReader::open(&dir, ReadMode::Prefix).expect("open");
    let (first, open) = r.events.unsealed(track_id()).expect("logged items");
    let mut all = r.events.items(track_id(), None).expect("items").items;
    open.items(first, None, &mut all);
    assert_eq!(all.len(), 40);
    let reads = r.events.event_reads(track_id()).expect("reads");
    assert_eq!(reads.first_ordinal(), Some(0));
    check(&reads, &all, "stopped writer");
}

/// A state track's items are all open items; one a lost block of puts may hide is suspect, as in items().
#[test]
fn a_state_tracks_reads_keep_its_suspect_items() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = RunOptions::deterministic();
    o.chunk_items = 2;
    o.window = 0;
    let mut w = common::start(root.path(), 1, o);
    w.add_events_track(&common::track(1, 1, "rx", "a", EventsDef::INSTANTS)).expect("track");
    w.add_events_track(&common::state_track()).expect("state track");
    w.push(2, Tick(10), Tick(10), 0, b"a").expect("put");
    // a sealed chunk puts what the piece holds so far: the next state goes to a block of its own
    for t in [11, 12] {
        w.push(1, Tick(t), Tick(t), 0, b"x").expect("push");
    }
    w.push(2, Tick(30), Tick(30), 0, b"b").expect("put");
    let done = w.close(CloseAs::Closed).expect("close");
    let mut bytes = std::fs::read(done.events[0].path.as_ref().expect("a file")).expect("piece");
    let (start, puts) = {
        let t = ww_tape::TapeReader::open(bytes.as_slice()).expect("tape");
        (t.pieces()[0].start, t.state_entries(0).expect("state entries"))
    };
    let (e, _) = puts
        .iter()
        .find(|(_, s)| s.slot == ww_tape::Slot::State { track: ww_tape::TrackNum::new(2) } && s.ticks == 30)
        .expect("the newer state's entry");
    bytes[(start + e.offset + u64::from(e.len) / 2) as usize] ^= 0x10;
    let r = ChainReader::from_bytes(vec![bytes], ReadMode::Prefix).expect("open");
    let items = r.items(common::state_id(), None).expect("items").items;
    assert!(items.iter().any(|i| i.suspect), "{items:?}");
    let reads = r.event_reads(common::state_id()).expect("reads");
    check(&reads, &items, "state");
}

#[test]
fn reads_of_a_series_track_are_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::start(root.path(), 1, RunOptions::deterministic());
    w.chain = eventfull_store::SeriesChain::Shared;
    let def = crate::series::voltage();
    w.add_series_track(&def, Tick(0), eventfull_store::default_codec(ww_tape::ElementDesc::of(ww_tape::Element::I32)))
        .expect("track");
    w.push_samples(10, &[1i32, 2, 3]).expect("samples");
    let done = w.close(CloseAs::Closed).expect("close");
    let r = common::read_dir(&done.dir.as_ref().expect("a folder").events());
    let e = r.event_reads(crate::series::id(&def)).expect_err("a series track");
    assert!(matches!(e, StoreError::Refused(eventfull_store::Refused::WrongKind { number: 10 })), "{e:?}");
}
