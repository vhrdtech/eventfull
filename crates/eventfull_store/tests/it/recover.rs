//! Recovery of a run whose writer stopped: every item a reader takes of it is sealed, and the run closes after a `Recovered` fact.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use eventfull_store::{
    CloseAs, EventItem, LiveClock, LiveLog, ReadMode, RunDir, RunOptions, RunReader, RunRefused, RunWriter, Store, StoreError,
    StoreOptions, StoreRoots,
};
use eventfull_time::Tick;

use crate::live::{options, track_id, writer};

const LATENCY: Duration = Duration::from_millis(50);

/// Options of a writer whose live log runs on a clock the test moves, a piece cut every `cut` chunks.
fn logged_options(clock: &Arc<AtomicU64>, cut: u64) -> RunOptions {
    let mut o = options(8, 0);
    o.cut.chunks = exact_units::Count::new(cut);
    o.live_log = Some(LiveLog { latency: LATENCY, clock: LiveClock::Manual(Arc::clone(clock)) });
    o
}

/// Write `n` items to track 1, each logged before the next, and stop without a finish; the items written.
fn stopped(root: &Path, seed: u64, n: i64, o: RunOptions, clock: &AtomicU64) -> (RunDir, Vec<EventItem>) {
    let mut w = writer(root, seed, o);
    for i in 0..n {
        w.push(1, Tick(i * 3), Tick(i * 3), 0, &[i as u8; 5]).expect("push");
        clock.fetch_add(u64::try_from(LATENCY.as_nanos()).expect("short"), Ordering::Release);
        w.tick().expect("tick");
    }
    let want = w.live().snapshot().tracks[&track_id()].items(None, &crate::live::cache()).expect("items").items;
    let dir = w.dir().expect("a folder").clone();
    drop(w);
    (dir, want)
}

/// The sealed items of track 1; none where a piece cut in its head never described it.
fn sealed(r: &RunReader) -> Vec<EventItem> {
    match r.events.items(track_id(), None) {
        Ok(read) => read.items,
        Err(StoreError::Refused(eventfull_store::Refused::UnknownTrackId { .. })) => Vec::new(),
        Err(e) => panic!("items: {e:?}"),
    }
}

/// Every item a prefix read takes of the run: its chunks, then what the live log holds past them.
fn read_all(dir: &RunDir) -> Vec<EventItem> {
    let r = RunReader::open(dir, ReadMode::Prefix).expect("open");
    let mut items = sealed(&r);
    if let Some((first, open)) = r.events.unsealed(track_id()) {
        open.items(first, None, &mut items);
    }
    items
}

pub(crate) fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("folder");
    for e in std::fs::read_dir(from).expect("list") {
        let e = e.expect("entry");
        let dest = to.join(e.file_name());
        if e.file_type().expect("type").is_dir() {
            copy_dir(&e.path(), &dest);
        } else {
            std::fs::copy(e.path(), &dest).expect("copy");
        }
    }
}

/// The unfinished piece of the events chain.
fn partial(dir: &RunDir) -> std::path::PathBuf {
    let files = eventfull_store::layout::piece_files(&dir.events()).expect("pieces");
    files
        .into_iter()
        .find(|p| p.extension().is_some_and(|e| e == "partial"))
        .expect("an unfinished piece")
}

/// Offsets of the block boundaries of the unaligned piece `bytes`.
fn boundaries(bytes: &[u8]) -> Vec<usize> {
    let mut at = 0;
    let mut out = vec![0];
    while let Some(rest) = bytes.get(at..) {
        let Ok(len) = ww_tape::block_len(rest) else { break };
        if at + len > bytes.len() {
            break;
        }
        at += len;
        out.push(at);
    }
    out
}

