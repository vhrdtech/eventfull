//! Recovery of a run whose writer stopped: the project's next open seals every item a reader takes of it, and the
//! run ends with `Recovered` and `Closed` entries.

use crate::common;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use eventfull_store::{
    CloseAs, EventItem, LiveClock, LiveLog, ProjectFile, ProjectOptions, ReadMode, RunOptions, RunReader, Store, StoreError, StoreOptions,
};
use eventfull_time::Tick;

use crate::common::RunAt;
use crate::live::{options, track_id, writer};

const LATENCY: Duration = Duration::from_millis(50);

/// Options of a writer whose live log runs on a clock the test moves, a piece cut every `cut` chunks.
fn logged_options(clock: &Arc<AtomicU64>, cut: u64) -> RunOptions {
    let mut o = options(8, 0);
    o.cut.chunks = exact_units::Count::new(cut);
    o.live_log = Some(LiveLog { latency: LATENCY, clock: LiveClock::Manual(Arc::clone(clock)) });
    o
}

/// Move the live log's clock past its latency and let the writer write the log.
fn log(w: &mut common::W, clock: &AtomicU64) {
    clock.fetch_add(u64::try_from(LATENCY.as_nanos()).expect("short"), Ordering::Release);
    w.tick().expect("tick");
}

/// Write `n` items to track 1, each logged before the next, and stop without a close; the run and the items written.
fn stopped(root: &Path, seed: u64, n: i64, o: RunOptions, clock: &AtomicU64) -> (RunAt, Vec<EventItem>) {
    let mut w = writer(root, seed, o);
    for i in 0..n {
        w.push(1, Tick(i * 3), Tick(i * 3), 0, &[i as u8; 5]).expect("push");
        log(&mut w, clock);
    }
    let want = w.live().snapshot().tracks[&track_id()].items(None, &crate::live::cache()).expect("items").items;
    let at = RunAt::new(root, w.id());
    drop(w);
    (at, want)
}

/// The project under `root` opened, which recovers the runs it holds unclosed, and closed.
fn reopen(root: &Path) {
    ProjectFile::open(&common::project_path(root), ProjectOptions::deterministic())
        .expect("open and recover")
        .close()
        .expect("close");
}

/// The sealed items of track 1; none where the file holds no chunk of it.
fn sealed(r: &RunReader) -> Vec<EventItem> {
    match r.events.items(track_id(), None) {
        Ok(read) => read.items,
        Err(StoreError::Refused(eventfull_store::Refused::UnknownTrackId { .. })) => Vec::new(),
        Err(e) => panic!("items: {e:?}"),
    }
}

/// Every item a prefix read takes of the run: its chunks, then what the live log holds past them.
fn read_all(at: &RunAt) -> Vec<EventItem> {
    let Ok(r) = at.open(ReadMode::Prefix) else {
        return Vec::new();
    };
    let mut items = sealed(&r);
    if let Some((first, open)) = r.events.unsealed(track_id()) {
        open.items(first, None, &mut items);
    }
    items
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

/// The run at `at` ended by a recovery, every item it logged in chunks: `want`.
fn assert_recovered(at: &RunAt, want: &[EventItem]) {
    let state = common::run_state(&at.root, at.id);
    assert!(state.recovered, "a recovery closed it: {state:?}");
    assert!(state.last_closed.is_some_and(|c| c > state.began), "{state:?}");
    assert_eq!(state.abort, None, "a recovery is no abort");
    let r = at.open(ReadMode::Prefix).expect("open");
    assert_eq!(r.events.unsealed(track_id()), None, "every logged item is in a chunk");
    assert!(r.events.damage().is_empty(), "{:?}", r.events.damage());
    assert_eq!(sealed(&r), want);
}

#[test]
fn a_stopped_run_recovers_with_every_item_it_logged() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let (at, want) = stopped(root.path(), 41, 60, logged_options(&clock, 3), &clock);
    assert_eq!(read_all(&at), want, "the log holds every item");
    reopen(root.path());
    assert_recovered(&at, &want);
    let before = std::fs::read(at.project()).expect("the file");
    reopen(root.path());
    assert_eq!(
        std::fs::read(at.project()).expect("the file"),
        before,
        "a recovered run has nothing left to recover"
    );
}

