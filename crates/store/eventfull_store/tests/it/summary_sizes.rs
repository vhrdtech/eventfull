//! How large a run's summary blocks are in a project file and what it costs (TL-98): what a zoomed-out read takes, and the newest
//! stretch of a run being written that no block holds yet.

use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use eventfull_core::RunId;
use eventfull_store::write::PROJECT_SUMMARY_BLOCK_BYTES_MAX;
use eventfull_store::{CloseAs, Follow, RunOptions, SeriesChain, Store, StoreOptions, StoreWriter, default_codec};
use eventfull_time::Tick;
use ww_tape::{Element, ElementDesc};

use crate::common::{self, HOST, W, project_path};
use crate::common_paths::open;
use crate::compact_summaries::{assert_covered, begun_with, killed, more, reopened};
use crate::gather::{Counted, unread};
use crate::prune::{id, notes, volts};
use crate::series::wave_i32;

/// Samples of a long run, and of each push.
const LONG: usize = 6_000_000;
const PART: usize = 50_000;

fn begun(store: &Store, block_bytes: u32) -> W<StoreWriter> {
    let options = RunOptions { summary_block_bytes: block_bytes, ..RunOptions::deterministic() };
    let mut w = W::new(store.begin_run(&common::run_record(1), options).expect("begin"));
    w.chain = SeriesChain::Shared;
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_series_track(&volts(), Tick(0), default_codec(ElementDesc::of(Element::I32))).expect("series");
    w
}

fn push(w: &mut W<StoreWriter>, samples: usize) {
    let part = wave_i32(PART, 3);
    for _ in 0..samples / PART {
        w.push_samples(10, &part).expect("samples");
    }
}

/// What one read took of a run's series: bytes of the file, summary blocks and nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Taken {
    bytes: u64,
    blocks: usize,
    nodes: usize,
}

/// The first read of samples `range` of run `run` in a copy of the file at `path`, for `columns` columns.
fn first_read(path: &Path, run: RunId, range: Range<u64>, columns: usize) -> Taken {
    let copy = unread(path, "unread.wwt");
    let files = Arc::new(Counted::default());
    let options = StoreOptions { files: files.clone(), ..StoreOptions::deterministic() };
    let store = Store::open_read(&copy, options, Follow::OnRefresh).expect("open");
    let r = store.read_run(run).expect("read");
    let chain = r.chain_of(id(&volts()));
    chain.series_levels(id(&volts())).expect("levels");
    let before = files.bytes();
    let c = chain.series_columns(id(&volts()), range, columns).expect("columns");
    assert_eq!(c.stopped, None);
    Taken { bytes: files.bytes() - before, blocks: c.blocks, nodes: c.nodes }
}

/// `taken` is at most `most`, and what a change of the block size moves the other way is said with it.
fn assert_at_most(taken: Taken, most: Taken, what: &str) {
    let within = taken.bytes <= most.bytes && taken.blocks <= most.blocks && taken.nodes <= most.nodes;
    assert!(within, "{what}: {taken:?}, at most {most:?} (PROJECT_SUMMARY_BLOCK_BYTES_MAX)");
}

/// A narrow view of a long closed run reads no more bytes and blocks than it did with blocks of 2 KiB at every level: 31 602 in
/// 23 blocks for an eighth of the run, 61 698 in 47 for a 64th, which reads level 0.
#[test]
fn a_narrow_view_of_a_closed_run_reads_few_blocks_and_bytes() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let mut w = begun(&store, ASKED);
    let run = w.id();
    push(&mut w, LONG);
    w.close(CloseAs::Closed).expect("close");
    store.close().expect("close");
    let long = LONG as u64;
    let view = |part: u64| (long - long / part) / 2..u64::midpoint(long, long / part);
    let most = Taken { bytes: 31_602, blocks: 23, nodes: 382 };
    assert_at_most(first_read(&path, run, view(8), 300), most, "an eighth");
    let most = Taken { bytes: 61_698, blocks: 6, nodes: 700 };
    assert_at_most(first_read(&path, run, view(64), 300), most, "a 64th");
}