fn assert_recovered(dir: &RunDir, want: &[EventItem]) {
    let r = RunReader::open(dir, ReadMode::Prefix).expect("open");
    assert_eq!(r.events.end(), ww_tape::piece::ChainEnd::Closed { reason: ww_tape::CloseReason::Closed });
    assert!(r.events.last_close().recovered, "a recovery closed it");
    assert_eq!(r.events.last_close().abort, None, "a recovery is no abort");
    assert_eq!(r.events.unsealed(track_id()), None, "every logged item is in a chunk");
    assert!(r.events.damage().is_empty(), "{:?}", r.events.damage());
    let report = r.events.report();
    assert!(report.links.iter().all(|l| *l == ww_tape::piece::ChainLink::Linked), "{report:?}");
    assert_eq!(sealed(&r), want);
}

#[test]
fn a_stopped_run_recovers_with_every_item_it_logged() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let o = logged_options(&clock, 3);
    let (dir, want) = stopped(root.path(), 41, 60, o.clone(), &clock);
    assert_eq!(read_all(&dir), want, "the log holds every item");
    let done = RunWriter::recover(root.path(), dir.id(), &o).expect("recover");
    assert_eq!(done.close, ww_tape::CloseReason::Closed);
    assert_recovered(&dir, &want);
    assert!(
        matches!(
            RunWriter::recover(root.path(), dir.id(), &o),
            Err(StoreError::Refused(eventfull_store::Refused::Closed))
        ),
        "a recovered run has nothing left to recover"
    );
}

#[test]
fn a_run_killed_at_every_block_boundary_recovers_what_a_reader_took() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let o = logged_options(&clock, 0);
    let (dir, want) = stopped(root.path(), 42, 40, o.clone(), &clock);
    let bytes = std::fs::read(partial(&dir)).expect("piece");
    let ends = boundaries(&bytes);
    assert!(ends.len() > 10, "a piece of many blocks");
    let mut whole = 0;
    for &end in &ends {
        // cut at the boundary, and inside the next block as a torn write leaves it
        for cut in [end, end + 7] {
            if cut > bytes.len() {
                continue;
            }
            let scratch = tempfile::tempdir().expect("scratch");
            let copy = RunDir::new(scratch.path(), dir.id());
            copy_dir(dir.path(), copy.path());
            std::fs::write(partial(&copy), &bytes[..cut]).expect("cut");
            let before = read_all(&copy);
            let described = RunReader::open(&copy, ReadMode::Prefix).expect("open").events.described().run.is_some();
            let recovered = RunWriter::recover(scratch.path(), dir.id(), &o);
            if !described {
                // cut inside the first describe set: no run record to finish the run with, and nothing to lose
                assert_eq!(before, [] as [eventfull_store::EventItem; 0]);
                assert!(matches!(recovered, Err(StoreError::Runs(RunRefused::Unreadable { .. }))), "{recovered:?}");
                continue;
            }
            recovered.unwrap_or_else(|e| panic!("recover at {cut}: {e:?}"));
            assert_recovered(&copy, &before);
            if before == want {
                whole += 1;
            }
        }
    }
    assert!(whole >= 1, "the uncut piece recovers every item written");
}

#[test]
fn a_run_being_written_is_not_recovered() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 43, options(8, 0));
    w.push(1, Tick(1), Tick(1), 0, b"x").expect("push");
    let id = w.id();
    assert!(matches!(
        RunWriter::recover(root.path(), id, &options(8, 0)),
        Err(StoreError::Runs(RunRefused::Writing { run })) if run == id
    ));
    w.close(CloseAs::Closed).expect("close");
}

#[test]
fn damage_with_data_after_it_is_not_dropped() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let o = logged_options(&clock, 0);
    let (dir, _) = stopped(root.path(), 44, 40, o.clone(), &clock);
    let path = partial(&dir);
    let mut bytes = std::fs::read(&path).expect("piece");
    let ends = boundaries(&bytes);
    let mid = ends[ends.len() / 2] + 20;
    bytes[mid] ^= 0xff;
    std::fs::write(&path, &bytes).expect("damaged");
    assert!(matches!(
        RunWriter::recover(root.path(), dir.id(), &o),
        Err(StoreError::Runs(RunRefused::WouldDrop { .. }))
    ));
    assert_eq!(std::fs::read(&path).expect("piece"), bytes, "nothing is cut off");
}

