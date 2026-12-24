//! Chunk verdicts as the fourth review round probed them (CORE-79): unread counts, tables kept for the process's
//! life by run root, readers on a folder alone, a root made again, verify as a check now. Each test is one probe.

use eventfull_core::RunId;
use eventfull_store::{
    ChunkChecks, CloseAs, EventCount, EventSummary, ReadMode, RunReader, Store, StoreError, StoreOptions, StoreWriter, Verdict,
};
use eventfull_time::{Tick, TickSpan};

use super::common::{self, HOST};
use super::live::{options, track_id};

fn store(root: &std::path::Path, _session: u64) -> Store {
    Store::open(&common::project_path(root), StoreOptions::deterministic()).expect("open")
}

/// 5000 items written through `store` in chunks of 256, finished; the run's id.
fn write(store: &Store, seed: u64) -> RunId {
    write_step(store, seed, 10)
}

/// A project under `root` with run [write] of `seed` in it, closed and opened again: its pieces closed and indexed.
fn written(root: &std::path::Path, seed: u64) -> (Store, RunId) {
    let s = store(root, 1);
    let id = write(&s, seed);
    s.close().expect("close");
    (store(root, 2), id)
}

/// [write] with items `step` ticks apart.
fn write_step(store: &Store, seed: u64, step: i64) -> RunId {
    let mut w = common::W::<StoreWriter>::new(store.begin_run(&common::run_record(seed), options(256, 0)).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let def = common::track(1, 1, "rx", "a", eventfull_core::EventsDef { ends: eventfull_core::Ends::Instants, flags: true });
    w.add_events_track(&def).expect("track");
    for i in 0..5000i64 {
        w.push(1, Tick(i * step), Tick(i * step), (i % 3) as u32, b"x").expect("push");
    }
    w.close(CloseAs::Closed).expect("close").id
}

/// The project file of `to` replaced from outside by that of `from`, as a restore or rsync does it: copied beside
/// its target and renamed over it, so the new file is another file than the one replaced.
fn replace_project(from: &Store, to: &Store) {
    let aside = to.path().expect("a project file").with_extension("tmp");
    std::fs::copy(from.path().expect("a project file"), &aside).expect("copy");
    std::fs::rename(&aside, to.path().expect("a project file")).expect("rename");
}

/// Where run `id` of `store` is.
fn at(store: &Store, id: RunId) -> common::RunAt {
    common::RunAt::new(store.path().expect("a project file").parent().expect("a root"), id)
}

/// Where chunk `c` of reader `r` ends in the file.
fn chunk_end(_r: &RunReader, c: &eventfull_store::ChunkRef) -> usize {
    usize::try_from(c.offset + u64::from(c.len)).expect("small")
}

/// A byte of chunk `k` of the run's events file flipped: the piece, its good bytes, the chunk's first item.
fn flip(store: &Store, id: RunId, k: usize) -> (std::path::PathBuf, Vec<u8>, u64) {
    let r = store.read_run(id).expect("read");
    let c = r.events.chunks(track_id()).expect("the chain reads")[k];
    let piece = store.path().expect("a project file").to_path_buf();
    let whole = std::fs::read(&piece).expect("piece");
    let mut bad = whole.clone();
    bad[chunk_end(&r, &c) - 8] ^= 0x20;
    std::fs::write(&piece, &bad).expect("write");
    (piece, whole, c.first_item)
}

/// What a node answered: its unread count, or damage.
fn unread(r: Result<Option<EventSummary>, StoreError>) -> Result<u32, ()> {
    match r {
        Ok(s) => Ok(s.expect("items").unread),
        Err(StoreError::Damaged(_)) => Err(()),
        Err(e) => panic!("{e:?}"),
    }
}

fn node(r: &RunReader, checks: ChunkChecks) -> Result<u32, ()> {
    unread(r.events.event_reads(track_id()).expect("reads").with_checks(checks).node(0..2048))
}

fn get(r: &RunReader, ordinal: u64) -> Result<bool, ()> {
    match r.events.event_reads(track_id()).expect("reads").get(ordinal) {
        Ok(i) => Ok(i.is_some()),
        Err(StoreError::Damaged(_)) => Err(()),
        Err(e) => panic!("{e:?}"),
    }
}

fn all() -> TickSpan {
    TickSpan::new(Tick(-1), Tick(1_000_000)).expect("span")
}

/// Probe 1: a chunk this process wrote, flipped on disk after the finish. An overview counts it unread like every
/// chunk no read checked, a strict node finds it, and the overview gives the damage from then on: complete with 8
/// chunks unread, damaged, damaged. The count says the same.
#[test]
fn a_written_chunk_is_unread_until_checked() {
    let root = tempfile::tempdir().expect("scratch");
    let (s, id) = written(root.path(), 1);
    let (_, _, first) = flip(&s, id, 3);
    let r = s.read_run(id).expect("read");
    let count = r.events.event_reads(track_id()).expect("reads").count(all()).expect("not found yet");
    assert_eq!(
        count,
        EventCount { items: 5000, unread: 20, ..EventCount::default() },
        "every chunk written here is unread"
    );
    assert_eq!(node(&r, ChunkChecks::Overview), Ok(8));
    assert_eq!(node(&r, ChunkChecks::Strict), Err(()));
    assert_eq!(node(&r, ChunkChecks::Overview), Err(()));
    assert_eq!(get(&r, first + 5), Err(()));
}

/// Probe 1, the verify way: a verify finds the written chunk, and every read after it says so.
#[test]
fn a_verify_finds_a_written_chunk_bad() {
    let root = tempfile::tempdir().expect("scratch");
    let (s, id) = written(root.path(), 1);
    let (_, _, first) = flip(&s, id, 3);
    let r = s.read_run(id).expect("read");
    let v = r.events.event_reads(track_id()).expect("reads").verify(0..2048).expect("verify");
    assert_eq!((v.checked, v.damaged.len()), (8, 1));
    assert_eq!(node(&r, ChunkChecks::Overview), Err(()));
    assert_eq!(get(&r, first + 5), Err(()));
}

/// Probe 1, lifetimes: the unread count of a store opened after another of the root was dropped is the same whether
/// a reader of the first lives on or not.
#[test]
fn the_unread_count_does_not_depend_on_who_lives() {
    let mut counts = Vec::new();
    for keep in [false, true] {
        let root = tempfile::tempdir().expect("scratch");
        let (a, id) = written(root.path(), 2);
        flip(&a, id, 3);
        let held = keep.then(|| a.read_run(id).expect("read"));
        drop(a);
        let b = store(root.path(), 2);
        counts.push(node(&b.read_run(id).expect("read"), ChunkChecks::Overview));
        drop(held);
    }
    assert_eq!(counts, [Ok(8), Ok(8)]);
}

/// Probe 2: a failed verdict outlives every store of the root and the last reader: a store opened again in this
/// process knows it before any read.
#[test]
fn a_failed_verdict_outlives_the_stores() {
    let root = tempfile::tempdir().expect("scratch");
    let (s, id) = written(root.path(), 5);
    let (_, _, first) = flip(&s, id, 3);
    assert_eq!(get(&s.read_run(id).expect("read"), first + 5), Err(()));
    drop(s);
    let s = store(root.path(), 2);
    let verdicts: Vec<_> = s.verdicts().run(id).into_iter().filter(|v| v.first_item == first).map(|v| v.verdict).collect();
    assert_eq!(verdicts, [Verdict::Failed]);
    assert_eq!(get(&s.read_run(id).expect("read"), first + 5), Err(()));
}

/// Probe 3: what a store found, a reader opened on the file alone, a store opened through a symlink and a later
/// store of the root all answer; a salvaging reader alone keeps its own.
#[test]
fn readers_of_one_root_share_its_verdicts() {
    let root = tempfile::tempdir().expect("scratch");
    let (a, id) = written(root.path(), 3);
    let (_, _, first) = flip(&a, id, 3);
    assert_eq!(get(&a.read_run(id).expect("read"), first + 5), Err(()));
    let dir = at(&a, id);
    drop(a);
    let b = store(root.path(), 2);
    assert_eq!(node(&b.read_run(id).expect("read"), ChunkChecks::Overview), Err(()));
    drop(b);
    let link = tempfile::tempdir().expect("scratch");
    let lpath = link.path().join("l");
    std::os::unix::fs::symlink(root.path(), &lpath).expect("symlink");
    let c = store(&lpath, 3);
    assert_eq!(node(&c.read_run(id).expect("read"), ChunkChecks::Overview), Err(()), "a symlink to the root");
    let alone = dir.open(ReadMode::Prefix).expect("open");
    assert_eq!(node(&alone, ChunkChecks::Overview), Err(()), "a reader on the file alone");
    let salvage = dir.open(ReadMode::Salvage).expect("open");
    assert_eq!(node(&salvage, ChunkChecks::Overview), Ok(8), "a salvaging reader keeps a table of its own");
}

/// Probe 4: a root removed and made again while its table is held, the same run written there again: the new
/// bytes are read as they are, not by the old run's verdicts.
#[test]
fn a_run_written_again_starts_without_verdicts() {
    let base = tempfile::tempdir().expect("scratch");
    let root = base.path().join("root");
    std::fs::create_dir(&root).expect("mk");
    let (s, id) = written(&root, 6);
    let (_, _, first) = flip(&s, id, 3);
    assert_eq!(get(&s.read_run(id).expect("read"), first + 5), Err(()));
    let held = std::sync::Arc::clone(s.verdicts());
    drop(s);
    std::fs::remove_dir_all(&root).expect("rm");
    std::fs::create_dir(&root).expect("mk");
    let s = store(&root, 1);
    assert_eq!(write(&s, 6), id, "the same run, written again");
    assert_eq!(get(&s.read_run(id).expect("read"), first + 5), Ok(true));
    drop(held);
}

/// Probe 5: a store reopened in this process keeps what a verify found: no chunk unread after it.
#[test]
fn a_verify_outlives_its_store() {
    let root = tempfile::tempdir().expect("scratch");
    let (s, id) = written(root.path(), 4);
    drop(s);
    let s = store(root.path(), 2);
    let r = s.read_run(id).expect("read");
    assert_eq!(node(&r, ChunkChecks::Overview), Ok(8));
    assert_eq!(r.events.event_reads(track_id()).expect("reads").verify(0..u64::MAX).expect("verify").checked, 20);
    drop((r, s));
    let s = store(root.path(), 3);
    assert_eq!(node(&s.read_run(id).expect("read"), ChunkChecks::Overview), Ok(0));
}

/// Prefix and salvaging readers of a chain given as bytes keep their own tables: each says the same whichever
/// read first.
#[test]
fn prefix_and_salvage_readers_answer_alike_in_either_order() {
    let (bytes, id, hit) = super::damage::hurt_chain();
    let ask = |m: ReadMode| {
        let r = common::from_bytes(vec![bytes.clone()], m).expect("open");
        let reads = r.event_reads(id).expect("reads");
        let wide = unread(reads.node(0..2048));
        #[expect(clippy::map_err_ignore, reason = "the test compares whether the read failed, not why")]
        let got = reads.get(hit + 5).map(|i| i.map(|i| i.suspect)).map_err(|_| ());
        (wide, got, unread(reads.node(0..2048)), unread(reads.node(0..512)))
    };
    let prefix = ask(ReadMode::Prefix);
    let salvage = ask(ReadMode::Salvage);
    assert_eq!(prefix, (Ok(8), Err(()), Err(()), Ok(0)), "0..512, inside a leaf node: its chunks read");
    assert_eq!(salvage.1, Ok(Some(true)), "a salvaging read takes the chunk, suspect");
    assert_eq!((ask(ReadMode::Salvage), ask(ReadMode::Prefix)), (salvage, prefix));
}

/// Review point 7: bytes that go bad after a first good read are found by a verify, and every shape says so from
/// then on; a strict node, which reads only unverified chunks, would not have.
#[test]
fn a_verify_finds_bytes_gone_bad_after_a_good_read() {
    let root = tempfile::tempdir().expect("scratch");
    let (s, id) = written(root.path(), 8);
    let r = s.read_run(id).expect("read");
    let first = r.events.chunks(track_id()).unwrap()[3].first_item;
    assert_eq!(get(&r, first + 5), Ok(true), "a good read: chunk 3 intact");
    flip(&s, id, 3);
    assert_eq!(node(&r, ChunkChecks::Strict).map(|_| ()), Ok(()), "strict reads only unverified chunks");
    let v = r.events.event_reads(track_id()).expect("reads").verify(0..u64::MAX).expect("verify");
    assert_eq!((v.checked, v.damaged.len()), (20, 1), "{v:?}");
    let reads = r.events.event_reads(track_id()).expect("reads");
    assert!(matches!(reads.get(first + 5), Err(StoreError::Damaged(_))));
    assert!(matches!(reads.node(0..5000), Err(StoreError::Damaged(_))));
    assert!(matches!(reads.count(all()), Err(StoreError::Damaged(_))));
    assert!(reads.iter_items(0..5000).any(|i| matches!(i, Err(StoreError::Damaged(_)))));
    let window = 1_000;
    assert!(reads.segments(all(), window).and_then(|s| s.collect::<Result<Vec<_>, _>>()).is_err());
    assert!(r.events.items(track_id(), None).expect("items").stopped.is_some());
    let verdicts: Vec<_> = s.verdicts().run(id).into_iter().filter(|v| v.first_item == first).map(|v| v.verdict).collect();
    assert_eq!(verdicts, [Verdict::Failed], "intact, then failed: a forward move");
}

/// Review point 7, a snapshot: a verify reads the file, not the good copy the cache keeps.
#[test]
fn a_verify_reads_the_backing_not_the_cache() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = super::live::writer(root.path(), 31, options(256, 0));
    let live = w.live();
    for i in 0..5000i64 {
        w.push(1, Tick(i * 10), Tick(i * 10), (i % 3) as u32, b"x").expect("push");
    }
    let snap = live.snapshot();
    let t = &snap.tracks[&track_id()];
    let cache = super::live::cache();
    let reads = t.reads(cache.clone()).expect("reads");
    let c = t.sealed.iter().nth(3).expect("chunk 3").clone();
    assert!(reads.get(c.first_item + 5).expect("a good read").is_some());
    assert!(cache.bytes() > 0, "the cache keeps a good copy");
    super::damage::agreement::hurt_file(&c, 8);
    let v = reads.verify(c.first_item..c.first_item + 1).expect("verify");
    assert_eq!(v.damaged.len(), 1, "{v:?}");
    assert!(matches!(t.reads(cache).expect("reads").get(c.first_item + 5), Err(StoreError::Damaged(_))));
    drop(w);
}

