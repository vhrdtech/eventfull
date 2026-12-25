//! Item times read apart from the payloads (CORE-149): a read of times fetches a large chunk's head and the
//! payload segment of its time columns, never its payload bytes past that segment, and keeps the times apart from the
//! chunk bodies in the chunk cache.

use std::sync::Arc;

use eventfull_store::{ChunkCache, ChunkChecks, CloseAs, OpenFiles, ReadMode, RunReader, StoreError};
use eventfull_time::Tick;

use crate::common;
use crate::live::{options, track_id, writer};

/// Items of these tests' runs.
const ITEMS: u64 = 64;
/// Items of a chunk: each chunk holds 320 KiB of payloads, five payload segments.
const CHUNK: u32 = 8;
/// Bytes of an item's payload, which no codec makes smaller.
const PAYLOAD: usize = 40 << 10;
/// Bytes of one payload segment of a chunk block.
const SEGMENT: u64 = 64 << 10;
/// Most bytes of a chunk's head: its columns and the CRCs of its five segments.
const HEAD_MAX: u64 = 1 << 10;

/// Item `i`'s payload: xorshift bytes seeded by `i`, which no codec compresses.
fn payload(i: u64) -> Vec<u8> {
    let mut x = i.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    (0..PAYLOAD)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

fn start(i: u64) -> i64 {
    i.cast_signed() * 1000
}

/// A writer of `ITEMS` items of large payloads, all pushed.
fn pushed(root: &std::path::Path) -> common::W {
    let mut w = writer(root, 3, options(CHUNK, 0));
    for i in 0..ITEMS {
        w.push(1, Tick(start(i)), Tick(start(i)), 0, &payload(i)).expect("push");
    }
    w
}

/// The starts of every item, read by [eventfull_store::EventReads::iter_times].
fn starts(reads: &eventfull_store::EventReads<'_>) -> Vec<i64> {
    reads.iter_times(0..ITEMS).map(|t| t.expect("times").start).collect()
}

fn expected_starts() -> Vec<i64> {
    (0..ITEMS).map(start).collect()
}

/// A finished run's times read whole, then one item's times, its start and a lower bound: each chunk fetched once,
/// its head and its first payload segment alone; its payloads read whole after.
#[test]
fn a_times_read_pulls_no_payload_bytes() {
    let root = tempfile::tempdir().expect("scratch");
    let done = pushed(root.path()).close(CloseAs::Closed).expect("close");
    let r = RunReader::open(&common::project_path(root.path()), done.id, ReadMode::Prefix).expect("open");
    let chunks = r.events.chunks(track_id()).unwrap().len() as u64;
    let on_disk: u64 = r.events.chunks(track_id()).unwrap().iter().map(|c| u64::from(c.len)).sum();
    assert_eq!(chunks, ITEMS / u64::from(CHUNK));
    assert!(on_disk > ITEMS * PAYLOAD as u64, "payloads not compressed: {on_disk} bytes");
    for reads in [
        r.events.event_reads(track_id()).expect("reads").without_cache(),
        r.events.event_reads(track_id()).expect("reads"),
    ] {
        let before = reads.counters();
        assert_eq!(starts(&reads), expected_starts());
        let read = reads.counters().since(&before);
        assert_eq!(read.parses as u64, chunks, "each chunk's times read once: {read:?}");
        assert!(read.bytes_read <= chunks * (HEAD_MAX + SEGMENT), "{read:?} of {on_disk} bytes on disk");
        assert_eq!(reads.times(13).expect("times").map(|t| t.start), Some(start(13)));
        assert_eq!(reads.start(40).expect("start"), Some(start(40)));
        assert_eq!(reads.lower_bound(start(21) - 1).expect("lower bound"), 21);
        assert_eq!(reads.get(13).expect("get").expect("item 13").payload, payload(13), "the payloads read whole");
    }
}

/// A live run's times read through a cache keep the times apart, no chunk body: read again, they are warm; the items
/// then read their bodies; with no budget for times, the times read the bodies.
#[test]
fn the_cache_keeps_times_apart_from_the_bodies() {
    let root = tempfile::tempdir().expect("scratch");
    // room for every body
    let cache = ChunkCache::new(8 << 20, OpenFiles::new(eventfull_store::OPEN_FILES_MAX));
    let w = pushed(root.path());
    let snap = w.live().snapshot();
    let t = snap.tracks.get(&track_id()).expect("the track");
    let reads = t.reads(Arc::clone(&cache)).expect("reads");
    assert_eq!(starts(&reads), expected_starts());
    assert_eq!((cache.bytes(), cache.checks()), (0, 0), "no chunk body read");
    let times = cache.times_bytes();
    assert!(times > 0 && times < 64 << 10, "{times} bytes of times kept");
    let before = reads.counters();
    assert_eq!(starts(&reads), expected_starts());
    assert!(reads.counters().since(&before).warm(), "the times kept are read again");
    let all: Vec<Vec<u8>> = reads.iter_items(0..ITEMS).map(|i| i.expect("an item").payload).collect();
    assert_eq!(all, (0..ITEMS).map(payload).collect::<Vec<_>>());
    assert!(cache.bytes() > 0, "the bodies are kept");
    cache.set_times_budget(0);
    assert_eq!(cache.times_bytes(), 0);
    let before = reads.counters();
    assert_eq!(starts(&reads), expected_starts());
    assert_eq!(reads.counters().since(&before).parses, 0, "the times taken from the bodies held");
    drop(snap);
    w.close(CloseAs::Closed).expect("close");
}

fn damaged<T>(e: &Result<T, StoreError>) -> bool {
    matches!(e, Err(StoreError::Damaged(_)))
}

/// Flip a bit of chunk `k`'s block of `done`'s run at `at` bytes into it.
fn flip(root: &std::path::Path, done: &eventfull_store::RunClosed, k: usize, at: u64) {
    let path = &common::project_path(root);
    let r = RunReader::open(path, done.id, ReadMode::Prefix).expect("open");
    let c = r.events.chunks(track_id()).expect("the chain reads")[k];
    let was = std::fs::metadata(path).expect("piece").modified().expect("mtime");
    let mut bytes = std::fs::read(path).expect("piece");
    bytes[(c.offset + at) as usize] ^= 0x10;
    std::fs::write(path, bytes).expect("write");
    std::fs::File::options().write(true).open(path).expect("piece").set_modified(was).expect("mtime");
}

/// A chunk rotten in its last payload segment reads its times, not its payloads; once a payload read found it bad,
/// its times answer damage too, as its verdict does. One rotten in its time columns' segment answers damage at once.
/// Strict checks read each chunk whole before its times.
#[test]
fn rotten_chunks_answer_as_their_verdicts() {
    let root = tempfile::tempdir().expect("scratch");
    let done = pushed(root.path()).close(CloseAs::Closed).expect("close");
    let path = common::project_path(root.path());
    let len = |k: usize| {
        let r = RunReader::open(&path, done.id, ReadMode::Prefix).expect("open");
        u64::from(r.events.chunks(track_id()).unwrap()[k].len)
    };
    flip(root.path(), &done, 2, len(2) - 100);
    flip(root.path(), &done, 5, HEAD_MAX + 100);

    let r = RunReader::open(&path, done.id, ReadMode::Prefix).expect("open");
    let reads = r.events.event_reads(track_id()).expect("reads");
    assert_eq!(reads.start(17).expect("chunk 2's times read"), Some(start(17)));
    assert!(damaged(&reads.start(41)), "chunk 5's times are rotten");
    assert!(damaged(&reads.get(17)), "chunk 2's payloads are rotten");
    assert!(damaged(&reads.start(17)), "chunk 2 found bad");

    let r = RunReader::open(&path, done.id, ReadMode::Prefix).expect("open");
    let reads = r.events.event_reads(track_id()).expect("reads").without_cache().with_checks(ChunkChecks::Strict);
    let before = reads.counters();
    assert_eq!(reads.start(3).expect("chunk 0"), Some(start(3)));
    assert_eq!(reads.counters().since(&before).bytes_read, len(0), "chunk 0 read whole");
    assert!(damaged(&reads.start(17)), "strict: chunk 2 checked whole");
}

/// A read of times alone checks what it counts from: the head and time columns of each chunk, so the count of the
/// chunks under a node no read checked drops to 0 without a payload read (CORE-151). Strict checks still read
/// each chunk whole: a times check is no check of its payloads. One rotten in its time segment still answers damage.
#[test]
fn a_times_read_leaves_no_chunk_unread() {
    let root = tempfile::tempdir().expect("scratch");
    let done = pushed(root.path()).close(CloseAs::Closed).expect("close");
    let path = common::project_path(root.path());
    let r = RunReader::open(&path, done.id, ReadMode::Prefix).expect("open");
    let reads = r.events.event_reads(track_id()).expect("reads").without_cache();
    let chunks = ITEMS / u64::from(CHUNK);
    assert_eq!(reads.node(0..ITEMS).expect("node").expect("items").unread as u64, chunks, "no chunk read yet");
    let before = reads.counters();
    assert_eq!(starts(&reads), expected_starts());
    assert!(reads.counters().since(&before).bytes_read <= chunks * (HEAD_MAX + SEGMENT), "times alone read");
    assert_eq!(reads.node(0..ITEMS).expect("node").expect("items").unread, 0, "every chunk's times checked");

    let strict = r.events.event_reads(track_id()).expect("reads").without_cache().with_checks(ChunkChecks::Strict);
    let before = strict.counters();
    assert_eq!(strict.start(3).expect("chunk 0"), Some(start(3)));
    let len0 = u64::from(r.events.chunks(track_id()).unwrap()[0].len);
    assert_eq!(strict.counters().since(&before).bytes_read, len0, "strict: chunk 0 read whole after its times");

    let root = tempfile::tempdir().expect("scratch");
    let done = pushed(root.path()).close(CloseAs::Closed).expect("close");
    let path = common::project_path(root.path());
    flip(root.path(), &done, 5, HEAD_MAX + 100);
    let r = RunReader::open(&path, done.id, ReadMode::Prefix).expect("open");
    let reads = r.events.event_reads(track_id()).expect("reads").without_cache();
    assert!(reads.iter_times(0..ITEMS).any(|t| damaged(&t)), "chunk 5's times are rotten");
    assert!(damaged(&reads.node(0..ITEMS)), "the node over chunk 5 answers its damage");
    assert_eq!(reads.node(0..40).expect("node").expect("items").unread, 0, "the chunks before it checked");
}
