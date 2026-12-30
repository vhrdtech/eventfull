//! Items a closed run holds in its live log alone, and an opening from the newest piece (CORE-248): it leaves the older
//! pieces' logs unread only for the runs whose items are known to be in chunks.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use eventfull_core::{CallOwned, RunId, RunOnly, TrackId};
use eventfull_store::check::{Verdict, check};
use eventfull_store::{
    CloseAs, EventItem, Follow, Gathered, LiveClock, LiveLog, ProjectFile, ProjectOptions, ReadTimes, RunOptions, Store, StoreOptions,
    count_read_times,
};
use eventfull_time::Tick;

use crate::common::{self, W};
use crate::gather::{Counted, always, never, unread};
use crate::live::{options, track_id};

pub const LATENCY: Duration = Duration::from_millis(50);
/// Items in chunks of 16, the rest logged.
const ITEMS: i64 = 40;

/// A run of [ITEMS] items, the last 8 of them in its log alone, still written.
fn logged_run(project: &ProjectFile, seed: u64) -> W<eventfull_store::RunWriter> {
    let clock = Arc::new(AtomicU64::new(0));
    let mut w = begin_logged(project, seed, &clock, 16);
    push(&mut w, &clock, 0..ITEMS);
    w
}

/// A run with one track, logged on `clock`, its chunks of `chunk` items.
pub fn begin_logged(project: &ProjectFile, seed: u64, clock: &Arc<AtomicU64>, chunk: u32) -> W<eventfull_store::RunWriter> {
    begin_logged_in(project, seed, clock, (chunk, 0))
}

/// [begin_logged], items up to `window` ticks late put in order.
pub fn begin_logged_in(
    project: &ProjectFile,
    seed: u64,
    clock: &Arc<AtomicU64>,
    (chunk, window): (u32, u32),
) -> W<eventfull_store::RunWriter> {
    let mut w = W::begin_in(project, &common::run_record(seed), logged_options(clock, (chunk, window))).expect("begun");
    common::add_clocks(&mut w);
    let kind = eventfull_core::EventsDef { ends: eventfull_core::Ends::Instants, flags: true };
    w.add_events_track(&common::track(1, 1, "rx", "a", kind)).expect("a track");
    w
}

/// Options of a run logged on `clock`, its chunks of `chunk` items, those up to `window` ticks late put in order.
pub fn logged_options(clock: &Arc<AtomicU64>, (chunk, window): (u32, u32)) -> RunOptions {
    let live_log = LiveLog { latency: LATENCY, clock: LiveClock::Manual(Arc::clone(clock)) };
    RunOptions { live_log: Some(live_log), ..options(chunk, window) }
}

/// [logged_run], closed.
pub fn logged_run_closed(project: &ProjectFile, seed: u64) -> RunId {
    let w = logged_run(project, seed);
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    run
}

fn push(w: &mut W<eventfull_store::RunWriter>, clock: &AtomicU64, items: std::ops::Range<i64>) {
    for i in items {
        w.push(1, Tick(i), Tick(i), 0, &[i as u8]).expect("an item");
        clock.fetch_add(u64::try_from(LATENCY.as_nanos()).expect("short"), Ordering::Release);
        w.tick().expect("logged");
    }
}

/// A project of two runs whose items are in chunks and, between them, one closed with items in its log alone, as a refused
/// recovery leaves it; gathered never. Its file, and the run with the items left over.
fn left_over(root: &Path) -> (PathBuf, RunId) {
    let project = common::project_with(root, never());
    logged_run(&project, 1).close(CloseAs::Closed).expect("closed");
    let w = logged_run(&project, 2);
    let run = w.id();
    project.call(CallOwned::Closed(RunOnly { run })).expect("closed by its entry alone");
    logged_run(&project, 3).close(CloseAs::Closed).expect("closed");
    project.flush().expect("flushed");
    let copy = unread(&common::project_path(root), "left.wwt");
    // closed, so that the items stay as the entry left them in the copy
    ProjectFile::open(&copy, never()).expect("opened").close().expect("closed");
    drop(w);
    (copy, run)
}