/// Round 5, N1: a run found damaged, then its files replaced from outside by a good copy of the same run (a
/// restore from a backup). The store that found the damage, a reader on the folder alone and a new store read the
/// new files as they are; a reader opened before keeps the verdicts of the files it read. Fails with verdicts tied
/// to the run id alone, or with the store reading the old files it kept open.
#[test]
fn a_run_restored_from_a_good_copy_is_read_anew() {
    let (root, other) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
    let (s, id) = written(root.path(), 7);
    let (_, _, first) = flip(&s, id, 3);
    let before = s.read_run(id).expect("read");
    assert_eq!(get(&before, first + 5), Err(()));
    let o = store(other.path(), 2);
    assert_eq!(write(&o, 7), id, "the same run, written elsewhere");
    replace_project(&o, &s);
    assert_eq!(get(&s.read_run(id).expect("read"), first + 5), Ok(true), "the store that found the damage");
    let dir = at(&s, id);
    assert_eq!(get(&dir.open(ReadMode::Prefix).expect("open"), first + 5), Ok(true), "a reader alone");
    assert_eq!(get(&store(root.path(), 3).read_run(id).expect("read"), first + 5), Ok(true), "a new store");
    assert_eq!(get(&before, first + 5), Err(()), "a reader of the old files keeps their verdicts");
    let found: Vec<_> = s.verdicts().run(id).into_iter().filter(|v| v.first_item == first).map(|v| v.verdict).collect();
    assert_eq!(found, [Verdict::Intact], "the table says what the files there are");
}

