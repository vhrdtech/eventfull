//! A stop at any moment of a track with a keep rule in a project file (CORE-277). One run is recorded with every operation on its
//! files noted ([OpLog]); the files are then made again as a stop after each of them leaves them, with all that was written and
//! without what was not synced, and opened. Every item up to the end is there or in a hole that an entry names, what is kept
//! stays, and no data is gone that a judge's output was made from and the output is not there.

use std::collections::BTreeSet;
use std::io::BufRead as _;
use std::path::Path;
use std::process::{Command, Stdio};

use eventfull_core::{
    CallOwned, Ends, EventsDef, KeepOnDisk, KeepRule, KeptSpan, KeptStretchOwned, NamedByOwned, NotOnDisk, RunId, TrackId,
};
use eventfull_store::{
    ChainReader, CloseAs, EventsChain, EventsOptions, HoleWhy, KeepHoleWhy, Loses, OpLog, OpenFiles, PieceFiles, ProjectOptions, ReadMode,
    RunOptions, Store, StoreError, StoreOptions, StoreWriter, TrackOwner,
};
use eventfull_time::{Tick, TickSpan};
use exact_units::{Bytes, Nanos};
use ww_tape::TrackDefOwned;
use ww_tape::piece::ChainLink;

use crate::common::{self, W};
use crate::keep_window::{rx_id, window};

/// Items the run has; item `n` starts at tick `10 n`.
const ITEMS: u64 = 240;
/// Each of them that is a multiple of this is an output of the judge.
const EVERY: u64 = 7;
/// Items the rule's window of time spans.
const WINDOW: u64 = 56;
/// Items the stretch kept has.
const KEPT: (u64, u64) = (88, 104);

/// Threads that share the stops of a test.
const WORKERS: usize = 3;

const SPANS: EventsDef = EventsDef { ends: Ends::Spans, flags: false };

fn rx() -> TrackDefOwned {
    common::track(1, 1, "rx", "a", SPANS)
}

/// The judge's output.
fn found() -> TrackDefOwned {
    common::track(2, 1, "found", "a", SPANS)
}

fn found_id() -> TrackId {
    eventfull_store::describe::track_def_id(&found())
}

fn tick(n: u64) -> Tick {
    Tick(i64::try_from(10 * n).expect("small"))
}

/// A folder for the files of one stop, in memory where the system has such a place: a test makes some hundred of them, and each
/// sync of a disk takes its time.
fn scratch() -> tempfile::TempDir {
    let memory = Path::new("/dev/shm");
    let made = if memory.is_dir() {
        tempfile::tempdir_in(memory)
    } else {
        tempfile::tempdir()
    };
    made.or_else(|_| tempfile::tempdir()).expect("scratch")
}

fn open(root: &Path) -> Result<Store, StoreError> {
    Store::open(&common::project_path(root), StoreOptions::deterministic())
}

/// Small chunks and pieces: a piece holds some 40 items.
fn options() -> RunOptions {
    let mut o = RunOptions { chunk_items: 8, window: 0, ..RunOptions::deterministic() };
    o.cut.bytes = Bytes::new(4096);
    o
}

/// What a recorded run is: the chain of the judge's output, and what the rule has on the disk.
#[derive(Debug, Clone, Copy)]
struct Case {
    output: EventsChain,
    disk: KeepOnDisk,
    /// The writer goes on beside the threads that sync, let go and say numbers, as in use
    goes_on: bool,
}

const fn on_disk(output: EventsChain) -> Case {
    Case { output, disk: KeepOnDisk::Window, goes_on: false }
}

const fn in_memory(output: EventsChain) -> Case {
    Case { output, disk: KeepOnDisk::KeptWhileRecording, goes_on: false }
}

const fn goes_on(case: Case) -> Case {
    Case { goes_on: true, ..case }
}

fn rule(disk: KeepOnDisk) -> KeepRule {
    let mut rule = KeepRule { disk, ..window(None, None) };
    rule.window.age = Some(Nanos::new(10 * WINDOW));
    rule
}