/// The items of the logged track of run `run` in the project at `path`: of its chunks, then of its log.
pub fn items(path: &Path, run: RunId) -> Vec<EventItem> {
    let r = eventfull_store::RunReader::open(path, run, eventfull_store::ReadMode::Prefix).expect("the run opens");
    assert_eq!((r.events.damage(), r.events.log().damaged()), (vec![], &[][..]));
    let track: TrackId = track_id();
    let mut items = r.events.items(track, None).expect("items").items;
    if let Some((first, open)) = r.events.unsealed(track) {
        open.items(first, None, &mut items);
    }
    items
}

/// As [items], with every step after the gather: each item once, under the number it had.
fn assert_whole(path: &Path, run: RunId, want: &[EventItem], why: &str) {
    assert_eq!(items(path, run), want, "{why}");
    let checked = check(path, &StoreOptions::deterministic()).expect("checked");
    assert_eq!(checked.verdict(), Verdict::Whole, "{why}: {checked:?}");
    assert_eq!(checked.lost_items, [], "{why}");
}

fn opened(path: &Path, project: ProjectOptions) -> Store {
    Store::open(path, StoreOptions { project, ..StoreOptions::deterministic() }).expect("a store")
}

#[test]
fn items_a_closed_run_has_in_its_log_alone_outlast_a_gather() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, run) = left_over(root.path());
    let want = items(&path, run);
    assert_eq!(i64::try_from(want.len()), Ok(ITEMS), "eight of them in the log");

    for n in 1..=2 {
        let project = ProjectFile::open(&path, always()).expect("opened");
        logged_run(&project, 10 + n).close(CloseAs::Closed).expect("closed");
        let closed = project.close_told().expect("closed");
        assert!(matches!(closed.gathered, Some(Ok(Gathered::Done))), "{closed:?}");
        assert_whole(&unread(&path, &format!("gathered-{n}.wwt")), run, &want, &format!("gather {n}"));
    }

    let copied = root.path().join("copied.wwt");
    opened(&path, never()).transfer(&copied).expect("copied");
    assert_whole(&copied, run, &want, "a copy");

    let store = opened(&path, never());
    let hidden = *store.snapshot().expect("a snapshot").closed.iter().find(|r| **r != run).expect("another run");
    store.delete_run(hidden).expect("hidden");
    assert_eq!(store.compact().expect("compacted").runs, [hidden]);
    store.close().expect("closed");
    assert_whole(&unread(&path, "compacted.wwt"), run, &want, "a compact");
}

/// An opening from the newest piece leaves the index pages of an older piece's log unread, as it does the log (CORE-254).
#[test]
fn the_index_of_an_older_log_is_left_unread() {
    /// Each a block of the log and an entry of the index, whose pages take over 1 MB
    const LOGGED: i64 = 60_000;
    let root = tempfile::tempdir().expect("scratch");
    let project = common::project_with(root.path(), never());
    let clock = Arc::new(AtomicU64::new(0));
    let mut w = begin_logged(&project, 1, &clock, 4096);
    push(&mut w, &clock, 0..LOGGED);
    w.close(CloseAs::Closed).expect("closed");
    project.close().expect("closed");
    let path = common::project_path(root.path());
    assert_eq!(ProjectFile::gather_at(&path, always()).expect("gathered"), Gathered::Done);
    let files = Arc::new(Counted::default());
    let options = StoreOptions { files: files.clone(), ..StoreOptions::deterministic() };
    let store = Store::open_read(&unread(&path, "gathered.wwt"), options, Follow::OnRefresh).expect("a store");
    assert!(store.follow_damage().is_empty(), "{:?}", store.follow_damage());
    let blocks = files.blocks();
    assert!(blocks.len() <= 4, "{} blocks of 256 KiB: {blocks:?}", blocks.len());
}

/// A cut by hand proves nothing of the runs' logs, nor does a file gathered before the proof was written.
#[test]
fn items_a_closed_run_has_in_its_log_alone_outlast_a_cut() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, run) = left_over(root.path());
    let want = items(&path, run);
    let project = ProjectFile::open(&path, never()).expect("opened");
    project.cut().expect("cut");
    project.close().expect("closed");
    assert_whole(&unread(&path, "cut.wwt"), run, &want, "a cut");
}

