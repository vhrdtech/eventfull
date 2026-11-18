//! A damaged chunk, as the read path reviews probed it (CORE-79): every read answers as on main, each read that
//! covers a damaged chunk reads it and gives its damage, so two views of the same chunk agree.

use eventfull_store::{ChainReader, ReadMode, StoreError};
use eventfull_time::{Tick, TickSpan};

use super::common;
use super::live::{cache, options, track_id, writer};

fn damaged(e: &StoreError) -> bool {
    matches!(e, StoreError::Damaged(_))
}

/// 5000 items in chunks of 256, a byte flipped in chunk 3; the reader's bytes, the track and chunk 3's first item.
fn hurt_chain() -> (Vec<u8>, eventfull_core::TrackId, u64) {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = eventfull_store::RunOptions::deterministic();
    o.chunk_items = 256;
    let (done, written) = common::write(root.path(), 5000, 41, o);
    let mut bytes = std::fs::read(&done.events[0].path).expect("read");
    let id = eventfull_store::describe::track_def_id(&written[2].def);
    let hit = ChainReader::from_bytes(vec![bytes.clone()], ReadMode::Prefix).expect("open").chunks(id)[3];
    bytes[(hit.offset + u64::from(hit.len) - 40) as usize] ^= 0x10;
    (bytes, id, hit.first_item)
}

fn segments(reads: &eventfull_store::EventReads<'_>, window: u64) -> Result<usize, StoreError> {
    let range = TickSpan::new(Tick(-1_000_000_000_000), Tick(1_000_000_000_000)).expect("span");
    reads.segments(range, window).and_then(|s| s.collect::<Result<Vec<_>, _>>()).map(|v| v.len())
}

/// A snapshot of 5000 items in chunks of 256 with chunk `hit`'s block flipped on disk after sealing.
fn hurt_snapshot(root: &std::path::Path, hit: usize) -> (common::W, eventfull_store::RunSnapshot, eventfull_store::ChunkLoc) {
    let mut w = writer(root, 31, options(256, 0));
    let live = w.live();
    for i in 0..5000i64 {
        w.push(1, Tick(i * 10), Tick(i * 10), (i % 3) as u32, b"x").expect("push");
    }
    let snap = live.snapshot();
    let c = snap.tracks[&track_id()].sealed.iter().nth(hit).expect("chunk").clone();
    let done = c.piece.dir.join(ww_tape::piece::piece_name(c.piece.seq));
    let path = if done.exists() {
        done
    } else {
        ww_tape::writer::partial_name(&done)
    };
    let mut bytes = std::fs::read(&path).expect("read piece");
    bytes[(c.offset + u64::from(c.len) - 8) as usize] ^= 0x20;
    std::fs::write(&path, bytes).expect("write");
    (w, snap, c)
}

/// Prefix: every node and segments over the bad chunk, wide or narrow, gives its damage, from the first look.
#[test]
fn every_range_over_a_bad_chunk_gives_its_damage() {
    let (bytes, id, hit) = hurt_chain();
    let r = ChainReader::from_bytes(vec![bytes], ReadMode::Prefix).expect("open");
    let reads = r.event_reads(id).expect("reads");
    for range in [0..2048, 0..4096, 0..1024, hit..hit + 1] {
        assert!(damaged(&reads.node(range.clone()).expect_err("over chunk 3")), "{range:?}");
    }
    assert!(damaged(&reads.get(hit + 5).expect_err("get")));
    for window in [1u64 << 40, 1 << 20] {
        assert!(damaged(&segments(&reads, window).expect_err("segments")), "window {window}");
    }
    reads.node(0..hit).expect("before the bad chunk");
}

/// items() finds chunk 3 bad; a wide node over it says so too (review probe F1, chain).
#[test]
fn chain_items_and_a_wide_node_agree() {
    let (bytes, id, _) = hurt_chain();
    let r = ChainReader::from_bytes(vec![bytes], ReadMode::Prefix).expect("open");
    assert!(r.items(id, None).expect("items").stopped.is_some(), "items() stops at the damage");
    assert!(damaged(&r.event_reads(id).expect("reads").node(0..2048).expect_err("node reads chunk 3")));
}