/// Round 5, N2: a run's files replaced from outside by another recording with the same id, after a read judged
/// the old one's chunks. The store, a new store and a reader alone read the new recording, none refused for
/// entries that differ from the old index's.
#[test]
fn a_run_replaced_by_another_recording_is_read_anew() {
    let (root, other) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
    let s = store(root.path(), 1);
    let id = write_step(&s, 8, 10);
    let r = s.read_run(id).expect("read");
    assert_eq!(node(&r, ChunkChecks::Strict), Ok(0));
    let o = store(other.path(), 2);
    assert_eq!(write_step(&o, 8, 7), id, "another recording, the same id");
    replace_project(&o, &s);
    let (again, fresh) = (s.read_run(id).expect("read"), store(root.path(), 3).read_run(id).expect("read"));
    let alone = RunReader::open(s.path().expect("a project file"), id, ReadMode::Prefix).expect("open");
    for (who, r) in [("the store", &*again), ("a new store", &*fresh), ("a reader alone", &alone)] {
        assert_eq!(node(r, ChunkChecks::Strict), Ok(0), "{who}");
        let items = r.events.items(track_id(), None).expect("items");
        assert_eq!((items.items.len(), items.stopped.is_some()), (5000, false), "{who}");
    }
    assert_eq!(node(&r, ChunkChecks::Strict), Ok(0), "the reader of the old recording");
}

