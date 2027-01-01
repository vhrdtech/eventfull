//! A project whose newest checkpoint is full and leaves blocks no index lists, as writers before ww_tape 0.30.1 left
//! them (CORE-165): it opens whole, to read and to write, with no repair step, and writing on, a cut, a compact and a
//! close keep every call. So does one kept in a folder of pieces, and one cut by size; a stream file of a run reads and
//! follows whole.

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};

use eventfull_core::RunId;
use eventfull_store::{
    ChunkCache, CloseAs, EventsOptions, Follow, ProjectFile, ProjectLayout, ProjectOptions, RunOptions, Store, StoreOptions,
};
use eventfull_time::Tick;
use ww_tape::index::{INDEX_LEN_MAX, IndexBlock};
use ww_tape::{Block, BlockKind};

use crate::common;

/// Runs whose calls and definitions pass what one checkpoint holds, with some runs after it.
const RUNS: u64 = 520;

/// Record a run of one event into `s`.
fn record(s: &Store, seed: u64) -> RunId {
    let w = s.begin_run(&common::run_record(seed), RunOptions::deterministic()).expect("begun");
    let run = w.id();
    let mut w = common::W::new(w);
    w.add_clock(&common::clock(common::HOST, "host")).expect("a clock");
    w.add_events_track(&common::track(1, 1, "t", "a", eventfull_core::EventsDef::INSTANTS))
        .expect("a track");
    w.push(1, eventfull_time::Tick(1), eventfull_time::Tick(1), 0, b"x").expect("an event");
    w.close(CloseAs::Closed).expect("closed");
    run
}

/// Every run, put, cut and item of the project's state, as text.
fn state_of(p: &ProjectFile) -> BTreeMap<String, String> {
    let s = p.state();
    let runs = s.runs.iter().map(|(k, v)| (format!("run {k:?}"), format!("{v:?}")));
    let puts = s.puts.iter().map(|(k, v)| (format!("put {k:?}"), format!("{v:?}")));
    let cuts = s.cuts.iter().map(|(k, v)| (format!("cut {k:?}"), format!("{v:?}")));
    let items = s.items.iter().map(|(k, v)| (format!("item {k:?}"), format!("{v:?}")));
    runs.chain(puts).chain(cuts).chain(items).collect()
}

/// Where the first checkpoint of the file `bytes` is, full and leaving out a block of records or items before it, and
/// where the next index block is.
fn full_checkpoint(bytes: &[u8]) -> (Range<usize>, Option<Range<usize>>) {
    let (mut at, mut data, mut full) = (0, 0, None);
    while at < bytes.len() {
        let block = Block::read(&bytes[at..]).expect("a whole block");
        let end = at + block.len();
        if matches!(block.kind, BlockKind::Records | BlockKind::Events) {
            data = at as u64;
        }
        if block.kind == BlockKind::Index {
            if let Some(full) = full {
                return (full, Some(at..end));
            }
            let ix = IndexBlock::read(&block).expect("an index block");
            assert!(ix.len() + ix.entry_len() > INDEX_LEN_MAX, "the first checkpoint is full: {}", ix.len());
            let last = ix.entries().last().expect("entries").offset;
            assert!(data > last, "a block is left out");
            full = Some(at..end);
        }
        at = end;
    }
    (full.expect("a full checkpoint"), None)
}

/// The bytes of a project whose full checkpoint leaves blocks out, more blocks after it, and those bytes with no
/// checkpoint, which a reader scans block by block. A writer of today lists what is left out in a checkpoint right
/// after, which is taken out here.
fn left_unlisted(bytes: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let without = |a: Range<usize>| [&bytes[..a.start], &bytes[a.end..]].concat();
    let (full, next) = full_checkpoint(bytes);
    (without(next.expect("a second checkpoint")), without(full))
}

/// The options of a project of layout `layout`.
fn options(layout: ProjectLayout) -> StoreOptions {
    StoreOptions::new(ProjectOptions { layout, ..ProjectOptions::deterministic() })
}

/// The newest file of the project at `path`: the project's one file, or its last piece file.
fn newest_file(path: &Path) -> PathBuf {
    if path.is_file() {
        return path.to_path_buf();
    }
    let files = std::fs::read_dir(path).expect("a folder").map(|f| f.expect("a file").path());
    files.filter(|f| f.is_file()).max().expect("a piece file")
}

struct Made {
    dir: tempfile::TempDir,
    layout: ProjectLayout,
    /// The project as made, its newest file to be replaced by [Self::bytes]
    project: PathBuf,
    bytes: Vec<u8>,
    truth: BTreeMap<String, String>,
}