fn push(w: &mut W<StoreWriter>, track: u32, n: u64) -> Result<(), StoreError> {
    let mut payload = [0u8; 96];
    payload[..8].copy_from_slice(&n.to_le_bytes());
    w.push(track, tick(n), Tick(tick(n).0 + 5), 0, &payload)
}

/// Write a run of `items` under `root`, `output` the chain of the judge's output, until the first call that fails; `at` hears of each
/// item written, and of their count once all is closed.
fn write(root: &Path, case: Case, items: u64, mut at: impl FnMut(u64)) -> Result<(), StoreError> {
    let store = if case.goes_on {
        let project = ProjectOptions { deterministic: false, ..ProjectOptions::deterministic() };
        Store::open(&common::project_path(root), StoreOptions::new(project))?
    } else {
        open(root)?
    };
    let mut w = W::new(store.begin_run(&common::run_record(7), options())?);
    let run = w.id();
    w.add_clock(&common::clock(common::HOST, "host"))?;
    for (number, def, chain) in [(1, rx(), EventsChain::Pieces), (2, found(), case.output)] {
        let h = w.add_events_track_with(&def, EventsOptions { window: None, chain })?;
        w.events.insert(number, h);
    }
    store.set_current(run)?;
    store.set_keep_rule(None, (run, rx_id()), rule(case.disk))?;
    let mut judge = store.add_judge((run, rx_id()), "errors")?;
    judge.makes((run, found_id()))?;
    for n in 0..items {
        push(&mut w, 1, n)?;
        if n == KEPT.0 - 10 {
            store.call(CallOwned::KeptStretch(KeptStretchOwned {
                run,
                spans: vec![KeptSpan { track: rx_id(), span: kept() }],
                by: NamedByOwned::Hand,
                item: None,
                why: None,
                instead_of: None,
            }))?;
        }
        // the judge is some items behind
        if let Some(seen) = n.checked_sub(20) {
            if seen.is_multiple_of(EVERY) {
                push(&mut w, 2, seen)?;
            }
            if seen % 16 == 15 {
                judge.passed(tick(seen + 1))?;
            }
        }
        at(n);
    }
    w.close(CloseAs::Closed)?;
    drop(judge);
    store.close()?;
    at(items);
    Ok(())
}

fn kept() -> TickSpan {
    TickSpan::new(tick(KEPT.0), tick(KEPT.1)).expect("a span")
}

/// The numbers of the items of `track` that are there, and of those gone by the rule; nothing else is missing.
fn seen(store: &Store, track: TrackId, what: &str) -> Option<(BTreeSet<u64>, BTreeSet<u64>)> {
    let (items, by_rule, from_memory) = seen_apart(store, track, what)?;
    Some((items, by_rule.union(&from_memory).copied().collect()))
}

/// As [seen], those that a stop took from memory apart from those gone by the rule.
fn seen_apart(store: &Store, track: TrackId, what: &str) -> Option<(BTreeSet<u64>, BTreeSet<u64>, BTreeSet<u64>)> {
    let track = store.timeline().expect("a timeline").track(track).ok()?;
    let got = track.items(None).unwrap_or_else(|e| panic!("{what}: {e}"));
    let mut items = BTreeSet::new();
    for i in &got.items {
        let n = u64::from_le_bytes(i.payload[..8].try_into().expect("eight"));
        assert_eq!(Tick(i.start), tick(n), "{what}: the item its number says");
        assert!(items.insert(n), "{what}: {n} twice");
    }
    let (mut by_rule, mut from_memory) = (BTreeSet::new(), BTreeSet::new());
    for h in &got.holes {
        match &h.why {
            HoleWhy::Dropped(h) if matches!(h.why, KeepHoleWhy::NotOnDisk(NotOnDisk::WriterStopped)) => {
                from_memory.extend(h.items.0..h.items.1);
            }
            HoleWhy::Dropped(h) => by_rule.extend(h.items.0..h.items.1),
            why => panic!("{what}: {why:?} at {:?}", h.span),
        }
    }
    Some((items, by_rule, from_memory))
}

