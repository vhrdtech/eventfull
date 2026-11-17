//! Reads on packed chunks and the stored item tree, against a naive model of the items written.

use eventfull_store::{EventItem, EventReads, ItemTimes, RunOptions, TreeNode, tree_node_items};
use eventfull_time::{Tick, TickSpan};
use ww_tape::summary::EventNode;

use crate::common;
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

    fn node(&self, from: u64, to: u64) -> Option<EventNode> {
        let mut acc: Option<EventNode> = None;
        for i in &self.0[from as usize..to as usize] {
            let n = EventNode::item(i.start, i.end, i.flags);
            match acc.as_mut() {
                Some(a) => a.merge(&n),
                None => acc = Some(n),
            }
        }
        acc
    }
}

fn times(i: &EventItem) -> ItemTimes {
    ItemTimes { ordinal: i.ordinal, start: i.start, end: i.end, flags: i.flags }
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
    for t in &ticks {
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
        assert_eq!(reads.count(span).expect("count"), want, "{label} count {a}..{b}");
    }
    for k in (0..n).step_by(13).chain([0, n - 1]) {
        assert_eq!(reads.get(k).expect("get").as_ref(), Some(&items[k as usize]), "{label} get {k}");
    }
    assert_eq!(reads.get(n).expect("get past the end"), None);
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
    let r = common::read_dir(&done.dir.events());
    for w in &written {
        let id = eventfull_store::describe::track_def_id(&w.def);
        let reads = r.event_reads(id).expect("reads");
        assert_matches(&reads, &w.items, &w.def.label);
        // a budget too small to keep a chunk parses each one per call and gives the same answers
        let reads = r.event_reads(id).expect("reads").with_budget(0);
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
    let r = common::read_dir(&done.dir.events());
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
    w.finish().expect("finish");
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
    let done = w.finish().expect("finish");
    let backfill = done.backfill.as_ref().expect("a backfill run");
    let r = common::read_dir(&backfill.dir.events());
    let e = r.event_reads(track_id()).expect_err("overlapping chunks");
    assert!(
        matches!(e, eventfull_store::StoreError::Refused(eventfull_store::Refused::UnorderedTrack { .. })),
        "{e:?}"
    );
}