impl Made {
    /// The project and the state its entries give, read block by block with no index. One in a folder has a piece
    /// before the one with the full checkpoint.
    fn new(layout: ProjectLayout) -> Self {
        let dir = tempfile::tempdir().expect("a folder");
        let project = dir.path().join("made.wwt");
        let s = Store::open(&project, options(layout)).expect("created");
        if layout == ProjectLayout::Pieces {
            record(&s, 3 * RUNS);
            s.project().cut().expect("cut");
        }
        for n in 0..RUNS {
            record(&s, n);
        }
        drop(s);
        let (bytes, scan) = left_unlisted(&std::fs::read(newest_file(&project)).expect("the file"));
        let mut made = Self { dir, layout, project, bytes: scan, truth: BTreeMap::new() };
        let p = ProjectFile::open(&made.copy("scanned"), options(layout).project).expect("opened");
        assert!(p.lost().is_empty(), "{:?}", p.lost());
        made.truth = state_of(&p);
        made.bytes = bytes;
        made
    }

    /// A copy of the project, its newest file with the blocks no index lists.
    fn copy(&self, name: &str) -> PathBuf {
        let path = self.dir.path().join(format!("{name}.wwt"));
        if self.project.is_dir() {
            std::fs::create_dir(&path).expect("a folder");
            for f in std::fs::read_dir(&self.project).expect("a folder").map(|f| f.expect("a file").path()) {
                std::fs::copy(&f, path.join(f.file_name().expect("a name"))).expect("copied");
            }
            std::fs::write(newest_file(&path), &self.bytes).expect("written");
        } else {
            std::fs::write(&path, &self.bytes).expect("written");
        }
        path
    }

    /// The project at `path` holds every call, opened to read and to write.
    fn whole(&self, path: &Path, how: &str) {
        let r = Store::open_read(path, options(self.layout), Follow::OnRefresh).unwrap_or_else(|e| panic!("{how}: open to read: {e}"));
        self.holds(r.project(), &format!("{how}, to read"));
        drop(r);
        let p = ProjectFile::open(path, options(self.layout).project).unwrap_or_else(|e| panic!("{how}: open to write: {e}"));
        self.holds(&p, how);
    }

    /// `p` holds every call and says none is lost.
    fn holds(&self, p: &ProjectFile, how: &str) {
        assert!(p.lost().is_empty(), "{how}: {:?}", p.lost());
        let state = state_of(p);
        for (k, v) in &self.truth {
            assert_eq!(state.get(k), Some(v), "{how}: {k}");
        }
    }
}

/// A step of a session that writes on, with a run seed of its own.
type Step = fn(&Store, u64);

fn on(s: &Store, seed: u64) {
    record(s, seed);
}

fn cut(s: &Store, _: u64) {
    s.project().cut().expect("cut");
}

fn compact(s: &Store, seed: u64) {
    let hidden = record(s, seed);
    s.delete_run(hidden).expect("deleted");
    s.compact().expect("compacted");
}

/// Each of `ways` done to the project of `made` opened with `options`, as a host that stops and starts again between
/// the steps, closed at the end or not: it stays whole.
fn stays_whole(made: &Made, options: &StoreOptions, ways: &[(&str, &[Step])]) {
    made.whole(&made.copy("as is"), "as is");
    for (how, steps) in ways {
        for close in [false, true] {
            let path = made.copy(&format!("{how} {close}"));
            let mut s = Store::open(&path, options.clone()).expect("opened");
            for (step, seed) in steps.iter().zip(2 * RUNS..) {
                step(&s, seed);
                drop(s);
                s = Store::open(&path, options.clone()).expect("opened again");
            }
            if close {
                s.close().expect("closed");
            } else {
                drop(s);
            }
            made.whole(&path, how);
        }
    }
}

const WAYS: [(&str, &[Step]); 6] = [
    ("opened", &[]),
    ("written on", &[on]),
    ("cut", &[cut]),
    ("written on, cut, written on", &[on, cut, on]),
    ("compacted", &[compact]),
    ("compacted, cut, written on", &[compact, cut, on]),
];

#[test]
fn a_project_with_blocks_no_index_lists_opens_whole_and_stays_whole() {
    stays_whole(&Made::new(ProjectLayout::File), &options(ProjectLayout::File), &WAYS);
}

