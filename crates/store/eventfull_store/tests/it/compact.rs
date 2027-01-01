//! A compact (CORE-134): the hidden runs' bytes removed from the project file and their stream files deleted, every
//! other run read as before, the bytes freed reported, [Store::restore_run] refused after it; a kill at any step
//! leaves the project as it was or compacted.

use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use eventfull_core::{CallOwned, CompactOwned, Refusal, RunId};
use eventfull_store::{Refused, RunRefused, Store, StoreError, StoreOptions};
use eventfull_time::Tick;

use crate::common;
use crate::prune::{Reads, id, packets, reads, reads_of, volts, write};

fn open(root: &Path) -> Store {
    Store::open(&common::project_path(root), StoreOptions::deterministic()).expect("open")
}

/// Every stream file of the project at `root`, with its bytes.
pub(crate) fn stream_files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let dir = eventfull_store::layout::files_dir(&common::project_path(root));
    common::files_in(&dir)
        .into_iter()
        .map(|path| {
            let bytes = std::fs::read(&path).expect("a stream file");
            (path.strip_prefix(&dir).expect("in the folder").to_owned(), bytes)
        })
        .collect()
}

pub(crate) fn run_files(root: &Path, run: RunId) -> [PathBuf; 2] {
    [id(&volts()), id(&packets())].map(|track| common::stream_place(root, run, track))
}

/// Whether run `run` is hidden and removed in the project's model.
fn hidden_removed(store: &Store, run: RunId) -> (bool, bool) {
    let state = store.project().state();
    let r = &state.runs[&run];
    (r.hidden, r.removed)
}

fn restore_refused(store: &Store, run: RunId) {
    match store.restore_run(run) {
        Err(StoreError::Project(Refusal::Removed { run: r })) => assert_eq!(r, run),
        other => panic!("restore of a compacted run refused: {other:?}"),
    }
}

/// A closed run of seed `seed` with its items in the project file: 4,000 notes of 64 bytes each.
pub(crate) fn bulk(store: &Store, seed: u64) -> RunId {
    let mut w = common::W::new(
        store
            .begin_run(&common::run_record(seed), eventfull_store::RunOptions::deterministic())
            .expect("begin"),
    );
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    w.add_events_track(&crate::prune::notes()).expect("notes");
    // bytes that don't compress: a xorshift stream
    let mut x = seed | 1;
    let mut payload = [0u8; 64];
    for i in 0..4_000 {
        for b in &mut payload {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            *b = x.to_le_bytes()[0];
        }
        w.push(2, Tick(i * 1_000), Tick(i * 1_000), 0, &payload).expect("push");
    }
    let run = w.id();
    w.close(eventfull_store::CloseAs::Closed).expect("close");
    run
}

/// The items of the notes track of run `run`.
pub(crate) fn notes(store: &Store, run: RunId) -> Vec<eventfull_store::EventItem> {
    let r = store.read_run(run).expect("read");
    r.chain_of(id(&crate::prune::notes())).items(id(&crate::prune::notes()), None).expect("items").items
}

/// A run whose items are in the project file: the compact removes them, and the file shrinks by them; the run beside
/// it reads as before.
#[test]
fn a_compact_shrinks_the_project_file_by_a_removed_runs_items() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let store = open(root.path());
    let (a, b) = (bulk(&store, 1), bulk(&store, 2));
    let kept = notes(&store, b);
    assert_eq!(kept.len(), 4_000);
    store.delete_run(a).expect("hide a");
    let done = store.compact().expect("compact");
    let (before, after) = done.project_bytes;
    assert!(after + 200_000 < before, "the file loses a's 4,000 items of 64 bytes: {before} to {after}");
    assert_eq!(after, std::fs::metadata(&path).expect("the project file").len());
    assert_eq!(done.stream_bytes, 0, "a's items were all in the project file");
    assert_eq!(done.bytes_freed(), before - after);
    assert_eq!(notes(&store, b), kept, "the kept run");
    let r = store.read_run(a).expect("a removed run reads");
    match r.chain_of(id(&crate::prune::notes())).items(id(&crate::prune::notes()), None) {
        Err(StoreError::Refused(Refused::UnknownTrackId { .. })) => {}
        other => panic!("the removed run's tracks are gone: {other:?}"),
    }
    drop(r);
    drop(store);
    let store = open(root.path());
    assert_eq!(notes(&store, b), kept, "reopened");
}