/// The whole of a run being written: its upper levels have no full block yet, so the read takes nodes from the levels below.
/// These bounds are what blocks of 2 KiB at every level take. Blocks of 16 KiB at every level take up to 1 792 nodes.
#[test]
fn a_whole_run_being_written_reads_few_blocks_and_nodes() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let mut w = begun(&store, ASKED);
    let run = w.id();
    let most = Taken { bytes: 160_512, blocks: 128, nodes: 512 };
    // lengths of no common size with the samples of a block
    for step in 1..=10 {
        push(&mut w, 11 * PART);
        store.project().flush().expect("flush");
        let written = step * 11 * PART as u64;
        assert_at_most(first_read(&path, run, 0..written, 300), most, &format!("{written} samples"));
    }
    w.close(CloseAs::Closed).expect("close");
}

/// Bytes of a summary block of an older project file, of a newer one, and what a run asks for by default.
const OLD: u32 = 2 << 10;
const NEW: u32 = PROJECT_SUMMARY_BLOCK_BYTES_MAX;
const ASKED: u32 = 64 << 10;

fn of_size(block_bytes: u32) -> RunOptions {
    RunOptions { summary_block_bytes: block_bytes, ..RunOptions::deterministic() }
}

/// A run of `parts` parts with blocks of `block_bytes`, closed.
fn closed(store: &Store, seed: u64, block_bytes: u32, parts: u64) -> RunId {
    let mut w = begun_with(store, seed, of_size(block_bytes));
    (0..parts).for_each(|part| more(&mut w, seed, part));
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    run
}

/// Bytes of the largest summary block of run `run`'s series, and whether the run is covered.
fn largest(store: &Store, run: RunId, samples: u64) -> u32 {
    let r = store.read_run(run).expect("read");
    let blocks = r.chain_of(id(&volts())).series_blocks_in(id(&volts()), &(0..samples)).expect("blocks");
    blocks.iter().map(|(_, b)| b.len).max().expect("a summary block")
}

/// Parts of a run whose blocks of [NEW] bytes fill.
const PARTS: u64 = 3;

fn all_of(parts: u64) -> u64 {
    parts * crate::compact_summaries::SAMPLES as u64
}

/// A project whose runs were written with blocks of `before` bytes, closed or killed, goes on with `after`: every sample and
/// event in one node per level, and a run begun then in blocks of the size asked for.
fn assert_goes_on(before: u32, after: u32) {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let whole = closed(&store, 1, before, PARTS);
    let mut w = begun_with(&store, 2, of_size(before));
    (0..PARTS).for_each(|part| more(&mut w, 2, part));
    w.seal_all().expect("sealed");
    let torn = w.id();
    let after_kill = killed(&store, &path, "killed.wwt");
    w.close(CloseAs::Closed).expect("close");
    store.close().expect("close");
    for path in [path, after_kill] {
        let when = format!("{before} to {after} bytes, {path:?}");
        let store = open(&path);
        let mut runs = vec![whole, torn];
        // the closed run is written on, the first write after a kill
        let mut w = reopened(&store, whole, of_size(after));
        (PARTS..2 * PARTS).for_each(|part| more(&mut w, 1, part));
        w.close(CloseAs::Closed).expect("close");
        let gone = closed(&store, 3, after, 1);
        runs.push(closed(&store, 4, after, PARTS));
        let fresh = *runs.last().expect("a run");
        let sized = |store: &Store, when: &str| {
            for run in &runs {
                assert_covered(store, *run, when);
            }
            let bytes = largest(store, fresh, all_of(PARTS));
            let most = after.min(PROJECT_SUMMARY_BLOCK_BYTES_MAX);
            assert!(bytes <= most && bytes > most / 2, "{when}: a block of {bytes} bytes");
        };
        store.cut().expect("cut");
        sized(&store, &format!("{when}: cut"));
        // the copy joins the pieces of both sizes
        store.compact_runs(&[gone]).expect("compacted");
        sized(&store, &format!("{when}: compacted"));
        store.close().expect("close");
        sized(&open(&path), &format!("{when}: opened again"));
    }
}