/// Round 5: a piece written again in place, same length, with a change time of its own, is another generation of
/// the run's files; one written back byte for byte with its old change time can't be told from the file read, and
/// [eventfull_store::VerdictTable::forget] is how an application says it restored the run.
#[test]
fn a_piece_written_again_in_place_is_read_anew_and_forget_says_so() {
    let root = tempfile::tempdir().expect("scratch");
    let (s, id) = written(root.path(), 9);
    let (piece, whole, first) = flip(&s, id, 3);
    assert_eq!(get(&s.read_run(id).expect("read"), first + 5), Err(()));
    let was = std::fs::metadata(&piece).expect("meta").modified().expect("mtime");
    // change times set by hand: a file system's clock may give two writes in a row the same one
    let set_mtime = |at: std::time::SystemTime| {
        std::fs::File::options().write(true).open(&piece).expect("open").set_modified(at).expect("mtime");
    };
    let put_back = |at: std::time::SystemTime| {
        std::fs::write(&piece, &whole).expect("write");
        set_mtime(at);
    };
    put_back(was);
    assert_eq!(get(&s.read_run(id).expect("read"), first + 5), Err(()), "the same file, as it was when read");
    s.verdicts().forget(id);
    assert_eq!(get(&s.read_run(id).expect("read"), first + 5), Ok(true), "forgotten, read anew");
    flip(&s, id, 3);
    set_mtime(was + std::time::Duration::from_secs(1));
    assert_eq!(get(&s.read_run(id).expect("read"), first + 5), Err(()), "written again, bad");
    put_back(was + std::time::Duration::from_secs(2));
    assert_eq!(get(&s.read_run(id).expect("read"), first + 5), Ok(true), "written again since");
}