#[test]
fn a_run_with_a_series_chain_of_its_own_recovers_every_chain() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let mut o = logged_options(&clock, 2);
    o.chunk_bytes = 4096;
    let mut w = writer(root.path(), 45, o.clone());
    let volts = crate::series::voltage();
    w.add_series_track(
        &volts,
        Tick(crate::series::V_START),
        eventfull_store::default_codec(ww_tape::ElementDesc::of(ww_tape::Element::I32)),
    )
    .expect("series");
    let values = crate::series::wave_i32(20_000, 3);
    for (i, part) in values.chunks(1000).enumerate() {
        w.push_samples(10, part).expect("samples");
        w.push(1, Tick((i as u64).cast_signed() * 7), Tick((i as u64).cast_signed() * 7), 0, b"ev")
            .expect("push");
        clock.fetch_add(u64::try_from(LATENCY.as_nanos()).expect("short"), Ordering::Release);
        w.tick().expect("tick");
    }
    let want = w.live().snapshot().tracks[&track_id()].items(None, &crate::live::cache()).expect("items").items;
    let dir = w.dir().expect("a folder").clone();
    drop(w);
    let volts_id = eventfull_store::describe::track_def_id(&volts);
    let before = RunReader::open(&dir, ReadMode::Prefix).expect("open").series[&volts_id]
        .samples::<i32>(volts_id, None)
        .expect("samples")
        .runs;
    assert!(!before.is_empty(), "sealed samples before the stop");
    let done = RunWriter::recover(root.path(), dir.id(), &o).expect("recover");
    assert_eq!(done.series.len(), 1, "the series chain ended too");
    assert_recovered(&dir, &want);
    let r = RunReader::open(&dir, ReadMode::Prefix).expect("open");
    let v = &r.series[&volts_id];
    assert_eq!(v.end(), ww_tape::piece::ChainEnd::Closed { reason: ww_tape::CloseReason::Closed });
    assert!(v.last_close().recovered, "a recovery closed it");
    let after = v.samples::<i32>(volts_id, None).expect("samples");
    assert_eq!((after.runs, after.stopped), (before, None), "the sealed samples stay");
}

#[test]
fn a_store_recovers_a_run_another_session_left_and_journals_it() {
    let root = tempfile::tempdir().expect("scratch");
    let roots = eventfull_store::StoreRoots { runs: root.path().join("runs"), user: root.path().join("user") };
    let session = |n| eventfull_store::StoreOptions {
        session: Some(n),
        ..eventfull_store::StoreOptions::deterministic()
    };
    let first = eventfull_store::Store::open(roots.clone(), session(1)).expect("open");
    let mut w = crate::common::W::new(first.begin_run(&crate::common::run_record(46), options(8, 0)).expect("begin"));
    w.add_clock(&crate::common::clock(crate::common::HOST, "host")).expect("clock");
    let def = crate::common::track(1, 1, "rx", "a", eventfull_core::EventsDef { ends: eventfull_core::Ends::Instants, flags: true });
    w.add_events_track(&def).expect("track");
    for i in 0..20 {
        w.push(1, Tick(i), Tick(i), 0, b"x").expect("push");
    }
    let id = w.id();
    assert!(
        matches!(first.recover(id, &options(8, 0)), Err(StoreError::Runs(RunRefused::Writing { .. }))),
        "the store writing it refuses"
    );
    // the writer stops without a finish, its store with it
    drop(w);
    drop(first);
    let second = eventfull_store::Store::open(roots.clone(), session(2)).expect("open");
    let done = second.recover(id, &options(8, 0)).expect("recover");
    assert_eq!(done.close, ww_tape::CloseReason::Closed);
    assert!(second.snapshot().expect("snapshot").closed.contains(&id));
    let journal = second.journal().expect("journal");
    let finished = journal.sessions[&2]
        .iter()
        .any(|e| e.kind == eventfull_store::journal::JournalKindOwned::Finished { run: id, complete: false });
    assert!(finished, "{journal:?}");
    assert_eq!(sealed(&second.read_run(id).expect("read")), first_sixteen(), "the sealed chunks stay");
}