/// Checks what the project under `root` shows after a stop; how many items it has, there or gone. None where the stop came before
/// the track.
fn check(store: &Store, what: &str) -> Option<(RunId, u64)> {
    let run = store.project().state().runs.keys().next().copied()?;
    let (items, by_rule, from_memory) = seen_apart(store, rx_id(), what)?;
    let gone: BTreeSet<u64> = by_rule.union(&from_memory).copied().collect();
    let end = items.last().max(gone.last()).map_or(0, |n| n + 1);
    for n in 0..end {
        assert!(items.contains(&n) != gone.contains(&n), "{what}: item {n} of {end}, there or gone: {gone:?}");
    }
    let every = TickSpan::new(Tick(i64::MIN), Tick(i64::MAX)).expect("a span");
    let overview = store.overview((run, rx_id()), every, std::num::NonZeroU32::MIN);
    assert!(!overview.lacks_some && !overview.has_more, "{what}: the overview is whole");
    let counted: u64 = overview.spans().iter().map(|s| s.count).sum();
    // what a stop took from memory was read by nobody
    assert_eq!(counted, by_rule.len() as u64, "{what}: the overview tells each item that a rule let go of");
    let keep = store.run_state(run)?.keep;
    if !keep.kept.is_empty() {
        let lost: Vec<u64> = by_rule.iter().copied().filter(|n| (KEPT.0..KEPT.1).contains(n)).collect();
        assert!(lost.is_empty(), "{what}: kept and gone: {lost:?}");
    }
    let marks = keep.judges.get(&rx_id()).map_or(&[][..], Vec::as_slice);
    let passed = marks
        .iter()
        .find(|j| j.name == "errors")
        .and_then(|j| j.mark)
        .map_or(0, |m| u64::try_from(m.0 / 10).expect("small"));
    if let Some(last) = by_rule.last() {
        assert!(*last < passed, "{what}: item {last} went, and the mark kept is at {passed}");
    }
    let (made, _) = seen(store, found_id(), what).unwrap_or_default();
    for n in (0..passed).step_by(usize::try_from(EVERY).expect("small")) {
        assert!(made.contains(&n), "{what}: the mark is at {passed}, and the output of {n} is not there: {made:?}");
    }
    Some((run, end))
}

/// Write the run found on under `root`, the judge with it, and check it again; its folder holds no file of a piece that went.
fn write_on(root: &Path, run: RunId, disk: KeepOnDisk, what: &str) {
    let store = open(root).expect("open");
    let mut w = W::new(store.reopen(run, options()).unwrap_or_else(|e| panic!("{what}: {e}")));
    if w.clock_number(&common::clock(common::HOST, "host")).is_none() {
        w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    }
    for (number, def) in [(1, rx()), (2, found())] {
        let id = eventfull_store::describe::track_def_id(&def);
        // one that the stop cut before it was named is added again
        let h = match w.track_number(id) {
            Some(n) => w.events(n).unwrap_or_else(|| panic!("{what}: the handle of {number}")),
            None => w
                .add_events_track_with(&def, EventsOptions { window: None, chain: EventsChain::Pieces })
                .unwrap_or_else(|e| panic!("{what}: {number}: {e}")),
        };
        w.events.insert(number, h);
    }
    // the stop may lie before the writer named it the current one
    store.set_current(run).expect("current");
    let (items, gone) = seen(&store, rx_id(), what).expect("its track");
    let from = items.last().max(gone.last()).map_or(0, |n| n + 1);
    store.set_keep_rule(None, (run, rx_id()), rule(disk)).unwrap_or_else(|e| panic!("{what}: {e}"));
    let mut judge = store.add_judge((run, rx_id()), "errors").expect("its judge");
    judge.makes((run, found_id())).expect("its output");
    let (made, _) = seen(&store, found_id(), what).expect("the output");
    let next = made.last().map_or(0, |n| n + EVERY);
    for n in (next..from).step_by(usize::try_from(EVERY).expect("small")) {
        push(&mut w, 2, n).expect("made again");
    }
    for n in from..from + 200 {
        push(&mut w, 1, n).unwrap_or_else(|e| panic!("{what}: {e}"));
        if n.is_multiple_of(EVERY) {
            push(&mut w, 2, n).expect("pushed");
        }
        if n % 16 == 15 {
            judge.passed(tick(n + 1)).expect("a mark");
        }
    }
    w.close(CloseAs::Closed).unwrap_or_else(|e| panic!("{what}: {e}"));
    drop(judge);
    store.close().expect("closed");
    let store = open(root).expect("open");
    let (_, end) = check(&store, what).expect("the track");
    assert_eq!(end, from + 200, "{what}: written on to the end");
    let (items, gone) = seen(&store, rx_id(), what).expect("the track");
    let first = items.first().copied().expect("some are there");
    assert!(gone.len() as u64 + items.len() as u64 == from + 200, "{what}");
    let folder = folder(root, run);
    let files = std::fs::read_dir(&folder).expect("its folder").count() as u64;
    // a chunk of 8 items at least to a piece; with the window in memory the folder began with a file of definitions alone
    let more = if disk == KeepOnDisk::Window { 2 } else { 3 };
    assert!(files <= (from + 200 - first) / 8 + more, "{what}: {files} files for the items from {first} on");
}

