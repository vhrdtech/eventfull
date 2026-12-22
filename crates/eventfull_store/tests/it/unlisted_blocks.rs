//! A project whose newest checkpoint is full and leaves blocks no index lists, as writers before ww_tape 0.30.1 left
//! them (CORE-165): it opens whole, to read and to write, with no repair step, and writing on, a cut, a compact and a
//! close keep every call.

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};

use eventfull_core::RunId;
use eventfull_store::{CloseAs, Follow, ProjectFile, ProjectOptions, RunOptions, Store, StoreOptions};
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

/// The bytes of a project whose full checkpoint leaves calls out, more calls after it, and those bytes with no
/// checkpoint, which a reader scans block by block. A writer of today lists what is left out in a checkpoint right
/// after, which is taken out here.
fn left_unlisted(dir: &Path) -> (Vec<u8>, Vec<u8>) {
    let path = dir.join("made.wwt");
    let s = Store::open(&path, StoreOptions::deterministic()).expect("created");
    for n in 0..RUNS {
        record(&s, n);
    }
    drop(s);
    let bytes = std::fs::read(&path).expect("the file");
    let (mut at, mut records, mut full) = (0, 0, None);
    let without = |a: Range<usize>| [&bytes[..a.start], &bytes[a.end..]].concat();
    while at < bytes.len() {
        let block = Block::read(&bytes[at..]).expect("a whole block");
        let end = at + block.len();
        if block.kind == BlockKind::Records {
            records = at as u64;
        }
        if block.kind == BlockKind::Index {
            let ix = IndexBlock::read(&block).expect("an index block");
            if let Some(Range { start, .. }) = full {
                return (without(at..end), without(start..end));
            }
            assert!(ix.len() + ix.entry_len() > INDEX_LEN_MAX, "the first checkpoint is full");
            let last = ix.entries().last().expect("entries").offset;
            // a run's definitions and its first entry: the call that asked for the checkpoint
            assert!(records > last, "a call is left out");
            full = Some(at..end);
        }
        at = end;
    }
    let full = full.expect("a full checkpoint");
    (without(at..at), without(full))
}

struct Made {
    dir: tempfile::TempDir,
    bytes: Vec<u8>,
    truth: BTreeMap<String, String>,
}

impl Made {
    /// The project and the state its entries give, read block by block with no index.
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("a folder");
        let (bytes, scan) = left_unlisted(dir.path());
        let scanned = dir.path().join("scanned.wwt");
        std::fs::write(&scanned, scan).expect("written");
        let p = ProjectFile::open(&scanned, ProjectOptions::deterministic()).expect("opened");
        assert!(p.lost().is_empty(), "{:?}", p.lost());
        let truth = state_of(&p);
        drop(p);
        Self { dir, bytes, truth }
    }

    fn copy(&self, name: &str) -> PathBuf {
        let path = self.dir.path().join(format!("{name}.wwt"));
        std::fs::write(&path, &self.bytes).expect("written");
        path
    }

    /// The project at `path` holds every call, opened to read and to write.
    fn whole(&self, path: &Path, how: &str) {
        Store::open_read(path, StoreOptions::deterministic(), Follow::OnRefresh).unwrap_or_else(|e| panic!("{how}: open to read: {e}"));
        let p = ProjectFile::open(path, ProjectOptions::deterministic()).unwrap_or_else(|e| panic!("{how}: open to write: {e}"));
        assert!(p.lost().is_empty(), "{how}: {:?}", p.lost());
        let state = state_of(&p);
        for (k, v) in &self.truth {
            assert_eq!(state.get(k), Some(v), "{how}: {k}");
        }
    }
}

#[test]
fn a_project_with_blocks_no_index_lists_opens_whole_and_stays_whole() {
    let made = Made::new();
    made.whole(&made.copy("as is"), "as is");
    // each step with a run seed of its own
    type Step = fn(&Store, u64);
    let on: Step = |s, seed| {
        record(s, seed);
    };
    let cut: Step = |s, _| s.project().cut().expect("cut");
    let compact: Step = |s, seed| {
        let hidden = record(s, seed);
        s.delete_run(hidden).expect("deleted");
        s.compact().expect("compacted");
    };
    let ways: [(&str, &[Step]); 6] = [
        ("opened", &[]),
        ("written on", &[on]),
        ("cut", &[cut]),
        ("written on, cut, written on", &[on, cut, on]),
        ("compacted", &[compact]),
        ("compacted, cut, written on", &[compact, cut, on]),
    ];
    for (how, steps) in ways {
        for close in [false, true] {
            let path = made.copy(&format!("{how} {close}"));
            let mut s = Store::open(&path, StoreOptions::deterministic()).expect("opened");
            for (step, seed) in steps.iter().zip(2 * RUNS..) {
                step(&s, seed);
                // as a host that stops and starts again between the steps
                drop(s);
                s = Store::open(&path, StoreOptions::deterministic()).expect("opened again");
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