/// The items of the two chunks of 8 a writer of 20 items with chunks of 8 sealed.
fn first_sixteen() -> Vec<EventItem> {
    (0..16)
        .map(|i| EventItem {
            ordinal: i as u64,
            start: i,
            end: i,
            flags: 0,
            payload: b"x".to_vec(),
            suspect: false,
        })
        .collect()
}

#[test]
fn a_stopped_backfill_run_recovers_its_items_in_any_order() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let o = logged_options(&clock, 2);
    let mut w = writer(root.path(), 43, o.clone());
    let mut late = Vec::new();
    for i in 0..120i64 {
        // every third item far back: the backfill run's chunks overlap, and its open items start before them
        let s = if i % 3 == 2 { 1000 - i * 7 } else { 1000 + i * 10 };
        w.push(1, Tick(s), Tick(s), 0, &[i as u8; 3]).expect("push");
        clock.fetch_add(u64::try_from(LATENCY.as_nanos()).expect("short"), Ordering::Release);
        w.tick().expect("tick");
    }
    let main = w.id();
    let snapshot = w.live().snapshot();
    let b = snapshot.backfill.as_ref().expect("a backfill run");
    late.extend(b.tracks[&track_id()].items(None, &crate::live::cache()).expect("items").items);
    let backfill = b.run;
    drop(w);
    for id in [main, backfill] {
        let done = RunWriter::recover(root.path(), id, &o).expect("recover");
        assert_eq!(done.close, ww_tape::CloseReason::Closed);
    }
    let r = RunReader::open(&RunDir::new(root.path(), backfill), ReadMode::Prefix).expect("open");
    assert!(r.events.damage().is_empty(), "{:?}", r.events.damage());
    assert_eq!(r.events.unsealed(track_id()), None, "every logged item is in a chunk");
    let got = sealed(&r);
    assert!(got.len() >= 30, "late items: {}", got.len());
    assert_eq!(got, late, "every late item, in order of start");
}

#[test]
fn a_recovered_run_puts_its_state_tracks_item_in_its_new_piece() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let o = logged_options(&clock, 2);
    let mut w = writer(root.path(), 44, o.clone());
    let state = ww_tape::TrackDefOwned {
        repeat: ww_tape::TrackRepeat::STATE,
        ..crate::common::track(2, 1, "mode", "m", eventfull_core::EventsDef::INSTANTS)
    };
    w.add_events_track(&state).expect("state track");
    let mut newest = None;
    for i in 0..60i64 {
        w.push(1, Tick(i * 3), Tick(i * 3), 0, &[i as u8]).expect("push");
        if i % 7 == 0 {
            w.push(2, Tick(i * 3), Tick(i * 3), 0, &[i as u8, 7]).expect("put");
            newest = Some((i * 3, vec![i as u8, 7]));
        }
        clock.fetch_add(u64::try_from(LATENCY.as_nanos()).expect("short"), Ordering::Release);
        w.tick().expect("tick");
    }
    let dir = w.dir().expect("a folder").clone();
    drop(w);
    let done = RunWriter::recover(root.path(), dir.id(), &o).expect("recover");
    let id = eventfull_store::describe::track_def_id(&state);
    let r = RunReader::open(&dir, ReadMode::Prefix).expect("open");
    assert_eq!(
        r.events.state_at(id, Tick(i64::MAX)).and_then(crate::common::whole).map(|i| (i.start, i.payload)),
        newest
    );
    // the piece the recovery wrote the open items to reads the state alone
    let last = std::fs::read(done.events.last().expect("a piece").path.as_ref().expect("a file")).expect("read");
    let alone = eventfull_store::ChainReader::from_bytes(vec![last], ReadMode::Prefix).expect("a piece");
    assert_eq!(
        alone.state_at(id, Tick(i64::MAX)).and_then(crate::common::whole).map(|i| (i.start, i.payload)),
        newest
    );
}

