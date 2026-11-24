//! A damaged chunk under the leaf nodes, as the read path review probed it (CORE-79): what a query says of a chunk
//! depends only on what reads found out about it, never on how the query's range lines up with the nodes.

use eventfull_store::{ChainReader, ChunkChecks, ReadMode, StoreError};
use eventfull_time::{Tick, TickSpan};

use super::common;
use super::live::{cache, options, track_id, writer};

fn damaged(e: &StoreError) -> bool {
    matches!(e, StoreError::Damaged(_))
}

/// 5000 items in chunks of 256, a byte flipped in chunk 3; the reader's bytes and the track.
pub(crate) fn hurt_chain() -> (Vec<u8>, eventfull_core::TrackId, u64) {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = eventfull_store::RunOptions::deterministic();
    o.chunk_items = 256;
    let (done, written) = common::write(root.path(), 5000, 41, o);
    let mut bytes = std::fs::read(done.events[0].path.as_ref().expect("a file")).expect("read");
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
    assert!(damaged(&reads.node(0..1024).expect_err("reads chunk 3")));
    for range in [0..2048, 0..4096, 0..1024, hit..hit + 1] {
        assert!(damaged(&reads.node(range.clone()).expect_err("known damaged")), "{range:?}");
    }
    assert!(damaged(&reads.get(hit + 5).expect_err("get")));
    for window in [1u64 << 40, 1 << 20] {
        assert!(damaged(&segments(&reads, window).expect_err("segments")), "window {window}");
    }
    let again = r.event_reads(id).expect("reads");
    assert!(damaged(&again.node(0..2048).expect_err("known for every reads of the reader")));
}