/// The files under `root` as a stop left them: each piece file of the track missing
/// between two others is named by a close that is there. Those before the first need none: [check] finds the entry of each.
fn check_named(root: &Path, run: RunId, what: &str) {
    let folder = folder(root, run);
    let listed = std::fs::read_dir(&folder).into_iter().flatten().map(|f| f.expect("a file").path());
    // a piece just begun holds nothing yet
    let mut pieces: Vec<_> = listed.filter(|p| std::fs::metadata(p).expect("a file").len() > 0).collect();
    pieces.sort();
    if pieces.is_empty() {
        return;
    }
    let files = PieceFiles::new(pieces, OpenFiles::new(eventfull_store::OPEN_FILES_MAX));
    let chain = ChainReader::open_as(files, ReadMode::Prefix, TrackOwner::Of(run.to_tape())).unwrap_or_else(|e| panic!("{what}: {e}"));
    let report = chain.report();
    let named = |l: &ChainLink| matches!(l, ChainLink::Linked | ChainLink::Removed { .. });
    assert!(report.links.iter().all(named), "{what}: {:?}", report.links);
}

fn folder(root: &Path, run: RunId) -> std::path::PathBuf {
    eventfull_store::layout::stream_folder(&eventfull_store::layout::files_dir(&common::project_path(root)), run, rx_id())
}