/// G1: damage that also cut a finished piece short, then the good piece written back in place (the same inode,
/// longer than the cut one): the store and a reader alone read the good bytes. Fails with a longer finished piece
/// taken as grown whatever its change time.
#[test]
fn a_piece_put_back_in_place_after_a_cut_is_read_anew() {
    let root = tempfile::tempdir().expect("scratch");
    let (s, id) = written(root.path(), 12);
    let r = s.read_run(id).expect("read");
    let c = r.events.chunks(track_id()).unwrap()[3];
    let end = chunk_end(&r, &c);
    drop(r);
    let dir = at(&s, id);
    let piece = s.path().expect("a project file").to_path_buf();
    let whole = std::fs::read(&piece).expect("piece");
    let mut bad = whole.clone();
    bad[end - 8] ^= 0x20;
    bad.truncate(whole.len() - 100);
    std::fs::write(&piece, &bad).expect("write");
    assert_eq!(get(&s.read_run(id).expect("read"), c.first_item + 5), Err(()));
    std::fs::write(&piece, &whole).expect("put back in place");
    assert_eq!(get(&s.read_run(id).expect("read"), c.first_item + 5), Ok(true), "the store");
    assert_eq!(get(&dir.open(ReadMode::Prefix).expect("open"), c.first_item + 5), Ok(true), "a reader alone");
}