/// The sizes a compact reported against the files: the project file's length after, the stream files' bytes
/// `streams`, no part file left.
fn files_after(root: &Path, done: &eventfull_store::Compacted, streams: u64) {
    let path = common::project_path(root);
    let (before, after) = done.project_bytes;
    assert_eq!(after, std::fs::metadata(&path).expect("the project file").len(), "the length after");
    assert_eq!(done.stream_bytes, streams, "the stream files' bytes");
    assert_eq!(done.bytes_freed(), before.saturating_sub(after) + streams);
    assert!(done.left.is_empty(), "{:?}", done.left);
    assert!(!eventfull_store::layout::compact_part(&path).exists(), "no part file left");
}

crate::common::on_both_layouts! {
/// Three runs, the first and the third hidden: the compact removes their bytes, the second reads as before, now and
/// after a reopen; the bytes freed are those the files lost.
fn a_compact_removes_the_hidden_runs_bytes_and_keeps_the_others() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let store = open(root.path());
    let (a, b, c) = (write(&store, 1), write(&store, 2), write(&store, 3));
    let whole = reads(&store, b);
    store.delete_run(a).expect("hide a");
    store.delete_run(c).expect("hide c");
    store.project().flush().expect("flush");
    let streams: u64 = [a, c]
        .iter()
        .flat_map(|r| run_files(root.path(), *r))
        .flat_map(|f| if f.is_dir() { common::files_in(&f) } else { vec![f] })
        .map(|f| std::fs::metadata(f).expect("there").len())
        .sum();

    let done = store.compact().expect("compact");
    let mut removed = vec![a, c];
    removed.sort();
    assert_eq!(done.runs, removed);
    files_after(root.path(), &done, streams);
    for f in removed.iter().flat_map(|r| run_files(root.path(), *r)) {
        assert!(!f.exists(), "{} removed", f.display());
    }
    for f in run_files(root.path(), b) {
        assert!(f.exists(), "{} kept", f.display());
    }
    assert!(!eventfull_store::layout::compact_part(&path).exists(), "no part file left");

    assert_eq!(reads(&store, b), whole, "the kept run reads as before");
    assert_eq!(hidden_removed(&store, a), (true, true));
    restore_refused(&store, a);
    restore_refused(&store, c);
    match store.read_run(a) {
        Ok(r) => assert!(r.chain_of(id(&volts())).chunks(id(&volts())).unwrap().is_empty(), "a removed run holds no data"),
        Err(e) => panic!("a removed run reads empty: {e:?}"),
    }

    writes_on_and_reopens(root.path(), store, (b, &whole), c);
}
}

/// After a compact that removed run `removed`, the store writes a new run; reopened, the kept run `kept` reads as
/// `whole`, the new one as written, and a second compact has nothing to remove.
fn writes_on_and_reopens(root: &Path, store: Store, (kept, whole): (RunId, &Reads), removed: RunId) {
    // the store writes on after it: a new run and its entries
    let d = write(&store, 4);
    let fresh = reads(&store, d);
    drop(store);
    let store = open(root);
    assert!(store.project().holes().is_empty(), "{:?}", store.project().holes());
    assert_eq!(reads(&store, kept), *whole, "reopened: the kept run");
    assert_eq!(reads(&store, d), fresh, "reopened: the run written after");
    assert_eq!(hidden_removed(&store, removed), (true, true));
    restore_refused(&store, removed);

    let again = store.compact().expect("nothing to compact");
    assert!(again.runs.is_empty(), "no hidden run left: {:?}", again.runs);
    assert_eq!(again.bytes_freed(), 0);
}

crate::common::on_both_layouts! {
/// A reader of a kept run opened before the compact, and readers opened while it runs, read the kept run whole.
fn readers_keep_reading_through_a_compact() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    let (a, b) = (write(&store, 1), write(&store, 2));
    let whole = reads(&store, b);
    let held = store.read_run(b).expect("read b");
    store.delete_run(a).expect("hide a");
    let done = AtomicBool::new(false);
    std::thread::scope(|s| {
        let reader = s.spawn(|| {
            let mut after = 0;
            // reads until one opened after the compact ended
            while after == 0 {
                let finished = done.load(Ordering::Acquire);
                assert_eq!(reads(&store, b), whole, "a reader opened during the compact");
                after += usize::from(finished);
            }
        });
        store.compact().expect("compact");
        done.store(true, Ordering::Release);
        reader.join().expect("the reader");
    });
    assert_eq!(reads_of(&held), whole, "the reader opened before");
    drop(held);
    assert_eq!(reads(&store, b), whole, "a reader opened after");
}
}