#[test]
fn a_run_killed_at_every_block_boundary_recovers_what_a_reader_took() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let (at, want) = stopped(root.path(), 42, 40, logged_options(&clock, 0), &clock);
    let bytes = std::fs::read(at.project()).expect("the file");
    let ends = boundaries(&bytes);
    assert!(ends.len() > 10, "a file of many blocks");
    let mut whole = 0;
    let mut opened = false;
    for &end in &ends {
        // cut at the boundary, and inside the next block as a torn write leaves it
        for cut in [end, end + 7] {
            if cut > bytes.len() {
                continue;
            }
            let scratch = tempfile::tempdir().expect("scratch");
            let copy = RunAt::new(scratch.path(), at.id);
            std::fs::write(copy.project(), &bytes[..cut]).expect("cut");
            let before = read_all(&copy);
            let p = match ProjectFile::open(&copy.project(), ProjectOptions::deterministic()) {
                Ok(p) => p,
                Err(e) => {
                    // cut inside the project's first blocks: no project to open, and no item to lose
                    assert!(!opened, "at {cut}: a longer file opened: {e:?}");
                    assert_eq!(before, [] as [EventItem; 0], "at {cut}");
                    continue;
                }
            };
            opened = true;
            let began = p.state().runs.contains_key(&at.id);
            p.close().unwrap_or_else(|e| panic!("close at {cut}: {e:?}"));
            if !began {
                assert_eq!(before, [] as [EventItem; 0], "at {cut}");
                continue;
            }
            let state = common::run_state(scratch.path(), at.id);
            assert!(state.recovered && state.last_closed.is_some(), "at {cut}: {state:?}");
            assert_eq!(read_all(&copy), before, "at {cut}: the items a reader took");
            if before == want {
                whole += 1;
            }
        }
    }
    assert!(whole >= 1, "the uncut file recovers every item written");
}

#[test]
fn a_project_being_written_is_not_opened_again() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 43, options(8, 0));
    w.push(1, Tick(1), Tick(1), 0, b"x").expect("push");
    let id = w.id();
    let second = ProjectFile::open(&common::project_path(root.path()), ProjectOptions::deterministic());
    assert!(second.is_err(), "the writer holds the file");
    w.close(CloseAs::Closed).expect("close");
    assert!(!common::run_state(root.path(), id).recovered, "a closed run is not recovered");
}

#[test]
fn damage_with_data_after_it_is_not_dropped() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let (at, _) = stopped(root.path(), 44, 40, logged_options(&clock, 0), &clock);
    let path = at.project();
    let mut bytes = std::fs::read(&path).expect("the file");
    let ends = boundaries(&bytes);
    let mid = ends[ends.len() / 2] + 20;
    bytes[mid] ^= 0xff;
    std::fs::write(&path, &bytes).expect("damaged");
    let opened = ProjectFile::open(&path, ProjectOptions::deterministic());
    assert!(opened.is_err(), "an open that would cut good blocks off is refused");
    drop(opened);
    assert_eq!(std::fs::read(&path).expect("the file"), bytes, "nothing is cut off");
}

#[test]
fn a_run_with_a_series_chain_of_its_own_recovers_every_chain() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let mut o = logged_options(&clock, 2);
    o.chunk_bytes = 4096;
    let mut w = writer(root.path(), 45, o);
    w.chain = eventfull_store::SeriesChain::Own;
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
        let s = (i as u64).cast_signed() * 7;
        w.push(1, Tick(s), Tick(s), 0, b"ev").expect("push");
        log(&mut w, &clock);
    }
    let want = w.live().snapshot().tracks[&track_id()].items(None, &crate::live::cache()).expect("items").items;
    let at = RunAt::new(root.path(), w.id());
    drop(w);
    let volts_id = eventfull_store::describe::track_def_id(&volts);
    let stream = |mode| common::open_stream(root.path(), at.id, volts_id, mode).expect("the stream file");
    let before = stream(ReadMode::Prefix).samples::<i32>(volts_id, None).expect("samples").runs;
    assert!(!before.is_empty(), "sealed samples before the stop");
    reopen(root.path());
    assert_recovered(&at, &want);
    let v = stream(ReadMode::Prefix);
    assert_eq!(v.end(), ww_tape::piece::ChainEnd::Closed { reason: ww_tape::CloseReason::Closed });
    let after = v.samples::<i32>(volts_id, None).expect("samples");
    assert_eq!((after.runs, after.stopped), (before, None), "the sealed samples stay");
}