/// Review round 8, G1: segments cut finer than a leaf block from the sums the writer kept count the chunks no read
/// checked unread, as node and count count them: the writer's memory is no verdict on the file. A byte of chunk 50
/// flipped on disk, its change time kept: the overview counts it unread, a strict cut finds it. Fails with blocks from
/// kept sums taken as read.
#[test]
fn segments_from_kept_sums_count_unchecked_chunks_unread() {
    let root = tempfile::tempdir().expect("scratch");
    let s = store(root.path(), 1);
    let mut w = common::W::<StoreWriter>::new(s.begin_run(&common::run_record(31), options(1000, 0)).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let def = common::track(1, 1, "rx", "a", eventfull_core::EventsDef { ends: eventfull_core::Ends::Instants, flags: true });
    w.add_events_track(&def).expect("track");
    for i in 0..100_000i64 {
        w.push(1, Tick(i * 10), Tick(i * 10), (i % 7 == 0) as u32, b"x").expect("push");
    }
    let id = w.close(CloseAs::Closed).expect("close").id;
    // the project closed and opened again, its piece indexed: the process keeps the sums
    s.close().expect("close");
    let s = store(root.path(), 2);
    assert!(s.group_sums().chunks >= 100, "sums kept at seal: {:?}", s.group_sums());
    let piece = s.path().expect("a project file").to_path_buf();
    let was = std::fs::metadata(&piece).expect("meta").modified().expect("mtime");
    let (_, _, first) = flip(&s, id, 50);
    std::fs::File::options().write(true).open(&piece).expect("open").set_modified(was).expect("mtime");
    let r = s.read_run(id).expect("read");
    let reads = || r.events.event_reads(track_id()).expect("reads");
    // 400 items a window: blocks of 256 items, from the sums of 128
    let range = TickSpan::new(Tick(400_000), Tick(600_000)).expect("span");
    let chunks = r.events.chunks(track_id()).unwrap();
    let mut over_bad = 0;
    for seg in reads().segments(range, 4_000).expect("segments") {
        let seg = seg.expect("overview");
        let eventfull_store::Segment::Group { first: a, past, unread, .. } = seg else {
            continue;
        };
        // the chunks some read checked, as the segment came: its unread is the others under it
        let checked: Vec<u64> = s.verdicts().run(id).into_iter().map(|v| v.first_item).collect();
        let under = chunks.iter().filter(|c| c.first_item < past && a < c.first_item + c.count);
        let unchecked = under.filter(|c| !checked.contains(&c.first_item)).count();
        assert_eq!(unread as usize, unchecked, "{seg:?}: the chunks under it no read checked");
        if (a..past).contains(&first) {
            assert!(unread > 0, "{seg:?} holds chunk 50");
            over_bad += 1;
        }
    }
    assert!(over_bad > 0, "segments over chunk 50");
    let strict = reads()
        .with_checks(ChunkChecks::Strict)
        .segments(range, 4_000)
        .expect("segments")
        .collect::<Result<Vec<_>, _>>();
    assert!(matches!(strict, Err(StoreError::Damaged(_))), "{strict:?}");
}

/// The block sums kept apart stay under the store's bound, and segments then read the chunks they need.
#[test]
fn the_kept_sums_stay_under_the_store_setting() {
    let root = tempfile::tempdir().expect("scratch");
    let options = StoreOptions { group_sums_bytes_max: 400, ..StoreOptions::deterministic() };
    let s = Store::open(&common::project_path(root.path()), options.clone()).expect("open");
    let id = write(&s, 32);
    s.close().expect("close");
    let s = Store::open(&common::project_path(root.path()), options).expect("open");
    let stats = s.group_sums();
    assert!(stats.bytes <= 400 && stats.bytes_max == 400 && stats.evicted > 0, "{stats:?}");
    let r = s.read_run(id).expect("read");
    let reads = r.events.event_reads(track_id()).expect("reads");
    assert!(reads.segments(all(), 2_560).expect("segments").all(|g| g.is_ok()));
    assert!(reads.parses() > 0, "sums gone: the chunks read");
}

/// A chunk given whole from its directory entry ([eventfull_store::Segment::Entries]) carries the flags of the sums
/// kept of it, as a group from the item tree does: a run read through the store that wrote it, bursts of a chunk each,
/// one item flagged, a window far wider than a burst. Once a read of the times keeps the sums, as a zoom in does, its
/// flags are known, never unread (CORE-151).
#[test]
fn a_whole_chunk_carries_the_flags_of_its_kept_sums() {
    const BURST: i64 = 4096;
    let root = tempfile::tempdir().expect("scratch");
    let s = store(root.path(), 1);
    let mut w = common::W::<StoreWriter>::new(s.begin_run(&common::run_record(41), options(BURST as u32, 0)).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let def = common::track(1, 1, "rx", "a", eventfull_core::EventsDef { ends: eventfull_core::Ends::Instants, flags: true });
    w.add_events_track(&def).expect("track");
    let flagged = 3 * BURST + 5;
    for i in 0..8 * BURST {
        let t = Tick(i / BURST * 400_000_000 + i % BURST * 1_000);
        w.push(1, t, t, u32::from(i == flagged) << 2, &i.to_le_bytes()).expect("push");
    }
    let id = w.close(CloseAs::Closed).expect("close").id;
    let r = s.read_run(id).expect("read");
    let reads = r.events.event_reads(track_id()).expect("reads");
    let all = TickSpan::new(Tick(-1), Tick(4_000_000_000)).expect("span");
    let whole = || -> Vec<(u64, Option<u32>)> {
        let segs = reads.segments(all, 7_000_000).expect("segments");
        segs.map(|s| s.expect("a segment"))
            .filter(|s| matches!(s, eventfull_store::Segment::Entries { .. }))
            .map(|s| (s.ordinals().start, s.flags()))
            .collect()
    };
    assert_eq!(whole().len(), 8, "every chunk whole from its entry: {:?}", whole());
    assert_eq!(reads.iter_times(0..8 * BURST as u64).filter(|t| t.is_err()).count(), 0, "times read");
    let flagged_chunk = 3 * BURST as u64;
    let after = whole();
    assert_eq!(after.len(), 8, "{after:?}");
    for (first, flags) in after {
        assert_eq!(flags, Some(if first == flagged_chunk { 4 } else { 0 }), "the chunk from {first}");
    }
}

/// TL-232: the chunks a read found damaged come from the directory and the verdicts, reading nothing: none before a
/// read finds one, then the chunk with its items and ticks; the items around it still read.
#[test]
fn found_damaged_gives_the_chunks_a_read_found() {
    let root = tempfile::tempdir().expect("scratch");
    let (s, id) = written(root.path(), 1);
    let (_, _, first) = flip(&s, id, 3);
    let r = s.read_run(id).expect("read");
    let reads = r.events.event_reads(track_id()).expect("reads");
    assert_eq!(reads.found_damaged(0..5000, 8).expect("the directory reads"), [], "no read found it yet");
    assert_eq!(get(&r, first + 5), Err(()));
    let found = reads.found_damaged(0..5000, 8).expect("the directory reads");
    let [d] = found[..] else { panic!("one chunk: {found:?}") };
    assert_eq!((d.items.first, d.items.past), (first, first + 256));
    assert_eq!(
        (d.first_tick, d.last_tick),
        (i64::try_from(first).expect("small") * 10, i64::try_from(first + 255).expect("small") * 10)
    );
    assert_eq!(d.damage.ordinals, Some(d.items), "the damage a read gives");
    assert_eq!(reads.found_damaged(0..first, 8).expect("the directory reads"), [], "before it");
    assert_eq!(reads.found_damaged(first + 256..5000, 8).expect("the directory reads"), [], "after it");
    assert_eq!(reads.found_damaged(0..5000, 0).expect("the directory reads"), [], "at most none");
    assert_eq!((get(&r, first - 1), get(&r, first + 256)), (Ok(true), Ok(true)), "its neighbours read");
}