/// Strict checks, Prefix: the first wide look checks the chunks it covers, and gives the damage.
#[test]
fn strict_checks_find_damage_at_the_first_look() {
    let (bytes, id, _) = hurt_chain();
    let r = ChainReader::from_bytes(vec![bytes], ReadMode::Prefix).expect("open");
    let reads = r.event_reads(id).expect("reads").with_checks(ChunkChecks::Strict);
    assert!(damaged(&reads.node(0..2048).expect_err("checked first")));
    assert!(damaged(&segments(&reads, 1 << 40).expect_err("segments")));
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
    let done = c.piece.path().expect("a file");
    let path = if done.exists() { done } else { crate::common::partial_name(&done) };
    let mut bytes = std::fs::read(&path).expect("read piece");
    bytes[(c.offset + u64::from(c.len) - 8) as usize] ^= 0x20;
    std::fs::write(&path, bytes).expect("write");
    let cache = cache();
    let reads = t.reads(cache.clone()).expect("reads");
    let wide = reads.node(0..2048).expect("not found yet").expect("items");
    assert_eq!(wide.unread, 8, "a writer's chunks are unread until a read checks them");
    assert!(damaged(&reads.get(c.first_item + 5).expect_err("the read finds it")));
    assert!(damaged(&reads.node(0..2048).expect_err("wide")));
    assert!(damaged(&reads.node(0..1000).expect_err("narrow")));
    let later = snap.tracks[&track_id()].reads(cache).expect("reads");
    assert!(damaged(&later.node(0..4096).expect_err("known for later reads")));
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

/// The read path reviews' conflicts (CORE-79), now agreements: once any read of a chunk found it damaged, every
/// other view of that chunk says so, in the same reader, in another reader of the same verdicts and in reads that
/// kept the chunk parsed from before; strict checks and verify read a chunk's stored bytes, never trusting its writer.
/// Each test is one of the review's probes, asserting what the store now agrees on.
pub(crate) mod agreement {
    use eventfull_store::{ChainReader, ChunkChecks, CloseAs, ReadMode, Store, StoreError, StoreOptions, StoreRoots, StoreWriter};
    use eventfull_time::{Tick, TickSpan};

    use super::super::common::{self, HOST};
    use super::super::live::{cache, options, track_id, writer};
    use super::{damaged, hurt_chain};

    /// The piece file holding chunk `c` and its bytes before a byte `at_end` from the chunk's end was flipped.
    pub(crate) fn hurt_file(c: &eventfull_store::ChunkLoc, at_end: u64) -> (std::path::PathBuf, Vec<u8>) {
        let done = c.piece.path().expect("a file");
        let path = if done.exists() { done } else { crate::common::partial_name(&done) };
        let whole = std::fs::read(&path).expect("read piece");
        let mut bad = whole.clone();
        bad[(c.offset + u64::from(c.len) - at_end) as usize] ^= 0x20;
        std::fs::write(&path, &bad).expect("write");
        (path, whole)
    }

    fn hurt_snapshot_chunk(t: &eventfull_store::TrackSnapshot, i: usize) -> eventfull_store::ChunkLoc {
        let c = t.sealed.iter().nth(i).expect("chunk").clone();
        hurt_file(&c, 8);
        c
    }

    fn store(root: &std::path::Path, session: u64) -> Store {
        Store::open(StoreRoots::one(root), StoreOptions { session: Some(session), ..StoreOptions::deterministic() }).expect("open")
    }

    fn begin(store: &Store, seed: u64, chunk: u32) -> common::W<StoreWriter> {
        let mut w = common::W::new(store.begin_run(&common::run_record(seed), options(chunk, 0)).expect("begin"));
        w.add_clock(&common::clock(HOST, "host")).expect("clock");
        let def = common::track(1, 1, "rx", "a", eventfull_core::EventsDef { ends: eventfull_core::Ends::Instants, flags: true });
        w.add_events_track(&def).expect("track");
        w
    }

    /// 5000 items of a live run in chunks of 256, its writer and its snapshot's track.
    fn written(root: &std::path::Path) -> (common::W, eventfull_store::RunSnapshot) {
        let mut w = writer(root, 31, options(256, 0));
        let live = w.live();
        for i in 0..5000i64 {
            w.push(1, Tick(i * 10), Tick(i * 10), (i % 3) as u32, b"x").expect("push");
        }
        let snap = live.snapshot();
        (w, snap)
    }

    /// Probe P2: count over a chunk known damaged gives the damage, as node does; len is an index fact and still
    /// counts the chunk. Before any read found it, count counts the chunk unread.
    #[test]
    fn count_over_known_damage_gives_it() {
        let (bytes, id, hit) = hurt_chain();
        let r = ChainReader::from_bytes(vec![bytes], ReadMode::Prefix).expect("open");
        let reads = r.event_reads(id).expect("reads");
        let (a, b) = reads.extent().expect("extent");
        let all = TickSpan::new(Tick(a), Tick(b + 1)).expect("span");
        let before = reads.count(all).expect("not found yet");
        assert_eq!(before.items, 5000);
        assert!(before.unread > 0, "{before:?}");
        assert!(damaged(&reads.get(hit + 5).expect_err("found")));
        assert!(damaged(&reads.node(0..5000).expect_err("node")));
        assert!(damaged(&reads.count(all).expect_err("count over the whole track")));
        let to_last = TickSpan::new(Tick(a), Tick(reads.start(4999).expect("start").expect("held"))).expect("span");
        assert!(damaged(&reads.count(to_last).expect_err("count to the last start")));
        assert_eq!(reads.len(), 5000, "an index fact");
    }

    /// Probe P3: a chunk this process wrote, bad on disk: an overview takes it from its nodes counted unread; a strict
    /// node and verify read its file and find it, before any other read did.
    #[test]
    fn strict_and_verify_read_a_written_chunk_from_its_file() {
        let root = tempfile::tempdir().expect("scratch");
        let (w, snap) = written(root.path());
        let t = &snap.tracks[&track_id()];
        let c = hurt_snapshot_chunk(t, 3);
        let overview = t.reads(cache()).expect("reads").node(0..2048).expect("taken from the nodes").expect("items");
        assert_eq!(overview.unread, 8, "written here, counted unread all the same");
        let reads = t.reads(cache()).expect("reads").with_checks(ChunkChecks::Strict);
        assert!(damaged(&reads.node(0..2048).expect_err("strict reads the file")));
        let v = t.reads(cache()).expect("reads").verify(0..5000).expect("verify");
        assert!(v.checked > 0, "{v:?}");
        assert_eq!(v.damaged.len(), 1, "{v:?}");
        assert!(damaged(&t.reads(cache()).expect("reads").get(c.first_item + 5).expect_err("found")));
        drop(w);
    }

    /// Probe P4: after the hand-over to files, with a snapshot still held, a strict node and verify of the files read
    /// the bytes the writer wrote.
    #[test]
    fn after_the_hand_over_verify_reads_the_files() {
        let root = tempfile::tempdir().expect("scratch");
        let store = store(root.path(), 3);
        let mut w = begin(&store, 11, 50);
        for i in 0..200i64 {
            w.push(1, Tick(i), Tick(i), 0, &[i as u8; 32]).expect("push");
        }
        let snap = store.snapshot().expect("snapshot");
        let (_, live) = snap.runs.iter().next().expect("run");
        let c = live.tracks.get(&track_id()).expect("track").sealed.iter().next().expect("chunk 0").clone();
        let done = w.close(CloseAs::Closed).expect("close");
        hurt_file(&c, 8);
        let r = store.read_run(done.id).expect("read");
        let strict = r.events.event_reads(track_id()).expect("reads").with_checks(ChunkChecks::Strict);
        assert!(damaged(&strict.node(0..200).expect_err("strict reads the file")));
        let v = r.events.event_reads(track_id()).expect("reads").verify(0..u64::MAX).expect("verify");
        assert_eq!(v.damaged.len(), 1, "{v:?}");
        drop(snap);
    }

    /// Probe P5: two stores opened on one folder in one process share the folder's verdicts: damage one found is the
    /// other's too, and stays for a reader of the bytes found bad after the file is written again.
    #[test]
    fn two_stores_of_one_folder_share_verdicts() {
        let root = tempfile::tempdir().expect("scratch");
        let (a, b) = (store(root.path(), 4), store(root.path(), 5));
        let mut w = begin(&a, 12, 50);
        for i in 0..200i64 {
            w.push(1, Tick(i), Tick(i), 0, &[i as u8; 32]).expect("push");
        }
        let done = w.close(CloseAs::Closed).expect("close");
        let id = done.id;
        let ra = a.read_run(id).expect("a reads");
        let c = ra.events.chunks(track_id())[0];
        let piece = eventfull_store::layout::piece_files(&done.dir.as_ref().expect("a folder").events()).expect("pieces")[0].clone();
        let whole = std::fs::read(&piece).expect("piece");
        let mut bad = whole.clone();
        bad[(c.offset + u64::from(c.len) - 8) as usize] ^= 0x20;
        // bit rot: the bytes change, the file's change time doesn't
        let was = std::fs::metadata(&piece).expect("piece").modified().expect("mtime");
        std::fs::write(&piece, &bad).expect("write");
        std::fs::File::options().write(true).open(&piece).expect("piece").set_modified(was).expect("mtime");
        assert!(damaged(&ra.events.event_reads(track_id()).expect("reads").get(5).expect_err("a finds it")));
        let rb = b.read_run(id).expect("b reads");
        // an overview reads no chunk: b gives the damage only as a found it
        let overview = rb.events.event_reads(track_id()).expect("reads").node(0..200);
        assert!(damaged(&overview.expect_err("b knows")));
        std::fs::write(&piece, &whole).expect("write");
        assert!(damaged(&ra.events.event_reads(track_id()).expect("reads").get(5).expect_err("a still knows")));
    }

    /// Probe P6: readers of pieces given as bytes, outside any run root, keep verdicts of their own: what one found,
    /// another never hears of.
    #[test]
    fn readers_outside_a_store_keep_their_own_verdicts() {
        let (bytes, id, hit) = hurt_chain();
        let r1 = ChainReader::from_bytes(vec![bytes.clone()], ReadMode::Prefix).expect("open");
        let r2 = ChainReader::from_bytes(vec![bytes], ReadMode::Prefix).expect("open");
        assert!(damaged(&r1.event_reads(id).expect("reads").get(hit + 5).expect_err("r1 finds it")));
        let n = r2.event_reads(id).expect("reads").node(0..2048).expect("r2 read nothing").expect("items");
        assert!(n.unread > 0, "{n:?}");
    }

    /// Probe P7: a summary's unread count is the same whoever asks: what verify found stays after its reader goes.
    #[test]
    fn a_summary_counts_the_same_unread_whoever_asks() {
        let root = tempfile::tempdir().expect("scratch");
        let store = store(root.path(), 6);
        let mut w = begin(&store, 13, 50);
        for i in 0..6000i64 {
            w.push(1, Tick(i), Tick(i), 0, &[1]).expect("push");
        }
        let done = w.close(CloseAs::Closed).expect("close");
        let unread = |r: &eventfull_store::RunReader| {
            r.events.event_reads(track_id()).expect("reads").node(0..4096).expect("node").expect("items").unread
        };
        let r = store.read_run(done.id).expect("read");
        assert!(r.events.event_reads(track_id()).expect("reads").verify(0..u64::MAX).expect("verify").checked > 0);
        assert_eq!(unread(&r), 0);
        drop(r);
        assert_eq!(unread(&store.read_run(done.id).expect("read")), 0, "the verdicts outlive the reader");
    }

    /// A walk holding a chunk across batches gives the damage another read found while it held it.
    #[test]
    fn a_held_chunk_gives_the_damage_found_while_held() {
        let root = tempfile::tempdir().expect("scratch");
        let (w, snap) = written(root.path());
        let t = &snap.tracks[&track_id()];
        let first = t.sealed.iter().nth(3).expect("chunk 3").first_item;
        let a = t.reads(cache()).expect("reads");
        let mut walk = a.iter_items(first..first + 200);
        for _ in 0..eventfull_store::ITEMS_BATCH_FIRST {
            walk.next().expect("an item").expect("good before the damage");
        }
        hurt_snapshot_chunk(t, 3);
        assert!(damaged(&t.reads(cache()).expect("reads").get(first + 100).expect_err("found by another read")));
        assert!(matches!(walk.next(), Some(Err(StoreError::Damaged(_)))), "the next batch of the held chunk");
        drop(w);
    }

    /// A verify over a snapshot keeps no copy in the store's cache.
    #[test]
    fn a_verify_leaves_the_cache_as_it_was() {
        let root = tempfile::tempdir().expect("scratch");
        let (w, snap) = written(root.path());
        let t = &snap.tracks[&track_id()];
        let cache = cache();
        let v = t.reads(cache.clone()).expect("reads").verify(0..5000).expect("verify");
        assert!(v.checked > 0 && v.damaged.is_empty(), "{v:?}");
        assert_eq!(cache.bytes(), 0);
        drop(w);
    }

    /// ChainReader::items finds chunk 3 bad; a wide node over it gives the damage.
    #[test]
    fn chain_items_then_wide_node() {
        let (bytes, id, _) = hurt_chain();
        let r = ChainReader::from_bytes(vec![bytes], ReadMode::Prefix).expect("open");
        assert!(r.items(id, None).expect("items").stopped.is_some());
        assert!(damaged(&r.event_reads(id).expect("reads").node(0..2048).expect_err("known damaged")));
    }

    /// Two readers of a store's run: one finds chunk 0 bad, the other's wide node gives the damage.
    #[test]
    fn two_readers_of_a_store() {
        let root = tempfile::tempdir().expect("scratch");
        let store = store(root.path(), 7);
        let mut w = begin(&store, 14, 50);
        for i in 0..400i64 {
            w.push(1, Tick(i), Tick(i), 0, &[i as u8; 32]).expect("push");
        }
        let done = w.close(CloseAs::Closed).expect("close");
        let (r1, r2) = (store.read_run(done.id).expect("read"), store.read_run(done.id).expect("read"));
        let piece = eventfull_store::layout::piece_files(&done.dir.as_ref().expect("a folder").events()).expect("pieces")[0].clone();
        let c = r1.events.chunks(track_id())[0];
        let mut bytes = std::fs::read(&piece).expect("piece");
        bytes[(c.offset + u64::from(c.len) - 8) as usize] ^= 0x20;
        std::fs::write(&piece, &bytes).expect("write");
        assert!(damaged(&r1.events.event_reads(track_id()).expect("reads").get(5).expect_err("damaged")));
        assert!(damaged(
            &r2.events.event_reads(track_id()).expect("reads").node(0..400).expect_err("the other reader knows")
        ));
    }

    /// TrackSnapshot::items finds chunk 3 bad on disk; the snapshot's reads give the damage for a wide node.
    #[test]
    fn snapshot_items_then_wide_node() {
        let root = tempfile::tempdir().expect("scratch");
        let mut w = writer(root.path(), 31, options(256, 0));
        let live = w.live();
        for i in 0..5000i64 {
            w.push(1, Tick(i * 10), Tick(i * 10), (i % 3) as u32, b"x").expect("push");
        }
        let snap = live.snapshot();
        let t = &snap.tracks[&track_id()];
        hurt_snapshot_chunk(t, 3);
        let cache = cache();
        assert!(t.items(None, &cache).expect("items").stopped.is_some());
        assert!(damaged(&t.reads(cache).expect("reads").node(0..2048).expect_err("known damaged")));
        drop(w);
    }

    /// Reads A keep chunk 3 parsed from before the damage; reads B find it bad. A's node and A's get on the chunk
    /// both give the damage.
    #[test]
    fn kept_parse_gives_recorded_damage() {
        let root = tempfile::tempdir().expect("scratch");
        let mut w = writer(root.path(), 31, options(256, 0));
        let live = w.live();
        for i in 0..5000i64 {
            w.push(1, Tick(i * 10), Tick(i * 10), (i % 3) as u32, b"x").expect("push");
        }
        let snap = live.snapshot();
        let t = &snap.tracks[&track_id()];
        let a = t.reads(cache()).expect("reads");
        let first = t.sealed.iter().nth(3).expect("chunk").first_item;
        a.get(first + 5).expect("good before the damage").expect("an item");
        hurt_snapshot_chunk(t, 3);
        let b = t.reads(cache()).expect("reads");
        assert!(damaged(&b.get(first + 5).expect_err("B finds it")));
        assert!(damaged(&a.node(0..2048).expect_err("A's node")));
        assert!(matches!(a.get(first + 5), Err(StoreError::Damaged(_))), "A's get on its kept chunk");
        drop(w);
    }
}