#[test]
fn a_project_of_small_blocks_goes_on_in_large_ones() {
    assert_goes_on(OLD, NEW);
    assert_goes_on(OLD, ASKED);
}

#[test]
fn a_project_of_large_blocks_goes_on_in_small_ones() {
    assert_goes_on(NEW, OLD);
    assert_goes_on(ASKED, OLD);
}

/// A project whose writer is killed inside the end of its piece, at places spread over it, and whose run is then written on
/// with blocks of `after` bytes: every sample and event in one node per level.
fn assert_killed_in_its_end(before: u32, after: u32) {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let run = closed(&store, 1, before, 1);
    store.project().flush().expect("flush");
    let end = std::fs::metadata(&path).expect("the file").len() as usize;
    store.close().expect("close");
    let whole = std::fs::read(&path).expect("the file");
    assert!(whole.len() > end, "the close writes the last summary blocks");
    let stops = 16;
    for at in (0..=stops).map(|i| end + (whole.len() - end) * i / stops) {
        let when = format!("{before} to {after} bytes, stopped at {at} of {end}..{}", whole.len());
        let torn = root.path().join(format!("torn-{at}.wwt"));
        std::fs::write(&torn, &whole[..at]).expect("written");
        let store = open(&torn);
        let mut w = reopened(&store, run, of_size(after));
        more(&mut w, 1, 1);
        w.close(CloseAs::Closed).expect("close");
        store.close().expect("close");
        let store = open(&torn);
        assert_covered(&store, run, &when);
    }
}

#[test]
fn a_run_killed_in_the_end_of_its_piece_is_summarised_once() {
    for (before, after) in [(OLD, OLD), (OLD, ASKED), (NEW, OLD)] {
        assert_killed_in_its_end(before, after);
    }
}

/// Bytes a project file's writer holds more after 64 million samples of a run than after 24 million: by
/// then the buffers that have a bound of their own are full, so it is what grows with the run.
fn growth(block_bytes: u32) -> i64 {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    // chunks kept for readers have a bound of their own
    store.cache().set_budget(0);
    let mut w = begun(&store, block_bytes);
    let mut held_after = |samples: usize| {
        push(&mut w, samples);
        store.project().flush().expect("flush");
        crate::alloc::live_bytes()
    };
    let short = held_after(24_000_000);
    let long = held_after(40_000_000);
    w.close(CloseAs::Closed).expect("close");
    long - short
}

/// The writer holds an entry per block of the piece it writes, and a project file is one piece: the summary blocks are large
/// enough that a long import holds nearly what a short one does. With blocks of 2 KiB it does not.
#[test]
fn a_long_run_holds_nearly_what_a_short_one_does() {
    const MOST: i64 = 3 << 20;
    let held = growth(ASKED);
    assert!(held < MOST, "{held} bytes more for 160 MB of samples");
    let held = growth(OLD);
    assert!(held > 2 * MOST, "{held} bytes more with small blocks: the test sees the entries");
}

/// Items of an events track that its blocks of 4 KiB hold: 128 nodes of 2 048.
const EVENTS_OF_A_BLOCK: u64 = 128 * 2048;

/// The newest items of a closed run in a project still open that no summary block holds yet are at most one block's: a
/// zoomed-out read takes them from their chunks, so events tracks keep blocks of 4 KiB whatever a run asks for.
#[test]
fn a_closed_runs_events_lack_a_summary_of_one_small_block_at_most() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    let mut w = begun_with(&store, 1, of_size(ASKED));
    let items = EVENTS_OF_A_BLOCK + 40_000;
    for i in 0..items {
        let at = Tick(i.cast_signed() * 7);
        w.push(2, at, at, 0, b"note").expect("push");
    }
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    let r = store.read_run(run).expect("read");
    let tree = r.chain_of(id(&notes())).event_tree(id(&notes()), 0, 0..items).expect("a tree");
    let covered: u64 = tree.nodes.iter().map(|n| n.items).sum();
    assert_eq!(covered, EVENTS_OF_A_BLOCK, "{} items without a summary", items - covered);
}
