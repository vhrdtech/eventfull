//! Where a range of items starts and ends, a whole chunk of it taken from its index entry (CORE-251): the same times as
//! the node of the range, and no block of the file read but those of the chunks the range cuts.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eventfull_core::{Ends, EventsDef, RunId, TrackId};
use eventfull_store::{CloseAs, EventReads, EventSummary, Follow, RunOptions, Store, StoreOptions};
use eventfull_time::Tick;
use ww_tape_summary::EventNode;

use crate::common::{self, W};
use crate::gather::{Counted, never, unread};

/// Items of the tracks compared.
const ITEMS: u64 = 700;

/// Run options with chunks of `chunk_items` items, sealed as soon as they are full.
fn options(chunk_items: u32) -> RunOptions {
    let mut o = RunOptions::deterministic();
    o.chunk_items = chunk_items;
    o.window = 0;
    o
}

fn def(ends: Ends) -> ww_tape::TrackDefOwned {
    common::track(1, 1, "rx", "a", EventsDef { ends, flags: true })
}

fn id(ends: Ends) -> TrackId {
    eventfull_store::describe::track_def_id(&def(ends))
}

/// Item `i` of the compared tracks: start, end and flags. Starts repeat; of spans every 13th reaches past many of the
/// items after it, so past its chunk's last start, and others are instants; some items are flagged.
fn item(ends: Ends, i: u64) -> (i64, i64, u32) {
    let k = i.cast_signed();
    let start = k / 3 * 30 + 7;
    let end = match (ends == Ends::Spans, i.is_multiple_of(13)) {
        (false, _) => start,
        (true, true) => start + 5000,
        (true, false) => start + k % 4,
    };
    (start, end, if i.is_multiple_of(7) { 1 << (i % 3) } else { 0 })
}

/// The summary of items `range`, item by item, its flags left out.
fn naive(ends: Ends, range: Range<u64>) -> Option<EventSummary> {
    let mut acc: Option<EventNode> = None;
    for i in range {
        let (start, end, _) = item(ends, i);
        let n = EventNode::item(start, end, 0);
        match acc.as_mut() {
            Some(a) => a.merge(&n),
            None => acc = Some(n),
        }
    }
    acc.map(EventSummary::from)
}

/// Ranges of ordinals: the aligned blocks a lane's cells ask, and seeded ones.
fn ranges() -> Vec<Range<u64>> {
    let mut out = vec![0..ITEMS, 0..1, ITEMS - 1..ITEMS];
    let mut size = ITEMS.next_power_of_two();
    while size >= 1 {
        out.extend((0..ITEMS).step_by(size as usize).map(|a| a..(a + size).min(ITEMS)));
        size /= 2;
    }
    let mut seed = 0x9e37_79b9_u64;
    out.extend((0..500).map(|_| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        let a = (seed >> 33) % ITEMS;
        a..a + 1 + (seed >> 17) % (ITEMS - a)
    }));
    out
}

/// An extent gives the first start, the last start and the latest end its node gives, for instants, for spans that
/// reach past their chunk's last start and for flagged items, whatever was read before; its flags are not compared.
#[test]
fn an_extent_is_its_nodes_times() {
    for ends in [Ends::Instants, Ends::Spans] {
        for chunk_items in [1, 3, 7, 64, 4096] {
            let root = tempfile::tempdir().expect("scratch");
            let mut w = W::create(root.path(), &common::run_record(1), options(chunk_items)).expect("created");
            common::add_clocks(&mut w);
            w.add_events_track(&def(ends)).expect("a track");
            for i in 0..ITEMS {
                let (start, end, flags) = item(ends, i);
                w.push(1, Tick(start), Tick(end), flags, &[i as u8]).expect("an item");
            }
            let run = w.close(CloseAs::Closed).expect("closed").id;
            let label = format!("{ends:?}, chunks of {chunk_items}");
            // before any chunk is read, then with every chunk read
            for read_first in [false, true] {
                let r = common::read_run(root.path(), run);
                let reads = r.event_reads(id(ends)).expect("reads");
                if read_first {
                    assert_eq!(reads.iter_times(0..ITEMS).count() as u64, ITEMS, "{label}");
                }
                for range in ranges() {
                    let times = |s: EventSummary| EventSummary { unread: 0, flags: 0, ..s };
                    let got = reads.node_extent(range.clone()).expect("an extent").map(times);
                    assert_eq!(got, naive(ends, range.clone()), "{label}, read first {read_first}: extent {range:?}");
                    let node = reads.node(range.clone()).expect("a node").map(times);
                    assert_eq!(got, node, "{label}, read first {read_first}: node {range:?}");
                }
                assert_eq!(reads.node_extent(ITEMS..u64::MAX).expect("past the end"), None, "{label}");
            }
        }
    }
}