#[test]
fn a_store_recovers_a_run_another_session_left() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let first = Store::open(&path, StoreOptions::deterministic()).expect("open");
    let mut w = common::W::new(first.begin_run(&common::run_record(46), options(8, 0)).expect("begin"));
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let def = common::track(1, 1, "rx", "a", eventfull_core::EventsDef { ends: eventfull_core::Ends::Instants, flags: true });
    w.add_events_track(&def).expect("track");
    for i in 0..20 {
        w.push(1, Tick(i), Tick(i), 0, b"x").expect("push");
    }
    let id = w.id();
    // the writer stops without a close, its store with it
    drop(w);
    drop(first);
    let second = Store::open(&path, StoreOptions::deterministic()).expect("open");
    assert!(second.snapshot().expect("snapshot").closed.contains(&id));
    assert!(second.project().state().runs[&id].recovered);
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
    let mut w = writer(root.path(), 43, logged_options(&clock, 2));
    for i in 0..120i64 {
        // every third item far back: the backfill run's chunks overlap, and its open items start before them
        let s = if i % 3 == 2 { 1000 - i * 7 } else { 1000 + i * 10 };
        w.push(1, Tick(s), Tick(s), 0, &[i as u8; 3]).expect("push");
        log(&mut w, &clock);
    }
    let main = w.id();
    let snapshot = w.live().snapshot();
    let b = snapshot.backfill.as_ref().expect("a backfill run");
    let late = b.tracks[&track_id()].items(None, &crate::live::cache()).expect("items").items;
    let backfill = b.run;
    drop(w);
    reopen(root.path());
    for id in [main, backfill] {
        let state = common::run_state(root.path(), id);
        assert!(state.recovered && state.last_closed.is_some(), "{state:?}");
    }
    let r = RunAt::new(root.path(), backfill).open(ReadMode::Prefix).expect("open");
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
    let mut w = writer(root.path(), 44, logged_options(&clock, 2));
    let state = ww_tape::TrackDefOwned {
        repeat: ww_tape::TrackRepeat::STATE,
        ..common::track(2, 1, "mode", "m", eventfull_core::EventsDef::INSTANTS)
    };
    w.add_events_track(&state).expect("state track");
    let mut newest = None;
    for i in 0..60i64 {
        w.push(1, Tick(i * 3), Tick(i * 3), 0, &[i as u8]).expect("push");
        if i % 7 == 0 {
            w.push(2, Tick(i * 3), Tick(i * 3), 0, &[i as u8, 7]).expect("put");
            newest = Some((i * 3, vec![i as u8, 7]));
        }
        log(&mut w, &clock);
    }
    let at = RunAt::new(root.path(), w.id());
    drop(w);
    let pieces = common::project_pieces(root.path()).len();
    reopen(root.path());
    let id = eventfull_store::describe::track_def_id(&state);
    let r = at.open(ReadMode::Prefix).expect("open");
    assert_eq!(r.events.state_at(id, Tick(i64::MAX)).and_then(common::whole).map(|i| (i.start, i.payload)), newest);
    // the piece the recovery wrote the open items to reads the state alone
    let all = common::project_pieces(root.path());
    assert!(all.len() >= pieces, "{} pieces, {pieces} before", all.len());
    let last = all.last().expect("a piece").clone();
    let alone = common::from_bytes(vec![last], ReadMode::Prefix).expect("a piece");
    assert_eq!(alone.state_at(id, Tick(i64::MAX)).and_then(common::whole).map(|i| (i.start, i.payload)), newest);
}

#[test]
fn a_recovered_run_keeps_a_track_that_holds_no_data() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let mut w = writer(root.path(), 45, logged_options(&clock, 2));
    let empty = common::track(2, 1, "idle", "i", eventfull_core::EventsDef::INSTANTS);
    w.add_events_track(&empty).expect("track");
    for i in 0..40i64 {
        w.push(1, Tick(i * 3), Tick(i * 3), 0, &[i as u8]).expect("push");
        log(&mut w, &clock);
    }
    let at = RunAt::new(root.path(), w.id());
    drop(w);
    reopen(root.path());
    let r = at.open(ReadMode::Prefix).expect("open");
    let id = eventfull_store::describe::track_def_id(&empty);
    assert!(r.manifest[&eventfull_core::ChainRef::Shared].contains(&id), "{:?}", r.manifest);
    assert_eq!(r.events.items(id, None).expect("present and empty").items, []);
}

/// The lock files under `dir`.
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

/// The project file is locked by the kernel on its open file (ww_tape_fs): no lock file beside it, while it is
/// written, after a crash or after its close.
#[test]
fn a_project_has_no_lock_file() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let mut w = writer(root.path(), 47, logged_options(&clock, 0));
    w.push(1, Tick(1), Tick(1), 0, b"x").expect("push");
    assert_eq!(lock_files(root.path()), [] as [std::path::PathBuf; 0], "while written");
    drop(w);
    assert_eq!(lock_files(root.path()), [] as [std::path::PathBuf; 0], "after a crash");
    reopen(root.path());
    assert_eq!(lock_files(root.path()), [] as [std::path::PathBuf; 0], "after a recovery");
}