/// A project of whose logs a block does not read is not gathered, as the block may have held a definition: an opening goes
/// on to tell the damage.
#[test]
fn a_project_with_a_damaged_log_is_not_gathered() {
    let root = tempfile::tempdir().expect("scratch");
    let project = common::project_with(root.path(), never());
    let w = logged_run(&project, 1);
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    project.close().expect("closed");
    let path = common::project_path(root.path());
    let mut bytes = std::fs::read(&path).expect("the file");
    let log = log_blocks(&bytes);
    assert!(log.len() > 10, "{log:?}");
    bytes[log[log.len() / 2] + 60] ^= 0x10;
    let bad = root.path().join("bad.wwt");
    std::fs::write(&bad, bytes).expect("written");
    let damage = |path: &Path| {
        let r = eventfull_store::RunReader::open(path, run, eventfull_store::ReadMode::Prefix).expect("the run opens");
        format!("{:?} {:?}", r.events.damage(), r.events.log().damaged())
    };
    let before = damage(&bad);
    assert_ne!(before, damage(&path), "the damage is told");
    let told = check(&bad, &StoreOptions::deterministic()).expect("checked").verdict();
    let gathered = ProjectFile::gather_at(&bad, always()).expect("asked");
    assert_eq!(gathered, Gathered::NothingToDo);
    assert_eq!(damage(&unread(&bad, "after.wwt")), before);
    assert_eq!(check(&bad, &StoreOptions::deterministic()).expect("checked").verdict(), told);
}

/// Items of a run that logs more than a reader keeps of a log, 131,072.
pub const LONG: i64 = 140_000;

/// Push `items` to `w`, each at the start `at` gives, every one logged: no chunk of 4,096 fills within the latency.
pub fn push_long(w: &mut W<eventfull_store::RunWriter>, clock: &AtomicU64, items: std::ops::Range<i64>, at: impl Fn(i64) -> i64) {
    for i in items {
        w.push(1, Tick(at(i)), Tick(at(i)), 0, &i.to_le_bytes()).expect("an item");
        clock.fetch_add(1_000_000, Ordering::Release);
        if i % 64 == 0 {
            w.tick().expect("logged");
        }
    }
    clock.fetch_add(u64::try_from(LATENCY.as_nanos()).expect("short"), Ordering::Release);
    w.tick().expect("logged");
}

/// A run still written that logged more items than a reader keeps of a log, most of them in chunks since; how many.
fn long_logged_run(project: &ProjectFile) -> (W<eventfull_store::RunWriter>, i64) {
    let clock = Arc::new(AtomicU64::new(0));
    let mut w = begin_logged(project, 3, &clock, 4096);
    push_long(&mut w, &clock, 0..LONG, |i| i);
    (w, LONG)
}

/// Where the blocks of records of live logs start in the project file `bytes`.
pub fn log_blocks(bytes: &[u8]) -> Vec<usize> {
    let t = ww_tape::TapeReader::open(bytes).expect("a tape");
    let start = t.pieces()[0].start;
    let entries = t.entries(0).expect("an index");
    let records = entries
        .iter()
        .filter(|e| e.kind == ww_tape::BlockKind::Records && e.track_id != ww_tape::index::STATE_TRACK_ID);
    records.map(|e| usize::try_from(start + e.offset).expect("small")).collect()
}