/// Bytes of one item of the track written beside the slow one: two of them, a chunk, are longer than a block.
const BULK_ITEM: usize = 140 << 10;

fn noise(seed: u64) -> Vec<u8> {
    let mut x = seed + 1;
    let next = || {
        x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (x >> 56) as u8
    };
    std::iter::repeat_with(next).take(BULK_ITEM).collect()
}

/// A project of one closed run: a slow track of `items` items and a track of long items, a chunk of each sealed after
/// every second item, so each chunk of the slow track in a block of its own, and the file cut after every eighth. The
/// project's path and the run.
fn slow_among_bulk(root: &Path, items: u64) -> (PathBuf, RunId) {
    let project = common::project_with(root, never());
    let mut w = W::begin_in(&project, &common::run_record(1), options(1000)).expect("begun");
    common::add_clocks(&mut w);
    w.add_events_track(&def(Ends::Spans)).expect("a track");
    let bulk = EventsDef { ends: Ends::Instants, flags: false };
    w.add_events_track(&common::track(2, 1, "bulk", "b", bulk)).expect("a track");
    for i in 0..items {
        let (start, end, flags) = item(Ends::Spans, i);
        w.push(1, Tick(start), Tick(end), flags, b"slow").expect("an item");
        w.push(2, Tick(start), Tick(start), 0, &noise(i)).expect("an item");
        if i % 2 == 1 {
            w.seal_all().expect("sealed");
        }
        if i % 8 == 7 {
            project.cut().expect("cut");
        }
    }
    let run = w.close(CloseAs::Closed).expect("closed").id;
    project.close().expect("closed");
    (common::project_path(root), run)
}

/// The blocks of a copy `name` of the project at `path` that `read` touches over the slow track of `run`, opened
/// before: a copy, as this process keeps what it wrote of the file itself.
fn blocks_read(path: &Path, name: &str, run: RunId, read: impl Fn(&EventReads<'_>)) -> usize {
    let path = &unread(path, name);
    let files = Arc::new(Counted::default());
    let options = StoreOptions { files: files.clone(), ..StoreOptions::deterministic() };
    let store = Store::open_read(path, options, Follow::OnRefresh).expect("a store");
    let held = store.read_run(run).expect("the run opens");
    let track = id(Ends::Spans);
    let reads = held.chain_of(track).event_reads(track).expect("reads");
    let before = files.blocks();
    read(&reads);
    files.blocks().difference(&before).count()
}

/// The ordinals a window from a third to two thirds of a track of `items` items shows: cut inside a chunk at both ends.
fn window(items: u64) -> Range<u64> {
    items / 3 + 1..items * 2 / 3 + 1
}

/// The extent of a window's items reads no block but those of the two chunks the window cuts, in a track four times
/// as long over four times as many pieces as in a short one; their node reads the blocks of chunks between, where no
/// block of the item tree holds them.
#[test]
fn an_extent_reads_the_blocks_of_the_chunks_its_range_cuts() {
    const FEW: u64 = 32;
    const MANY: u64 = 4 * FEW;
    let blocks = |items: u64| {
        let root = tempfile::tempdir().expect("scratch");
        let (path, run) = slow_among_bulk(root.path(), items);
        let extent = blocks_read(&path, "extent.wwt", run, |r| _ = r.node_extent(window(items)).expect("an extent"));
        let node = blocks_read(&path, "node.wwt", run, |r| _ = r.node(window(items)).expect("a node"));
        (extent, node)
    };
    let (few, few_node) = blocks(FEW);
    let (many, many_node) = blocks(MANY);
    assert!(few_node > 2, "{few_node} blocks: each chunk of the slow track in a block of its own");
    assert!(many_node > 2, "{many_node} blocks: each chunk of the slow track in a block of its own");
    assert!(few <= 2, "{few} blocks for {FEW} items");
    assert!(many <= 2, "{many} blocks for {MANY} items");
}