/// The same in a folder, the blocks in its second piece file: a cut starts a new file from the slots.
#[test]
fn a_project_in_a_folder_with_blocks_no_index_lists_stays_whole() {
    let o = options(ProjectLayout::Pieces);
    let ways: [(&str, &[Step]); 4] = [
        ("opened", &[]),
        ("written on", &[on]),
        ("cut", &[cut]),
        ("written on, cut, written on", &[on, cut, on]),
    ];
    stays_whole(&Made::new(ProjectLayout::Pieces), &o, &ways);
}

/// The piece with the blocks no index lists passes the size its writer cuts at: the writer cuts it by itself.
#[test]
fn a_project_with_blocks_no_index_lists_cut_by_size_stays_whole() {
    let made = Made::new(ProjectLayout::File);
    let mut o = options(ProjectLayout::File);
    o.project.cut.bytes = exact_units::Bytes::new(made.bytes.len() as u64 / 2);
    let path = made.copy("cuts");
    let s = Store::open(&path, o.clone()).expect("opened");
    record(&s, 2 * RUNS);
    assert!(s.project().pieces().expect("pieces").len() > 1, "the size cuts the piece");
    drop(s);
    made.whole(&path, "cut by size");
    stays_whole(&made, &o, &[("written on", &[on]), ("written on twice", &[on, on])]);
}

/// A run's stream file that ends at a full checkpoint which leaves a chunk out, as a writer stopped there leaves it:
/// read whole, and followed whole once the run is written on.
/// One stream file alone: a piece in a folder ends before a checkpoint fills.
#[test]
fn a_stream_file_with_a_chunk_no_index_lists_reads_and_follows_whole() {
    /// Items before the checkpoint fills, and the first of them, of two pages each: the writer puts the definitions
    /// again some 65 MiB in, with the chunk that fills the checkpoint.
    const ITEMS: i64 = 8_800;
    const LARGE: i64 = 7_926;
    let dir = tempfile::tempdir().expect("a folder");
    let mut o = RunOptions::deterministic();
    (o.chunk_items, o.window) = (1, 0);
    // by default a checkpoint comes each 4 MiB, some 1000 aligned chunks: never full
    o.index.bytes = exact_units::Bytes::new(1 << 30);
    let def = common::track(1, 1, "t", "a", eventfull_core::EventsDef::INSTANTS);
    let track = eventfull_store::describe::track_def_id(&def);
    let push = |h: &mut eventfull_store::EventsWriter, i: i64| {
        let len = if i < LARGE { 5000 } else { 8 };
        h.push(Tick(i), Tick(i), 0, &vec![(i % 251) as u8; len]).expect("an event");
    };
    let mut w = common::InProject::create(dir.path(), &common::run_record(1), o.clone()).expect("create");
    w.add_clock(&common::clock(common::HOST, "host")).expect("a clock");
    let own = EventsOptions { window: None, chain: crate::common::own_events() };
    let mut h = w.add_events_track_with(&def, own).expect("a track");
    (0..ITEMS).for_each(|i| push(&mut h, i));
    let run = w.id();
    drop(h);
    drop(w);
    let file = common::stream_path(dir.path(), run, track);
    let mut bytes = std::fs::read(&file).expect("the stream file");
    bytes.truncate(full_checkpoint(&bytes).0.end);
    let mut chunks = 0;
    let mut at = 0;
    while at < bytes.len() {
        let block = Block::read(&bytes[at..]).expect("a whole block");
        chunks += i64::from(block.kind == BlockKind::Events);
        at += block.len();
    }
    std::fs::write(&file, bytes).expect("written");

    let r = Store::open_read(&common::project_path(dir.path()), StoreOptions::deterministic(), Follow::OnRefresh).expect("opened to read");
    let starts = |r: &Store| -> Vec<i64> {
        r.refresh().expect("refreshed");
        let snap = r.snapshot().expect("a snapshot");
        let read = snap.runs[&run].tracks[&track].items(None, &ChunkCache::process()).expect("items");
        assert_eq!(read.stopped, None);
        read.items.iter().map(|i| i.start).collect()
    };
    assert_eq!(starts(&r), (0..chunks).collect::<Vec<_>>(), "read");

    let w = common::InProject::reopen(dir.path(), run, o).expect("reopened");
    let mut h = w.events(w.track_number(track).expect("the track")).expect("its handle");
    (chunks..chunks + 20).for_each(|i| push(&mut h, i));
    h.seal().expect("sealed");
    w.project.flush().expect("flushed");
    assert_eq!(starts(&r), (0..chunks + 20).collect::<Vec<_>>(), "followed");
    assert!(r.follow_damage().is_empty(), "{:?}", r.follow_damage());
}
