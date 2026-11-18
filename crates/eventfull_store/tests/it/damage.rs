//! A damaged chunk under the leaf nodes, as the read path review probed it (CORE-79): what a query says of a chunk
//! depends only on what reads found out about it, never on how the query's range lines up with the nodes.

use eventfull_store::{ChainReader, ChunkChecks, ReadMode, StoreError};
use eventfull_time::{Tick, TickSpan};

use super::common;
use super::live::{cache, options, track_id, writer};

fn damaged(e: StoreError) -> bool {
    matches!(e, StoreError::Damaged(_))
}

/// 5000 items in chunks of 256, a byte flipped in chunk 3; the reader's bytes and the track.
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

/// Overview checks, Prefix: a wide node takes the bad chunk from the nodes unread until a read finds it bad; from
/// then on every node and segments over it, wide or narrow, gives the damage.
#[test]
fn damage_found_by_any_read_is_said_by_every_range() {
    let (bytes, id, hit) = hurt_chain();
    let r = ChainReader::from_bytes(vec![bytes], ReadMode::Prefix).expect("open");
    let reads = r.event_reads(id).expect("reads");
    let wide = reads.node(0..2048).expect("no read found it yet").expect("items");
    assert!(wide.unread > 0, "taken unread: {wide:?}");
    assert!(damaged(reads.node(0..1024).expect_err("reads chunk 3")));
    for range in [0..2048, 0..4096, 0..1024, hit..hit + 1] {
        assert!(damaged(reads.node(range.clone()).expect_err("known damaged")), "{range:?}");
    }
    assert!(damaged(reads.get(hit + 5).expect_err("get")));
    for window in [1u64 << 40, 1 << 20] {
        assert!(damaged(segments(&reads, window).expect_err("segments")), "window {window}");
    }
    let again = r.event_reads(id).expect("reads");
    assert!(damaged(again.node(0..2048).expect_err("known for every reads of the reader")));
}

/// Strict checks, Prefix: the first wide look checks the chunks it covers, and gives the damage.
#[test]
fn strict_checks_find_damage_at_the_first_look() {
    let (bytes, id, _) = hurt_chain();
    let r = ChainReader::from_bytes(vec![bytes], ReadMode::Prefix).expect("open");
    let reads = r.event_reads(id).expect("reads").with_checks(ChunkChecks::Strict);
    assert!(damaged(reads.node(0..2048).expect_err("checked first")));
    assert!(damaged(segments(&reads, 1 << 40).expect_err("segments")));
    let v = r.event_reads(id).expect("reads").verify(0..u64::MAX).expect("verify");
    assert_eq!(v.damaged.len(), 1, "{v:?}");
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

/// A snapshot's chunks start checked, as their writer wrote them: a wide node answers from the nodes until a read
/// finds a chunk's block bad on disk; from then on every range over it gives the damage.
#[test]
fn a_snapshot_says_damage_from_the_read_that_finds_it() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 31, options(256, 0));
    let live = w.live();
    for i in 0..5000i64 {
        w.push(1, Tick(i * 10), Tick(i * 10), (i % 3) as u32, b"x").expect("push");
    }
    let snap = live.snapshot();
    let t = &snap.tracks[&track_id()];
    let c = t.sealed.iter().nth(3).expect("chunk 3").clone();
    let done = c.piece.dir.join(ww_tape::piece::piece_name(c.piece.seq));
    let path = if done.exists() {
        done
    } else {
        ww_tape::writer::partial_name(&done)
    };
    let mut bytes = std::fs::read(&path).expect("read piece");
    bytes[(c.offset + u64::from(c.len) - 8) as usize] ^= 0x20;
    std::fs::write(&path, bytes).expect("write");
    let cache = cache();
    let reads = t.reads(cache.clone()).expect("reads");
    let wide = reads.node(0..2048).expect("checked as written").expect("items");
    assert_eq!(wide.unread, 0, "a writer's chunks are checked");
    assert!(damaged(reads.get(c.first_item + 5).expect_err("the read finds it")));
    assert!(damaged(reads.node(0..2048).expect_err("wide")));
    assert!(damaged(reads.node(0..1000).expect_err("narrow")));
    let later = snap.tracks[&track_id()].reads(cache).expect("reads");
    assert!(damaged(later.node(0..4096).expect_err("known for later reads")));
    drop(w);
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