/// A run with items left over, opened again after a gather and written on, keeps them: a follower and an opening show each
/// once.
#[test]
fn a_run_with_items_left_over_goes_on_after_a_gather() {
    let root = tempfile::tempdir().expect("scratch");
    for left in [true, false] {
        let (path, run) = left_over(root.path());
        let run = if left {
            run
        } else {
            let store = opened(&path, never());
            let closed = store.snapshot().expect("a snapshot").closed.clone();
            *closed.iter().find(|r| **r != run).expect("another run")
        };
        let project = ProjectFile::open(&path, always()).expect("opened");
        logged_run(&project, 20).close(CloseAs::Closed).expect("closed");
        project.close().expect("closed");
        let before = items(&path, run);

        let follower = Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh).expect("a store");
        let project = ProjectFile::open(&path, never()).expect("opened");
        let clock = Arc::new(AtomicU64::new(0));
        let live_log = LiveLog { latency: LATENCY, clock: LiveClock::Manual(Arc::clone(&clock)) };
        let reopened = RunOptions { live_log: Some(live_log), ..options(16, 0) };
        let mut w = eventfull_store::RunWriter::reopen_in(&project, run, reopened).expect("reopened");
        let number = w.track_number(track_id()).expect("its track");
        let mut t = w.events(number).expect("its writer");
        for i in ITEMS..ITEMS + 5 {
            t.push(Tick(i), Tick(i), 0, &[i as u8]).expect("an item");
            clock.fetch_add(u64::try_from(LATENCY.as_nanos()).expect("short"), Ordering::Release);
            w.tick().expect("logged");
        }
        project.flush().expect("flushed");
        follower.refresh().expect("refreshed");
        let whole = whole_items(&path, run);
        assert_eq!(items(&unread(&path, "going.wwt"), run), whole, "left over: {left}, an opening while it is written");
        assert_eq!(whole.len(), before.len() + 5, "left over: {left}");
        assert_eq!(whole[..before.len()], before, "left over: {left}, under the numbers they had");
        drop(t);
        w.close(CloseAs::Closed).expect("closed");
        project.close().expect("closed");
        follower.refresh().expect("refreshed");
        assert!(follower.snapshot().expect("a snapshot").closed.contains(&run));
        assert_whole(&unread(&path, "closed.wwt"), run, &whole_items(&path, run), "closed again");
        std::fs::remove_file(&path).expect("removed");
        std::fs::remove_file(common::project_path(root.path())).expect("removed");
    }
}

/// [items] by a reader that takes every block of the file, no index of the newest piece.
fn whole_items(path: &Path, run: RunId) -> Vec<EventItem> {
    let bytes = eventfull_store::PieceBytes::from(vec![std::fs::read(path).expect("the file")]);
    let r = eventfull_store::ChainReader::open_as(bytes, eventfull_store::ReadMode::Prefix, eventfull_store::TrackOwner::Of(run.to_tape()))
        .expect("the run opens");
    let mut items = r.items(track_id(), None).expect("items").items;
    if let Some((first, open)) = r.unsealed(track_id()) {
        open.items(first, None, &mut items);
    }
    items
}

/// Bytes an opening reads of a file at once.
const PAGE: usize = 64 << 10;

/// The pages of the project file `bytes` that hold what runs put.
fn pages_of_puts(bytes: &[u8]) -> std::collections::BTreeSet<usize> {
    let t = ww_tape::TapeReader::open(bytes).expect("a tape");
    let start = t.pieces()[0].start;
    let puts = t.entries(0).expect("an index").into_iter().filter(|e| e.kind == ww_tape::BlockKind::KeyedPuts);
    let pages = puts.map(|e| (start + e.offset) as usize).map(|at| at / PAGE);
    pages.collect()
}

/// Runs whose logs are told to hold nothing are opened without a block of them: the bytes read don't grow with the logs, nor
/// with a log longer than a reader keeps of one.
#[test]
fn an_opening_reads_no_log_of_runs_closed_whole() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let project = common::project_with(root.path(), never());
    for seed in 0..3 {
        logged_run(&project, seed).close(CloseAs::Closed).expect("closed");
        crate::gather::long_run(&project, 100 + seed, 300_000);
    }
    let (w, count) = long_logged_run(&project);
    let long = w.id();
    w.close(CloseAs::Closed).expect("closed");
    project.close().expect("closed");
    let bytes = std::fs::read(&path).expect("the file");
    let logs = log_blocks(&bytes);
    let logs_read = |name: &str| {
        let files = Arc::new(Counted::default());
        let options = StoreOptions { files: files.clone(), ..StoreOptions::deterministic() };
        let store = Store::open_read(&unread(&path, name), options, Follow::OnRefresh).expect("a store");
        for run in &store.snapshot().expect("a snapshot").closed {
            store.read_run(*run).expect("the run opens");
        }
        logs.iter().copied().filter(|at| files.has_read(*at as u64)).collect::<Vec<_>>()
    };
    assert_eq!(logs_read("before.wwt"), logs, "every block of a log is read before the gather");
    assert_eq!(ProjectFile::gather_at(&path, always()).expect("gathered"), Gathered::Done);
    // an open reads the head of the file at once with what lies after it
    let read = logs_read("after.wwt");
    // and what a run puts at its close in the same read as the end of its log
    let puts = pages_of_puts(&bytes);
    assert!(
        read.iter().all(|at| *at < PAGE || puts.contains(&(at / PAGE))),
        "{} of {} blocks: {read:?}",
        read.len(),
        logs.len()
    );
    let read = items(&path, long);
    assert!(read.iter().map(|i| i.start).eq(0..count), "{} items", read.len());
}