/// Every stop of one recorded run that loses what `loses` says: each is checked, and every `on` of them is written on.
fn stops(case: Case, loses: Loses, on: usize) {
    let root = scratch();
    let log = OpLog::of(root.path());
    // a stop while a project is made leaves none
    let made = made(root.path(), &log);
    write(root.path(), case, ITEMS, |_| ()).expect("the run");
    let closed = log.len();
    let whole = open(root.path()).expect("open");
    let (run, end) = check(&whole, "whole").expect("the run");
    assert_eq!(end, ITEMS);
    let (_, gone) = seen(&whole, rx_id(), "whole").expect("the track");
    assert!(gone.len() > 60, "a run that let go of much: {}", gone.len());
    drop(whole);
    let ops = log.len();
    assert!(ops > 100, "{ops}");
    let stop = |first: usize| {
        let mut before = 0;
        let mut kept_is_safe = false;
        for count in (made + first..=closed).step_by(WORKERS) {
            let what = format!(
                "{loses:?} after {count} of {ops}, the last {:?}",
                count.checked_sub(1).and_then(|i| log.op(i)).map(|(p, op)| (p, short(&op)))
            );
            let stopped = scratch();
            log.stop_after(count, loses, stopped.path()).expect("the files");
            // what is in memory when its writer stops is missing, and no close says so: an entry does
            if case.disk == KeepOnDisk::Window {
                check_named(stopped.path(), run, &what);
            }
            let store = open(stopped.path()).unwrap_or_else(|e| panic!("{what}: {e}"));
            let found = check(&store, &what);
            // what is kept and was in the folder once stays there at every later stop
            let there = seen_apart(&store, rx_id(), &what).is_some_and(|(items, ..)| (KEPT.0..KEPT.1).all(|n| items.contains(&n)));
            assert!(there || !kept_is_safe, "{what}: what was kept and on the disk is gone");
            kept_is_safe = there;
            store.close().unwrap_or_else(|e| panic!("{what}: {e}"));
            let end = found.map_or(0, |(_, end)| end);
            if loses == Loses::Nothing && case.disk == KeepOnDisk::Window {
                assert!(end >= before, "{what}: {end} items, {before} one operation before");
                before = end;
            }
            assert!(count < closed || end == ITEMS, "{what}: a run closed is whole: {end} items");
            if let Some((run, _)) = found.filter(|_| count % on == 0) {
                write_on(stopped.path(), run, case.disk, &what);
            }
        }
        assert!(kept_is_safe, "the stretch was kept");
    };
    // each of some threads takes its part of them
    std::thread::scope(|threads| {
        for first in 0..WORKERS {
            let stop = &stop;
            threads.spawn(move || stop(first));
        }
    });
}

/// Make the project under `root`; the operations that took.
fn made(root: &Path, log: &OpLog) -> usize {
    open(root).expect("a project").close().expect("closed");
    log.len()
}

fn short(op: &eventfull_store::FileOp) -> String {
    match op {
        eventfull_store::FileOp::Append(bytes) => format!("Append of {}", bytes.len()),
        op => format!("{op:?}"),
    }
}

#[test]
fn a_kill_after_any_operation_loses_nothing_unnamed() {
    stops(on_disk(EventsChain::Shared), Loses::Nothing, 9);
}

#[test]
fn a_kill_with_the_output_in_a_folder_of_its_own() {
    stops(on_disk(EventsChain::Pieces), Loses::Nothing, 11);
}

#[test]
fn a_power_failure_after_any_operation_loses_nothing_unnamed() {
    stops(on_disk(EventsChain::Shared), Loses::Unsynced, 9);
}

#[test]
fn a_power_failure_with_the_output_in_a_stream_file() {
    stops(on_disk(EventsChain::Own), Loses::Unsynced, 11);
}

#[test]
fn a_power_failure_that_brings_deleted_files_back() {
    stops(on_disk(EventsChain::Pieces), Loses::UnsyncedAndDeletes, 11);
}

#[test]
fn a_kill_with_the_window_in_memory_names_what_it_took() {
    stops(in_memory(EventsChain::Shared), Loses::Nothing, 1);
}

#[test]
fn a_power_failure_with_the_window_in_memory_names_what_it_took() {
    stops(in_memory(EventsChain::Pieces), Loses::Unsynced, 1);
}

#[test]
fn a_power_failure_while_pieces_move_that_brings_deleted_files_back() {
    stops(in_memory(EventsChain::Shared), Loses::UnsyncedAndDeletes, 1);
}

#[test]
fn a_kill_while_others_sync_loses_nothing_unnamed() {
    stops(goes_on(on_disk(EventsChain::Shared)), Loses::Nothing, 9);
}

#[test]
fn a_power_failure_while_others_sync_loses_nothing_unnamed() {
    stops(goes_on(on_disk(EventsChain::Pieces)), Loses::Unsynced, 9);
}

#[test]
fn a_power_failure_while_others_sync_that_brings_deleted_files_back() {
    stops(goes_on(on_disk(EventsChain::Shared)), Loses::UnsyncedAndDeletes, 9);
}

#[test]
fn a_kill_while_others_say_the_numbers_names_what_it_took() {
    stops(goes_on(in_memory(EventsChain::Shared)), Loses::Nothing, 1);
}