#[test]
fn a_recovered_run_keeps_a_track_that_holds_no_data() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let o = logged_options(&clock, 2);
    let mut w = writer(root.path(), 45, o.clone());
    let empty = crate::common::track(2, 1, "idle", "i", eventfull_core::EventsDef::INSTANTS);
    w.add_events_track(&empty).expect("track");
    for i in 0..40i64 {
        w.push(1, Tick(i * 3), Tick(i * 3), 0, &[i as u8]).expect("push");
        clock.fetch_add(u64::try_from(LATENCY.as_nanos()).expect("short"), Ordering::Release);
        w.tick().expect("tick");
    }
    let dir = w.dir().expect("a folder").clone();
    drop(w);
    RunWriter::recover(root.path(), dir.id(), &o).expect("recover");
    let r = RunReader::open(&dir, ReadMode::Prefix).expect("open");
    let id = eventfull_store::describe::track_def_id(&empty);
    assert!(r.manifest[&eventfull_core::ChainRef::Events].contains(&id), "{:?}", r.manifest);
    assert_eq!(r.events.items(id, None).expect("present and empty").items, []);
}

/// The lock files under `dir`: the run's writer lock, and ww_tape's `NAME.lock` beside each piece being written.
fn lock_files(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).expect("list") {
        let path = e.expect("entry").path();
        if path.is_dir() {
            out.extend(lock_files(&path));
        } else if path.extension().is_some_and(|e| e == "lock") {
            out.push(path);
        }
    }
    out.sort();
    out
}

/// The lock file ww_tape's writer holds beside the unfinished piece `partial`: named after its final name.
fn piece_lock(partial: &Path) -> std::path::PathBuf {
    crate::common::lock_name(&partial.with_extension(""))
}

/// A piece being written has its lock file beside it, which no listing of the run takes for a piece; a closed run
/// leaves only the run's, held by no one.
#[test]
fn a_pieces_lock_file_is_no_piece_and_a_closed_run_leaves_only_its_own() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 47, options(8, 0));
    w.push(1, Tick(1), Tick(1), 0, b"x").expect("push");
    let dir = w.dir().expect("a folder").clone();
    let partial = partial(&dir);
    let writer_lock = dir.path().join(eventfull_store::recover::WRITER_LOCK);
    assert_eq!(lock_files(dir.path()), [piece_lock(&partial), writer_lock.clone()], "the run's and the piece's");
    assert_eq!(eventfull_store::layout::piece_files(&dir.events()).expect("pieces"), [partial]);
    w.close(CloseAs::Closed).expect("close");
    // the run's lock file stays, held by no one: removed while locked, two writers could lock two files of its name
    assert_eq!(lock_files(dir.path()), [writer_lock]);
}