crate::common::on_both_layouts! {
/// The refusals: read-only and memory stores, a run written, a hidden run a reader holds, the call made directly, a
/// veto; none writes a byte.
fn a_compact_is_refused_while_it_cannot_remove_the_bytes() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let store = open(root.path());
    let a = write(&store, 1);
    store.delete_run(a).expect("hide a");
    store.project().flush().expect("flush");
    let before = std::fs::read(&path).expect("the project file");
    let unchanged = |what: &str| {
        store.project().flush().expect("flush");
        assert_eq!(std::fs::read(&path).expect("the project file"), before, "{what}: not a byte written");
        assert!(run_files(root.path(), a).iter().all(|f| f.exists()), "{what}: the stream files stay");
    };

    let held = store.read_run(a).expect("read the hidden run");
    match store.compact() {
        Err(StoreError::Runs(RunRefused::Held { run })) => assert_eq!(run, a),
        other => panic!("held: {other:?}"),
    }
    unchanged("held");
    drop(held);

    let mut w = store
        .begin_run(&common::run_record(9), eventfull_store::RunOptions::deterministic())
        .expect("begin");
    match store.compact() {
        Err(StoreError::Runs(RunRefused::Writing { run })) => assert_eq!(run, w.id()),
        other => panic!("writing: {other:?}"),
    }
    w.close(eventfull_store::CloseAs::Closed).expect("close");
    drop(w);
    store.project().flush().expect("flush");
    let before = std::fs::read(&path).expect("the project file");
    let unchanged = |what: &str| {
        store.project().flush().expect("flush");
        assert_eq!(std::fs::read(&path).expect("the project file"), before, "{what}: not a byte written");
        assert!(run_files(root.path(), a).iter().all(|f| f.exists()), "{what}: the stream files stay");
    };

    match store.call(CallOwned::Compact(CompactOwned { runs: vec![a], clocks: vec![], forgets: vec![] })) {
        Err(StoreError::Refused(Refused::OwnApi { .. })) => {}
        other => panic!("the call itself: {other:?}"),
    }
    unchanged("the call");

    for verdict in [
        eventfull_store::HookVerdict::Veto("not now"),
        eventfull_store::HookVerdict::Adjust(Box::new(CallOwned::Compact(CompactOwned { runs: vec![], clocks: vec![], forgets: vec![] }))),
    ] {
        store.project().set_hook(Some(std::sync::Arc::new(Hook(verdict.clone()))));
        match store.compact() {
            Err(StoreError::Refused(Refused::Vetoed { .. })) => {}
            other => panic!("{verdict:?}: {other:?}"),
        }
        unchanged("vetoed");
    }
    store.project().set_hook(None);
    assert_eq!(hidden_removed(&store, a), (true, false));
    drop(store);

    let read = Store::open_read(&path, StoreOptions::deterministic(), eventfull_store::Follow::OnRefresh).expect("open to read");
    match read.compact() {
        Err(StoreError::Refused(Refused::ReadOnly)) => {}
        other => panic!("read-only: {other:?}"),
    }
    drop(read);
    let memory = Store::memory(StoreOptions::deterministic(), eventfull_store::MemoryBound::dropping(1 << 24)).expect("memory");
    match memory.compact() {
        Err(StoreError::Refused(Refused::InMemory { .. })) => {}
        other => panic!("memory: {other:?}"),
    }
    let store = open(root.path());
    store.restore_run(a).expect("restored: never compacted");
}
}

/// A hook answering every compact with its verdict.
struct Hook(eventfull_store::HookVerdict);

impl eventfull_store::CallHook for Hook {
    fn check(&self, call: &CallOwned, _: eventfull_core::Actor, _: &eventfull_core::ProjectState) -> eventfull_store::HookVerdict {
        match call {
            CallOwned::Compact(_) => self.0.clone(),
            _ => eventfull_store::HookVerdict::Accept,
        }
    }
}

/// What a project reopened after a kill must read as.
struct Expected {
    a: RunId,
    b: RunId,
    whole_a: Reads,
    whole_b: Reads,
}