/// Bytes of one item of [big_run], and its chunks' bytes in all: far more than an opening and a gather read beside them.
const BIG_ITEM: usize = 48 << 10;
const BIG_CHUNKS: u64 = BIG_ITEMS as u64 * BIG_ITEM as u64;
const BIG_ITEMS: i64 = 192;

/// Bytes of item `i`, which no codec makes shorter.
fn noise(i: i64) -> Vec<u8> {
    let mut x = i.unsigned_abs() + 1;
    let next = || {
        x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (x >> 56) as u8
    };
    std::iter::repeat_with(next).take(BIG_ITEM).collect()
}

/// A run of [BIG_ITEMS] in chunks of 16 over three pieces, still written, and its clock. Few of them are logged too, as a
/// gather reads every log.
fn big_run(project: &ProjectFile, seed: u64) -> (W<eventfull_store::RunWriter>, Arc<AtomicU64>) {
    let clock = Arc::new(AtomicU64::new(0));
    let mut w = begin_logged(project, seed, &clock, 16);
    for i in 0..BIG_ITEMS {
        w.push(1, Tick(i), Tick(i), 0, &noise(i)).expect("an item");
        if i < 4 {
            clock.fetch_add(u64::try_from(LATENCY.as_nanos()).expect("short"), Ordering::Release);
            w.tick().expect("logged");
        }
        if i == 24 || i == 56 {
            project.cut().expect("cut");
        }
    }
    (w, clock)
}

/// The bytes read by the close of the project at `path` with a gather, after `write` wrote to it.
fn read_by_a_gather(path: &Path, write: impl FnOnce(&ProjectFile)) -> u64 {
    let project = ProjectFile::open(path, always()).expect("opened");
    write(&project);
    let before = ReadTimes::now();
    let counting = count_read_times(LiveClock::System).expect("counting");
    let closed = project.close_told().expect("closed");
    drop(counting);
    assert!(matches!(closed.gathered, Some(Ok(Gathered::Done))), "{closed:?}");
    ReadTimes::now().since(&before).read_bytes
}

/// A gather compares the log of a run with its chunks only where a build may have lost items of it (CORE-249): it reads no
/// chunk of a run closed by its writer, and those of a recovered run once, until that is opened again.
#[test]
fn a_gather_reads_the_chunks_of_a_run_taken_back_alone_and_once() {
    let root = tempfile::tempdir().expect("scratch");
    let project = common::project_with(root.path(), never());
    let (w, clock) = big_run(&project, 1);
    let run = w.id();
    project.flush().expect("flushed");
    let recovered = unread(&common::project_path(root.path()), "recovered.wwt");
    w.close(CloseAs::Closed).expect("closed");
    project.close().expect("closed");
    let closed = unread(&common::project_path(root.path()), "closed.wwt");
    ProjectFile::open(&recovered, never()).expect("recovered").close().expect("closed");

    let small = |seed| move |project: &ProjectFile| _ = logged_run_closed(project, seed);
    let few = BIG_CHUNKS / 3;
    for seed in [2, 3] {
        let read = read_by_a_gather(&closed, small(seed));
        assert!(read < few, "{read} bytes, closed by its writer");
    }
    let read = read_by_a_gather(&recovered, small(2));
    assert!(read > BIG_CHUNKS, "{read} bytes, recovered");
    let read = read_by_a_gather(&recovered, |project| {
        small(3)(project);
        project.cut().expect("cut");
        small(4)(project);
    });
    assert!(read < few, "{read} bytes, told by the gather before");
    let read = read_by_a_gather(&recovered, |project| {
        let mut w = eventfull_store::RunWriter::reopen_in(project, run, logged_options(&clock, (16, 0))).expect("opened again");
        w.close(CloseAs::Closed).expect("closed");
    });
    assert!(read > BIG_CHUNKS, "{read} bytes, opened again");
    for path in [&closed, &recovered] {
        assert_eq!(i64::try_from(items(path, run).len()), Ok(BIG_ITEMS));
    }
}