/// What a crash leaves: the run's writer lock and the unfinished piece's lock file, held by no process. A reader
/// passes them, a recovery takes them as they are and leaves none, and a deleted run's folder goes whole.
#[test]
fn a_crashed_writers_lock_files_go_with_the_recovery_and_the_run() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let o = logged_options(&clock, 0);
    let (dir, want) = stopped(root.path(), 48, 20, o.clone(), &clock);
    let lock = piece_lock(&partial(&dir));
    std::fs::write(&lock, b"").expect("left by a crash");
    std::fs::write(dir.path().join(eventfull_store::recover::WRITER_LOCK), b"").expect("left by a crash");
    assert_eq!(read_all(&dir), want, "a reader passes the lock files");
    RunWriter::recover(root.path(), dir.id(), &o).expect("recover");
    assert_recovered(&dir, &want);
    let writer_lock = dir.path().join(eventfull_store::recover::WRITER_LOCK);
    assert_eq!(lock_files(dir.path()), [writer_lock], "a recovery leaves the run's lock file, held by no one");
    std::fs::write(&lock, b"").expect("left by a crash");
    let store =
        Store::open(StoreRoots::one(root.path()), StoreOptions { session: Some(1), ..StoreOptions::deterministic() }).expect("open");
    store.delete(dir.id()).expect("delete");
    store.gc().expect("gc");
    assert!(!dir.path().exists(), "the run's folder is gone with its lock file");
}

/// A child forked while a writer lives and not exec'd holds copies of the writer's descriptors, and with them the
/// run's writer lock (a `flock`, the open file description's): a recovery after the writer is dropped is refused
/// while the child lives, and takes the run once it is gone. eventfull never forks without an exec, and std opens
/// files with `O_CLOEXEC`, so a child an application spawns lets it go at its exec. While the writer lives, refused
/// recoveries leave its lock held.
#[cfg(unix)]
#[test]
fn a_child_forked_without_exec_holds_the_writer_lock_until_it_exits() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 46, options(8, 0));
    w.push(1, Tick(1), Tick(1), 0, b"x").expect("push");
    let dir = w.dir().expect("a folder").clone();
    for _ in 0..2 {
        let refused = RunWriter::recover(root.path(), dir.id(), &options(8, 0));
        assert!(matches!(refused, Err(StoreError::Runs(RunRefused::Writing { .. }))), "{refused:?}");
    }
    let child = eventfull_testfork::HeldChild::fork();
    drop(w);
    let refused = RunWriter::recover(root.path(), dir.id(), &options(8, 0));
    assert!(
        matches!(refused, Err(StoreError::Runs(RunRefused::Writing { .. }))),
        "the child holds it: {refused:?}"
    );
    drop(child);
    RunWriter::recover(root.path(), dir.id(), &options(8, 0)).expect("taken once the child is gone");
}

/// A stopped writer's last chunk lost to a salvaging read, its live log after it: the log still holds the chunk's
/// items, so the count is whole and says nothing lost.
#[test]
fn a_lost_last_chunk_before_the_live_log_costs_no_item() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let (dir, want) = stopped(root.path(), 7, 100, logged_options(&clock, 1000), &clock);
    let r = RunReader::open(&dir, ReadMode::Prefix).expect("open");
    let last = *r.events.chunks(track_id()).last().expect("chunks");
    let (first, _) = r.events.unsealed(track_id()).expect("the live log holds items past the chunks");
    assert_eq!(first, last.first_item + last.count, "the log follows the last chunk");
    let files = eventfull_store::layout::piece_files(&dir.events()).expect("pieces");
    let piece = files.last().expect("a piece");
    let mut bytes = std::fs::read(piece).expect("the piece");
    bytes[(last.offset + 12) as usize] ^= 0x5a;
    std::fs::write(piece, &bytes).expect("hurt");
    let r = RunReader::open(&dir, ReadMode::Salvage).expect("open");
    assert_eq!(
        r.events.chunks(track_id()).last().map(|c| c.first_item + c.count),
        Some(last.first_item),
        "the chunk lost"
    );
    let reads = r.events.event_reads(track_id()).expect("reads");
    let all = eventfull_time::TickSpan::new(Tick(0), Tick((want.len() as u64).cast_signed() * 3)).expect("a span");
    let c = reads.count(all).expect("count");
    assert_eq!((c.items, c.lost, c.lost_at_ends.len(), c.tail_damage.len()), (want.len() as u64, 0, 0, 0), "{c:?}");
}
