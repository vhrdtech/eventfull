//! [EventReads::node_extent] reads only the chunks its range cuts (CORE-251): of a track whose directory has no leaf
//! node over them, every other chunk is taken from its index entry, in an overview and in a strict read.

use std::collections::BTreeSet;
use std::ops::Range;

use super::tests::{fetched_with, open_run, run_with};
use super::*;
use crate::sync::Mutex;

/// Items of the track, in chunks of [CHUNK].
const ITEMS: u64 = 3000;
const CHUNK: u32 = 3;

/// The chunks cut by `range`: those holding items of it and items outside it.
fn cut_by(range: &Range<u64>) -> BTreeSet<usize> {
    let chunk = u64::from(CHUNK);
    let mut cut = BTreeSet::new();
    if !range.start.is_multiple_of(chunk) {
        cut.insert((range.start / chunk) as usize);
    }
    if !range.end.is_multiple_of(chunk) && range.end < ITEMS {
        cut.insert((range.end / chunk) as usize);
    }
    cut
}

/// The aligned blocks a lane cuts its cells by, down to one of 2 items, and ranges cut as a layer's ordinals cut them.
fn ranges() -> Vec<Range<u64>> {
    let mut out = vec![0..ITEMS, 1..ITEMS - 1, ITEMS / 3 + 1..ITEMS / 3 * 2 + 2];
    let mut size = ITEMS.next_power_of_two();
    while size >= 2 {
        out.extend((0..ITEMS).step_by(size as usize * 37).map(|a| a..(a + size).min(ITEMS)));
        size /= 2;
    }
    out
}

/// An extent fetches the chunks its range cuts and no other, and gives the times its node gives, which fetches every
/// chunk of the range.
#[test]
fn an_extent_fetches_only_the_chunks_its_range_cuts() {
    let root = tempfile::tempdir().expect("scratch");
    let r = run_with(root.path(), CHUNK, ITEMS.cast_signed());
    let fetched = Mutex::new(crate::marks::Marks::On.lock("test"), BTreeSet::new());
    let took = || std::mem::take(&mut *fetched.held("no panic holds it"));
    let reads = |checks| {
        fetched_with(&r, false, |i, copy, own| {
            fetched.held("no panic holds it").insert(i);
            own(i, copy)
        })
        .with_checks(checks)
    };
    for checks in [ChunkChecks::Overview, ChunkChecks::Strict] {
        for range in ranges() {
            let q = reads(checks);
            if checks == ChunkChecks::Strict {
                q.verify(0..ITEMS).expect("verify");
                took();
            }
            let extent = q.node_extent(range.clone()).expect("an extent").expect("items");
            let read = took();
            assert!(read.is_subset(&cut_by(&range)), "{checks:?} extent {range:?} fetched {read:?}");
            let node = reads(ChunkChecks::Overview).node(range.clone()).expect("a node").expect("items");
            let all = took();
            let chunks = (range.end.div_ceil(u64::from(CHUNK)) - range.start / u64::from(CHUNK)) as usize;
            assert_eq!(all.len(), chunks, "a node of {range:?} fetches each of its chunks");
            let times = |s: EventSummary| (s.first_start, s.last_start, s.latest_end);
            assert_eq!(times(extent), times(node), "{checks:?} extent {range:?}");
        }
    }
}

/// A salvaging read, whose chunks may hold fewer items than their entries say, takes none from its entry.
#[test]
fn a_salvaging_read_takes_no_chunk_from_its_entry() {
    let root = tempfile::tempdir().expect("scratch");
    drop(run_with(root.path(), CHUNK, 30));
    let r = open_run(root.path(), crate::ReadMode::Salvage);
    let fetched = Mutex::new(crate::marks::Marks::On.lock("test"), BTreeSet::new());
    let reads = fetched_with(&r, false, |i, copy, own| {
        fetched.held("no panic holds it").insert(i);
        own(i, copy)
    });
    let extent = reads.node_extent(0..30).expect("an extent").expect("items");
    assert_eq!((extent.first_start, extent.last_start), (0, 290));
    assert_eq!(fetched.held("no panic holds it").len(), 10, "every chunk fetched");
}