/// Two readers on the same bytes say the same of chunk 3 (review probe F3).
#[test]
fn two_chain_readers_agree() {
    let (bytes, id, hit) = hurt_chain();
    let r1 = ChainReader::from_bytes(vec![bytes.clone()], ReadMode::Prefix).expect("open");
    let r2 = ChainReader::from_bytes(vec![bytes], ReadMode::Prefix).expect("open");
    assert!(damaged(&r1.event_reads(id).expect("reads").get(hit + 5).expect_err("r1")));
    assert!(damaged(&r2.event_reads(id).expect("reads").node(0..2048).expect_err("r2")));
}

/// A snapshot's items() finds chunk 3 bad on disk; its reads' wide node says so too (review probe F1, snapshot).
#[test]
fn snapshot_items_and_a_wide_node_agree() {
    let root = tempfile::tempdir().expect("scratch");
    let (w, snap, _) = hurt_snapshot(root.path(), 3);
    let t = &snap.tracks[&track_id()];
    let cache = cache();
    assert!(t.items(None, &cache).expect("items").stopped.is_some());
    assert!(damaged(&t.reads(cache).expect("reads").node(0..2048).expect_err("node reads chunk 3")));
    drop(w);
}

/// Reads that kept chunk 3 parsed from before the damage answer from that copy for every query, node and get alike;
/// new reads find the damage for every query (review probe F4).
#[test]
fn one_reads_agrees_with_itself() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 31, options(256, 0));
    let live = w.live();
    for i in 0..5000i64 {
        w.push(1, Tick(i * 10), Tick(i * 10), (i % 3) as u32, b"x").expect("push");
    }
    let snap = live.snapshot();
    let t = &snap.tracks[&track_id()];
    let a = t.reads(cache()).expect("reads");
    let c = t.sealed.iter().nth(3).expect("chunk").clone();
    a.get(c.first_item + 5).expect("good before the damage").expect("an item");
    let done = c.piece.dir.join(ww_tape::piece::piece_name(c.piece.seq));
    let path = if done.exists() {
        done
    } else {
        ww_tape::writer::partial_name(&done)
    };
    let mut bytes = std::fs::read(&path).expect("read piece");
    bytes[(c.offset + u64::from(c.len) - 8) as usize] ^= 0x20;
    std::fs::write(&path, bytes).expect("write");
    let b = t.reads(cache()).expect("reads");
    assert!(damaged(&b.get(c.first_item + 5).expect_err("B finds it")));
    assert!(damaged(&b.node(0..2048).expect_err("B's node too")));
    a.node(0..2048).expect("A's kept copy");
    a.get(c.first_item + 5).expect("A's kept copy").expect("an item");
    drop(w);
}

/// Salvage: the bad chunk is salvaged, its items suspect; every range answers, wide or narrow.
#[test]
fn a_salvaged_chunk_answers_every_range() {
    let (bytes, id, hit) = hurt_chain();
    let r = ChainReader::from_bytes(vec![bytes], ReadMode::Salvage).expect("open");
    let reads = r.event_reads(id).expect("reads");
    let wide = reads.node(0..2048).expect("wide");
    assert!(reads.get(hit + 5).expect("get").expect("an item").suspect);
    assert_eq!(reads.node(0..2048).expect("wide").map(|n| n.flags), wide.map(|n| n.flags));
    reads.node(0..1024).expect("narrow");
    segments(&reads, 1 << 40).expect("segments");
    segments(&reads, 1 << 20).expect("segments");
}

/// A salvaged chunk's items are the same walked in a run (payloads walked in order) as looked up one by one,
/// suspect flags included (CORE-79).
#[test]
fn a_salvaged_chunk_walks_as_it_looks_up() {
    let (bytes, id, hit) = hurt_chain();
    let r = ChainReader::from_bytes(vec![bytes], ReadMode::Salvage).expect("open");
    let reads = r.event_reads(id).expect("reads");
    let range = hit.saturating_sub(10)..hit + 300;
    let walked: Vec<_> = reads.iter_items(range.clone()).map(|i| i.expect("an item")).collect();
    let looked: Vec<_> = range.filter_map(|o| reads.get(o).expect("get")).collect();
    assert_eq!(walked, looked);
    assert!(walked.iter().any(|i| i.suspect), "the salvaged chunk's items are suspect");
}