#[test]
fn a_power_failure_while_others_say_the_numbers_names_what_it_took() {
    stops(goes_on(in_memory(EventsChain::Pieces)), Loses::Unsynced, 1);
}

/// A store whose files fail from one operation on, each in its turn: it says so, deletes nothing that no synced close names, and
/// what it left opens as after a kill.
#[test]
fn a_store_that_fails_at_any_operation_loses_nothing_unnamed() {
    fails(on_disk(EventsChain::Shared));
}

/// The same with the window in memory: what its failed calls left there is gone, and told so.
#[test]
fn a_store_with_its_window_in_memory_that_fails_tells_what_is_lost() {
    fails(in_memory(EventsChain::Shared));
}

/// The same where others sync and delete: their errors reach the writer.
#[test]
fn a_store_that_fails_beside_its_writer_loses_nothing_unnamed() {
    fails(goes_on(on_disk(EventsChain::Shared)));
}

#[test]
fn a_store_with_its_window_in_memory_that_fails_beside_its_writer() {
    fails(goes_on(in_memory(EventsChain::Shared)));
}

fn fails(case: Case) {
    let (first, ops) = {
        let root = scratch();
        let log = OpLog::of(root.path());
        let first = made(root.path(), &log);
        write(root.path(), case, ITEMS, |_| ()).expect("the run");
        (first, log.len())
    };
    for at in (first..ops).step_by(5) {
        let root = scratch();
        let log = OpLog::of(root.path());
        made(root.path(), &log);
        log.fail_from(at);
        let failed = write(root.path(), case, ITEMS, |_| ());
        drop(log);
        let what = format!("failing from {at} of {ops}: {failed:?}");
        let store = open(root.path()).unwrap_or_else(|e| panic!("{what}: {e}"));
        let found = check(&store, &what);
        if let Some((run, _)) = found
            && case.disk == KeepOnDisk::Window
        {
            check_named(root.path(), run, &what);
        }
        store.close().unwrap_or_else(|e| panic!("{what}: {e}"));
        if let Some((run, _)) = found {
            write_on(root.path(), run, case.disk, &what);
        }
    }
}

/// Names the folder a child process of [a_process_killed_while_files_go_loses_nothing_unnamed] writes under.
const ROLE: &str = "EVENTFULL_TEST_KEEP_ROOT";

/// The writer that is killed: it writes until then, and says how far it is.
#[test]
#[ignore = "the child of the test that kills it; does nothing when run alone"]
fn killed_child() {
    let Some(root) = std::env::var_os(ROLE) else { return };
    write(Path::new(&root), on_disk(EventsChain::Shared), u64::MAX, |n| {
        if n % 50 == 0 {
            println!("at {n}");
        }
    })
    .expect("written until killed");
}

#[test]
fn a_process_killed_while_files_go_loses_nothing_unnamed() {
    for at in [150, 400, 1000, 2500] {
        let root = scratch();
        let mut child = Command::new(std::env::current_exe().expect("this test"))
            .args(["--exact", "keep_kills::killed_child", "--ignored", "--nocapture"])
            .env(ROLE, root.path())
            .stdout(Stdio::piped())
            .spawn()
            .expect("the writer");
        let lines = std::io::BufReader::new(child.stdout.take().expect("piped")).lines();
        let seen = lines.map(|l| l.expect("a line")).any(|l| l.ends_with(&format!("at {at}")));
        // SIGKILL: no core dump, no chance to finish
        child.kill().expect("kill");
        child.wait().expect("reaped");
        assert!(seen, "it got to {at}");
        let what = format!("killed past {at}");
        let store = open(root.path()).expect("open");
        let (run, end) = check(&store, &what).expect("the run");
        assert!(end > at / 2, "{what}: {end}");
        check_named(root.path(), run, &what);
        store.close().expect("closed");
        write_on(root.path(), run, KeepOnDisk::Window, &what);
    }
}