/// Open the crash state at `scratch` and check it reads as before the compact (`compacted` false) or after it.
fn check_state(scratch: &Path, e: &Expected, compacted: bool, what: &str) {
    let store = open(scratch);
    let path = common::project_path(scratch);
    assert!(!eventfull_store::layout::compact_part(&path).exists(), "{what}: the open removes the part file");
    assert!(store.project().holes().is_empty(), "{what}: {:?}", store.project().holes());
    assert_eq!(reads(&store, e.b), e.whole_b, "{what}: the kept run");
    assert_eq!(hidden_removed(&store, e.a), (true, compacted), "{what}");
    let a_files = run_files(scratch, e.a);
    if compacted {
        assert!(a_files.iter().all(|f| !f.exists()), "{what}: the open removes the removed run's stream files");
        restore_refused(&store, e.a);
    } else {
        assert!(a_files.iter().all(|f| f.exists()), "{what}: the hidden run's stream files stay");
        store.restore_run(e.a).expect("restored");
        assert_eq!(reads(&store, e.a), e.whole_a, "{what}: the run restored");
    }
}

/// Lay out a crash state at `scratch`: the project file `project`, the part file `part` when some, and the stream
/// files `streams` but those in `without`.
pub(crate) fn lay_out(scratch: &Path, project: &[u8], part: Option<&[u8]>, streams: &BTreeMap<PathBuf, Vec<u8>>, without: &[PathBuf]) {
    let path = common::project_path(scratch);
    std::fs::write(&path, project).expect("the project file");
    if let Some(part) = part {
        std::fs::write(eventfull_store::layout::compact_part(&path), part).expect("the part file");
    }
    let dir = eventfull_store::layout::files_dir(&path);
    std::fs::create_dir_all(&dir).expect("the files folder");
    for (name, bytes) in streams {
        let to = dir.join(name);
        if !without.iter().any(|w| to.starts_with(w)) {
            std::fs::create_dir_all(to.parent().expect("in a folder")).expect("its folder");
            std::fs::write(&to, bytes).expect("a stream file");
        }
    }
}

crate::common::on_both_layouts! {
/// The crash test of a compact. Its steps on disk: the part file written block by block, synced, renamed over the
/// project file, the removed run's stream files deleted one by one. Before the rename: the old project file whole and
/// the part file cut at every block boundary (and inside the next block), up to whole; the project as it was. After
/// it: the new project file and every subset of the removed run's stream files; the project compacted.
fn a_compact_killed_at_any_step_leaves_the_project_as_it_was_or_compacted() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let store = open(root.path());
    let (a, b) = (write(&store, 1), write(&store, 2));
    let expected = Expected { a, b, whole_a: reads(&store, a), whole_b: reads(&store, b) };
    store.delete_run(a).expect("hide a");
    store.project().flush().expect("flush");
    let before = std::fs::read(&path).expect("the project file");
    let streams = stream_files(root.path());
    store.compact().expect("compact");
    drop(store);
    let after = std::fs::read(&path).expect("the compacted project file");

    let mut cuts: Vec<usize> = crate::recover::boundaries(&after)
        .into_iter()
        .flat_map(|e| [e, e + 7])
        .filter(|c| *c <= after.len())
        .collect();
    cuts.push(after.len());
    cuts.dedup();
    assert!(cuts.len() > 8, "the copy takes blocks: {cuts:?}");
    for cut in cuts {
        let scratch = tempfile::tempdir().expect("scratch");
        lay_out(scratch.path(), &before, Some(&after[..cut]), &streams, &[]);
        check_state(scratch.path(), &expected, false, &format!("part file cut at {cut} of {}", after.len()));
    }

    let a_files = run_files(Path::new(""), a).map(|f| f.file_name().expect("a name").to_owned());
    for gone in 0..4_usize {
        let scratch = tempfile::tempdir().expect("scratch");
        let dir = eventfull_store::layout::files_dir(&common::project_path(scratch.path()));
        let without: Vec<PathBuf> = a_files.iter().enumerate().filter(|(i, _)| gone & (1 << i) != 0).map(|(_, f)| dir.join(f)).collect();
        lay_out(scratch.path(), &after, None, &streams, &without);
        check_state(scratch.path(), &expected, true, &format!("renamed, stream files removed: {without:?}"));
    }
}
}