/// A child forked while a writer lives and not exec'd holds no lock of the project file (ww_tape_fs gives it back in
/// the child): an open right after the writer is dropped recovers the run while the child lives.
#[cfg(unix)]
#[test]
fn a_child_forked_without_exec_holds_no_project_lock() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 46, options(8, 0));
    w.push(1, Tick(1), Tick(1), 0, b"x").expect("push");
    let id = w.id();
    let child = eventfull_testfork::HeldChild::fork();
    drop(w);
    reopen(root.path());
    drop(child);
    assert!(common::run_state(root.path(), id).recovered, "taken while the child lives");
}

/// A stopped writer's last chunk lost to a salvaging read, its live log after it: the log still holds the chunk's
/// items, so the count is whole and says nothing lost.
#[test]
fn a_lost_last_chunk_before_the_live_log_costs_no_item() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let (at, want) = stopped(root.path(), 7, 100, logged_options(&clock, 1000), &clock);
    let r = at.open(ReadMode::Prefix).expect("open");
    let last = *r.events.chunks(track_id()).last().expect("chunks");
    let (first, _) = r.events.unsealed(track_id()).expect("the live log holds items past the chunks");
    assert_eq!(first, last.first_item + last.count, "the log follows the last chunk");
    drop(r);
    let path = at.project();
    let mut bytes = std::fs::read(&path).expect("the file");
    bytes[(last.offset + 12) as usize] ^= 0x5a;
    std::fs::write(&path, &bytes).expect("hurt");
    let r = at.open(ReadMode::Salvage).expect("open");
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

#[test]
fn a_stream_file_that_does_not_read_is_a_hole_of_its_run_not_a_failed_open() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let mut o = logged_options(&clock, 2);
    o.chunk_bytes = 4096;
    let mut w = writer(root.path(), 45, o);
    w.chain = eventfull_store::SeriesChain::Own;
    let volts = crate::series::voltage();
    let codec = eventfull_store::default_codec(ww_tape::ElementDesc::of(ww_tape::Element::I32));
    w.add_series_track(&volts, Tick(crate::series::V_START), codec).expect("series");
    let values = crate::series::wave_i32(2_000, 3);
    let mut want = Vec::new();
    for (i, part) in values.chunks(1000).enumerate() {
        w.push_samples(10, part).expect("samples");
        let s = (i as u64).cast_signed() * 7;
        w.push(1, Tick(s), Tick(s), 0, b"ev").expect("push");
        log(&mut w, &clock);
    }
    want.extend(w.live().snapshot().tracks[&track_id()].items(None, &crate::live::cache()).expect("items").items);
    let at = RunAt::new(root.path(), w.id());
    drop(w);
    let files = common::project_path(root.path()).with_extension("files");
    for e in std::fs::read_dir(&files).expect("files dir") {
        let f = std::fs::OpenOptions::new().write(true).open(e.expect("entry").path()).expect("open");
        f.set_len(10).expect("truncate");
    }

    let p = ProjectFile::open(&common::project_path(root.path()), ProjectOptions::deterministic()).expect("the open goes on");
    let holes: Vec<_> = p.holes().iter().map(|h| h.run).collect();
    assert_eq!(holes, [at.id], "the stream file is the run's hole: {:?}", p.holes());
    p.close().expect("close");
    assert_recovered(&at, &want);
    let p = ProjectFile::open(&common::project_path(root.path()), ProjectOptions::deterministic()).expect("opened again");
    assert!(p.holes().is_empty(), "nothing left to recover: {:?}", p.holes());
    p.close().expect("close");
}

#[test]
fn a_crash_in_a_reopened_session_recovers_every_logged_item() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let (at, first) = stopped(root.path(), 7, 20, logged_options(&clock, 2), &clock);
    reopen(root.path());
    assert_recovered(&at, &first);
    let w = common::InProject::reopen(root.path(), at.id, logged_options(&clock, 2)).expect("reopen");
    {
        let number = w.track_number(track_id()).expect("track");
        let mut h = w.events(number).expect("handle");
        for i in 20..40i64 {
            h.push(Tick(i * 3), Tick(i * 3), 0, &[i as u8; 5]).expect("push");
            clock.fetch_add(u64::try_from(LATENCY.as_nanos()).expect("short"), Ordering::Release);
        }
    }
    w.tick().expect("tick");
    let want = w.live().snapshot().tracks[&track_id()].items(None, &crate::live::cache()).expect("items").items;
    drop(w);
    reopen(root.path());
    let state = common::run_state(root.path(), at.id);
    assert!(state.is_closed(), "the crashed session is closed by the recovery: {state:?}");
    let r = at.open(ReadMode::Prefix).expect("open");
    assert_eq!(r.events.unsealed(track_id()), None, "every logged item is in a chunk");
    assert_eq!(sealed(&r), want, "both sessions' items");
}