crate::common::on_both_layouts! {
/// A store following the project from another open: after the compact it reads the kept run as before and learns
/// what the writer writes on.
fn a_follower_follows_a_compact() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let store = open(root.path());
    let (a, b) = (write(&store, 1), write(&store, 2));
    let whole = reads(&store, b);
    store.delete_run(a).expect("hide a");
    store.project().flush().expect("flush");
    let follower = Store::open_read(&path, StoreOptions::deterministic(), eventfull_store::Follow::OnRefresh).expect("open to read");
    follower.refresh().expect("refresh");
    assert_eq!(reads(&follower, b), whole, "before");
    store.compact().expect("compact");
    let c = write(&store, 3);
    let fresh = reads(&store, c);
    store.project().flush().expect("flush");
    follower.refresh().expect("refresh");
    assert_eq!(reads(&follower, b), whole, "after the compact");
    assert_eq!(hidden_removed(&follower, a), (true, true), "the compact's entry");
    assert_eq!(reads(&follower, c), fresh, "a run written after");
}
}

/// The variable naming the project file [compact_child] writes.
const COMPACT_ROLE: &str = "EVENTFULL_TEST_COMPACT_PROJECT";

/// The writer side of [a_follower_in_another_process_follows_a_compact]: writes runs of seeds 1 and 2, hides the
/// first, then takes commands on stdin: `compact`, `write` (a run of seed 3), `finish`; it answers each on stdout.
#[test]
#[ignore = "the child of a two-process test; does nothing when run alone"]
fn compact_child() {
    let Some(path) = std::env::var_os(COMPACT_ROLE) else { return };
    let store = Store::open(Path::new(&path), StoreOptions::deterministic()).expect("open");
    let a = write(&store, 1);
    write(&store, 2);
    store.delete_run(a).expect("hide a");
    store.project().flush().expect("flush");
    let mut out = std::io::stdout().lock();
    writeln!(out, "ready").expect("stdout");
    for line in std::io::stdin().lock().lines() {
        match line.expect("stdin").as_str() {
            "compact" => {
                store.compact().expect("compact");
                writeln!(out, "compacted").expect("stdout");
            }
            "write" => {
                write(&store, 3);
                store.project().flush().expect("flush");
                writeln!(out, "written").expect("stdout");
            }
            "finish" => break,
            other => panic!("unknown command {other}"),
        }
    }
}

/// Send `command` to the child and wait for its `answer`.
fn ask(stdin: &mut std::process::ChildStdin, lines: &mut crate::procs::Lines, command: &str, answer: &str) {
    writeln!(stdin, "{command}").expect("stdin");
    let line = lines.next().expect("the child answers").expect("stdout");
    assert_eq!(line, answer, "the answer to {command}");
}

/// Wait until `pred` holds of the following store; its follower raises the subscription at each change.
fn wait_until(store: &Store, sub: &mut eventfull_store::Subscription, pred: impl Fn(&Store) -> bool) {
    while !pred(store) {
        // an hour: only a change ends it
        sub.wait(std::time::Duration::from_secs(3600));
    }
}

crate::common::on_both_layouts! {
/// The writer compacts in its process; a store following the file in this one sees the compact's entry, reads the
/// kept run as before, and follows the run written after.
fn a_follower_in_another_process_follows_a_compact() {
    // what the child's runs read as: the same seeds written here
    let here = tempfile::tempdir().expect("scratch");
    let mine = open(here.path());
    let (a, b, c) = (write(&mine, 1), write(&mine, 2), write(&mine, 3));
    let (whole, fresh) = (reads(&mine, b), reads(&mine, c));
    drop(mine);

    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let (mut child, mut stdin, mut lines) = crate::procs::spawn_child("compact::compact_child", (COMPACT_ROLE, &path));
    let follower = Store::open_read(&path, StoreOptions::deterministic(), eventfull_store::Follow::default()).expect("open to read");
    let mut sub = follower.subscribe();
    let closed = |s: &Store, run: RunId| s.project().state().runs.get(&run).is_some_and(eventfull_core::RunState::is_closed);
    wait_until(&follower, &mut sub, |s| closed(s, a) && closed(s, b) && hidden_removed(s, a) == (true, false));
    assert_eq!(reads(&follower, b), whole, "before");

    ask(&mut stdin, &mut lines, "compact", "compacted");
    wait_until(&follower, &mut sub, |s| hidden_removed(s, a) == (true, true));
    assert_eq!(reads(&follower, b), whole, "after the compact");

    ask(&mut stdin, &mut lines, "write", "written");
    wait_until(&follower, &mut sub, |s| closed(s, c));
    assert_eq!(reads(&follower, c), fresh, "the run written after");
    assert_eq!(reads(&follower, b), whole, "the kept run still");

    writeln!(stdin, "finish").expect("stdin");
    drop(stdin);
    assert!(child.wait().expect("the child ends").success(), "the child ends well");
}
}
