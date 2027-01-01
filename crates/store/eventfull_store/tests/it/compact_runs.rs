//! A compact of the runs an app names (CORE-262): these go and no other, each refusal is by name with nothing written, a kill
//! at any step leaves the project as it was or done, undo and redo step over what needs a removed run, the attachments an
//! undo needs stay, and the bytes told beforehand are never more than those freed.

use std::collections::BTreeMap;
use std::path::Path;

use eventfull_core::{
    Actor, ActorId, CallOwned, CompactOwned, EntryRef, PathValueOwned, Pin, ProjectState, Refusal, RunId, ShowPutsOwned, UndoKinds,
};
use eventfull_store::check::{Verdict, check};
use eventfull_store::{
    CallHook, CloseAs, Follow, HookVerdict, MemoryBound, PreparedPut, ProjectLayout, ProjectOptions, Refused, RunNeeded, RunOptions,
    RunRefused, Storage, Store, StoreError, StoreOptions,
};
use eventfull_time::Tick;

use crate::common::{self, HOST, project_path};
use crate::common_paths::{open, put as put_path, read, remove, stored, value};
use crate::compact::{bulk, lay_out, notes, run_files, stream_files};
use crate::prune::{Reads, id, reads, volts, write};
use crate::recover::boundaries;

const PERSON: Actor = Actor { id: ActorId(1), session: 0 };
const TABLE: &str = "data/imported";

fn state(store: &Store) -> ProjectState {
    store.project().state()
}

fn assert_whole(path: &Path) {
    let found = check(path, &StoreOptions::deterministic()).expect("checked");
    assert_eq!(found.verdict(), Verdict::Whole, "{found:?}");
}

/// Every byte of the project at `root`: its file's and its stream files'.
fn bytes(root: &Path, store: &Store) -> (Vec<u8>, BTreeMap<std::path::PathBuf, Vec<u8>>) {
    if !store.is_read_only() {
        store.project().flush().expect("flush");
    }
    let streams = eventfull_store::layout::files_dir(&project_path(root)).exists();
    let streams = if streams { stream_files(root) } else { BTreeMap::new() };
    (std::fs::read(project_path(root)).expect("the project file"), streams)
}

/// The bytes told of `runs`, then the compact: what is told holds.
pub(crate) fn told_then_compacted(store: &Store, runs: &[RunId]) -> eventfull_store::Compacted {
    let told = store.bytes_of_compact_runs(runs).expect("told");
    let done = store.compact_runs(runs).expect("compacted");
    assert_eq!((&told.runs, &told.kept, &told.attachments), (&done.runs, &done.kept, &done.attachments));
    assert_eq!(told.stream_bytes, done.stream_bytes, "exact for stream files");
    let (before, after) = done.project_bytes;
    let lost = before.saturating_sub(after);
    assert!(
        told.project_bytes_min <= lost,
        "never more than is freed: {} told, {lost} freed",
        told.project_bytes_min
    );
    done
}

crate::common::on_both_layouts! {
/// Five runs, three hidden and one never shown: the two named go, also the one not hidden; the others restored read the same.
fn only_the_runs_named_go() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let [a, b, c, d, e] = [1, 2, 3, 4, 5].map(|seed| write(&store, seed));
    let whole: BTreeMap<RunId, Reads> = [b, c, e].map(|r| (r, reads(&store, r))).into();
    for run in [a, b, c] {
        store.delete_run(run).expect("hidden");
    }
    store.set_current(e).expect("shown");

    let done = told_then_compacted(&store, &[d, a, d]);
    let sorted = |mut runs: Vec<RunId>| {
        runs.sort();
        runs
    };
    assert_eq!(done.runs, sorted(vec![a, d]), "each once");
    assert_eq!(done.kept, sorted(vec![b, c]), "every other hidden run is told");
    for run in [a, d] {
        assert!(run_files(root.path(), run).iter().all(|f| !f.exists()), "the stream files went");
        let refused = store.restore_run(run);
        assert!(matches!(refused, Err(StoreError::Project(Refusal::Removed { run: r })) if r == run), "{refused:?}");
    }
    let assert_others = |store: &Store| {
        for (run, whole) in &whole {
            assert_eq!(&reads(store, *run), whole);
        }
    };
    assert_others(&store);
    drop(store);
    assert_whole(&path);
    let store = open(&path);
    assert!(store.project().holes().is_empty(), "{:?}", store.project().holes());
    for run in [b, c] {
        store.restore_run(run).expect("it kept its bytes");
        store.set_current(run).expect("shown again");
    }
    assert_others(&store);
}
}

crate::common::on_both_layouts! {
/// A list that names no run does nothing, though other runs are hidden and an attachment is needed by nothing.
fn an_empty_list_writes_nothing() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    let a = write(&store, 1);
    store.delete_run(a).expect("hidden");
    let blob = stored(&store, b"of nothing");
    drop(store);
    let store = open(&project_path(root.path()));
    let before = bytes(root.path(), &store);
    let told = store.bytes_of_compact_runs(&[]).expect("told");
    assert_eq!((told.bytes_freed_min(), told.runs, told.kept), (0, vec![], vec![a]));
    let done = store.compact_runs(&[]).expect("nothing to do");
    assert_eq!((done.bytes_freed(), done.runs, done.kept, done.attachments), (0, vec![], vec![a], vec![]));
    assert_eq!(bytes(root.path(), &store), before);
    assert_eq!(store.compact().expect("a compact of all").attachments, [blob], "that one lets it go");
}
}

/// `call` refuses `runs` and writes nothing, and so does the question for the bytes, for the same reason.
fn assert_refused(root: &Path, store: &Store, runs: &[RunId], is: impl Fn(&StoreError) -> bool) {
    let before = bytes(root, store);
    let told = store.bytes_of_compact_runs(runs).expect_err("not told");
    assert!(is(&told), "told: {told:?}");
    let refused = store.compact_runs(runs).expect_err("refused");
    assert!(is(&refused), "{refused:?}");
    assert_eq!(bytes(root, store), before, "not a byte written after {refused:?}");
}

fn needed(run: RunId, why: RunNeeded) -> impl Fn(&StoreError) -> bool {
    move |e| matches!(e, StoreError::Runs(RunRefused::Needed { run: r, why: w }) if *r == run && *w == why)
}

crate::common::on_both_layouts! {
/// Each run the project needs is refused by name, beside one that could go: that one stays whole.
fn a_run_the_project_needs_is_refused_by_name() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    let free = write(&store, 1);
    let refused = |run: RunId, why: RunNeeded| assert_refused(root.path(), &store, &[free, run], needed(run, why));

    let shown = write(&store, 2);
    store.set_current(shown).expect("shown");
    refused(shown, RunNeeded::Shown);

    let pinned = write(&store, 3);
    let track = id(&volts());
    store.call(CallOwned::Pin(Pin { track, run: pinned, range: None })).expect("pinned");
    refused(pinned, RunNeeded::Pinned { track });

    let (now, older) = (write(&store, 4), write(&store, 5));
    let table = |run: RunId| PathValueOwned { runs: vec![run], ..value(1) };
    store.edit_paths(vec![put_path(TABLE, table(older))]).expect("put");
    store.edit_paths(vec![put_path(TABLE, table(now))]).expect("put over it");
    for run in [now, older] {
        refused(run, RunNeeded::NamedByPath { path: TABLE.into() });
    }

    let unknown = RunId { record: [7; 16], nonce: 7 };
    let not_found = |e: &StoreError| matches!(e, StoreError::Runs(RunRefused::NotFound { run }) if *run == unknown);
    assert_refused(root.path(), &store, &[free, unknown], not_found);

    let removed = write(&store, 6);
    store.compact_runs(&[removed]).expect("removed");
    refused(removed, RunNeeded::Removed);

    let held = store.read_run(free).expect("a reader");
    assert_refused(
        root.path(),
        &store,
        &[free],
        |e| matches!(e, StoreError::Runs(RunRefused::Held { run }) if *run == free),
    );
    drop(held);

    let mut w = store.begin_run(&common::run_record(9), RunOptions::deterministic()).expect("begin");
    let writing = w.id();
    let is_writing = |e: &StoreError| matches!(e, StoreError::Runs(RunRefused::Writing { run }) if *run == writing);
    assert_refused(root.path(), &store, &[free, writing], is_writing);
    assert_refused(root.path(), &store, &[free], is_writing);
    w.close(CloseAs::Closed).expect("close");
    drop(w);

    let unsaved = store
        .begin_run(
            &common::run_record(10),
            RunOptions {
                storage: Storage::Unsaved { bytes_max: 1 << 22 },
                ..RunOptions::deterministic()
            },
        )
        .expect("begin");
    let of = unsaved.id();
    assert_refused(
        root.path(),
        &store,
        &[free, of],
        |e| matches!(e, StoreError::Runs(RunRefused::Unsaved { run }) if *run == of),
    );
    drop(unsaved);

    let whole = reads(&store, free);
    store.set_current(free).expect("neither hidden nor removed by any of them");
    assert_eq!(reads(&store, free), whole);
}
}

/// A run and its backfill run go together: named alone, each is refused by the name of the other.
#[test]
fn a_run_goes_with_its_backfill_run() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let options = RunOptions { window: 1, chunk_items: 1, ..RunOptions::deterministic() };
    let mut w = common::W::new(store.begin_run(&common::run_record(1), options).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&common::track(4, 1, "late", "a", ww_tape::EventsDef::INSTANTS)).expect("track");
    for tick in [10, 20, 30, 5] {
        w.push(4, Tick(tick), Tick(tick), 0, b"note").expect("push");
    }
    let run = w.id();
    let backfill = w.close(CloseAs::Closed).expect("close").backfill.as_ref().expect("a late item").id;
    let mut store = Some(store);
    for _ in 0..2 {
        // as it was written, then as it is read from the file
        let store = store.take().unwrap_or_else(|| open(&path));
        assert_refused(root.path(), &store, &[run], needed(run, RunNeeded::HasBackfill { backfill }));
        assert_refused(root.path(), &store, &[backfill], needed(backfill, RunNeeded::BackfillOf { of: run }));
        store.close().expect("close");
    }
    let store = open(&path);
    assert_eq!(told_then_compacted(&store, &[run, backfill]).runs.len(), 2);
}

crate::common::on_both_layouts! {
/// A run of a project read from another one's file is that project's to compact.
fn a_run_of_another_project_is_refused() {
    let (root, other) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
    let theirs = open(&project_path(other.path()));
    let run = write(&theirs, 1);
    theirs.set_current(run).expect("shown");
    theirs.close().expect("close");
    let store = Store::open(&project_path(root.path()), crate::references::own_id()).expect("open");
    let free = write(&store, 2);
    store.attach(&project_path(other.path())).expect("attached");
    let project = state(&store).references.keys().next().copied().expect("the other project");
    assert_refused(root.path(), &store, &[free, run], needed(run, RunNeeded::OtherProject { project }));
}
}

struct Hook(fn(&CallOwned) -> HookVerdict);

impl CallHook for Hook {
    fn check(&self, call: &CallOwned, _: Actor, _: &ProjectState) -> HookVerdict {
        (self.0)(call)
    }
}

crate::common::on_both_layouts! {
/// The refusals of a compact hold: a veto of the hiding or of the compact, a store open to read, in memory or in piece files.
fn what_refuses_a_compact_refuses_one_of_named_runs() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let run = write(&store, 1);
    let hooks: [fn(&CallOwned) -> HookVerdict; 3] = [
        |c| {
            if matches!(c, CallOwned::DeleteRun(_)) {
                HookVerdict::Veto("no")
            } else {
                HookVerdict::Accept
            }
        },
        |c| {
            if matches!(c, CallOwned::Compact(_)) {
                HookVerdict::Veto("no")
            } else {
                HookVerdict::Accept
            }
        },
        |c| match c {
            CallOwned::Compact(_) => {
                HookVerdict::Adjust(Box::new(CallOwned::Compact(CompactOwned { runs: vec![], clocks: vec![], forgets: vec![] })))
            }
            _ => HookVerdict::Accept,
        },
    ];
    for hook in hooks {
        store.project().set_hook(Some(std::sync::Arc::new(Hook(hook))));
        assert_refused(root.path(), &store, &[run], |e| matches!(e, StoreError::Refused(Refused::Vetoed { .. })));
    }
    store.project().set_hook(None);
    store.close().expect("close");

    let reader = Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh).expect("open to read");
    assert_refused(root.path(), &reader, &[run], |e| matches!(e, StoreError::Refused(Refused::ReadOnly)));
    drop(reader);
    let memory = Store::memory(StoreOptions::deterministic(), MemoryBound::dropping(1 << 24)).expect("memory");
    let in_memory = |r: Result<(), StoreError>| assert!(matches!(r, Err(StoreError::Refused(Refused::InMemory { .. }))), "{r:?}");
    let of_memory = write(&memory, 1);
    in_memory(memory.compact_runs(&[of_memory]).map(drop));
    in_memory(memory.bytes_of_compact_runs(&[of_memory]).map(drop));

    let pieces = tempfile::tempdir().expect("scratch");
    let project = ProjectOptions { layout: ProjectLayout::Pieces, ..ProjectOptions::deterministic() };
    let store = Store::open(&project_path(pieces.path()), StoreOptions { project, ..StoreOptions::deterministic() }).expect("open");
    let layout = |r: Result<(), StoreError>| assert!(matches!(r, Err(StoreError::Refused(Refused::Layout { .. }))), "{r:?}");
    let in_pieces = write(&store, 1);
    layout(store.compact_runs(&[in_pieces]).map(drop));
    layout(store.bytes_of_compact_runs(&[in_pieces]).map(drop));
}
}

crate::common::on_both_layouts! {
/// The steps on disk are those of a compact (`compact.rs`): before the rename the run named is neither hidden nor removed,
/// after it both, and the next open cleans up.
fn a_compact_of_named_runs_killed_at_any_step_is_before_or_done() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let (a, b, c) = (write(&store, 1), write(&store, 2), write(&store, 3));
    store.delete_run(b).expect("hidden, not named");
    let whole = [a, b, c].map(|r| reads(&store, r));
    let (before, streams) = bytes(root.path(), &store);
    store.compact_runs(&[a]).expect("compacted");
    drop(store);
    let after = std::fs::read(&path).expect("the compacted file");

    let assert_state = |scratch: &Path, done: bool, what: &str| {
        let store = open(&project_path(scratch));
        assert!(!eventfull_store::layout::compact_part(&project_path(scratch)).exists(), "{what}: no part file");
        let state = state(&store);
        let of = |r: RunId| (state.runs[&r].hidden, state.runs[&r].removed);
        assert_eq!([of(a), of(b), of(c)], [(done, done), (true, false), (false, false)], "{what}");
        assert!(run_files(scratch, a).iter().all(|f| f.exists() != done), "{what}: its stream files");
        store.restore_run(b).expect("restored");
        for (run, whole) in [a, b, c].into_iter().zip(&whole).skip(usize::from(done)) {
            assert_eq!(&reads(&store, run), whole, "{what}");
        }
    };
    let ends = boundaries(&after).into_iter().flat_map(|e| [e, e + 7]).filter(|c| *c < after.len());
    let cuts: Vec<usize> = ends.chain([after.len()]).collect();
    assert!(cuts.len() > 8, "the copy takes blocks: {cuts:?}");
    for cut in cuts {
        let scratch = tempfile::tempdir().expect("scratch");
        lay_out(scratch.path(), &before, Some(&after[..cut]), &streams, &[]);
        assert_state(scratch.path(), false, &format!("part file cut at {cut}"));
    }
    for gone in 0..4_usize {
        let scratch = tempfile::tempdir().expect("scratch");
        let files = run_files(scratch.path(), a);
        let without: Vec<_> = files.into_iter().enumerate().filter(|(i, _)| gone & (1 << i) != 0).map(|(_, f)| f).collect();
        lay_out(scratch.path(), &after, None, &streams, &without);
        assert_state(scratch.path(), true, &format!("renamed, {gone:b} removed"));
    }
}
}

const ROLE: &str = "EVENTFULL_TEST_COMPACT_RUNS";

/// Which run [killed_child] names: that of seed 1.
#[test]
#[ignore = "the child of a two-process test; does nothing when run alone"]
fn killed_child() {
    use std::io::{BufRead as _, Write as _};
    let Some(path) = std::env::var_os(ROLE) else { return };
    let store = open(Path::new(&path));
    let run = *state(&store)
        .runs
        .iter()
        .find(|(_, r)| r.began == state(&store).runs.values().map(|r| r.began).min().expect("runs"))
        .expect("runs")
        .0;
    writeln!(std::io::stdout(), "ready").expect("stdout");
    std::io::stdin().lock().read_line(&mut String::new()).expect("stdin");
    store.compact_runs(&[run]).expect("compacted");
    writeln!(std::io::stdout(), "done").expect("stdout");
    std::io::stdin().lock().read_line(&mut String::new()).expect("stdin");
}

crate::common::on_both_layouts! {
/// A process killed while it compacts, once its part file is there or once it is done: the next open finds one of the two.
fn a_killed_process_leaves_the_project_before_or_done() {
    use std::io::Write as _;
    for wait_done in [false, true] {
        let root = tempfile::tempdir().expect("scratch");
        let path = project_path(root.path());
        let store = open(&path);
        let (a, b) = (bulk(&store, 1), write(&store, 2));
        let whole = (notes(&store, a), reads(&store, b));
        store.close().expect("close");
        let (mut child, mut stdin, mut lines) = crate::procs::spawn_child("compact_runs::killed_child", (ROLE, &path));
        writeln!(stdin, "go").expect("stdin");
        if wait_done {
            assert_eq!(lines.next().expect("an answer").expect("stdout"), "done");
        } else {
            // whichever step it is at: every one is a good place to die
            let part = eventfull_store::layout::compact_part(&path);
            while !part.exists() && !state_removed(&path, a) {
                std::thread::yield_now();
            }
        }
        child.kill().expect("killed");
        child.wait().expect("gone");
        let store = open(&path);
        let run = state(&store).runs[&a].clone();
        assert_eq!(run.hidden, run.removed, "both or none");
        assert!(run.removed || !wait_done);
        if !run.removed {
            assert_eq!(notes(&store, a), whole.0);
        }
        assert_eq!(reads(&store, b), whole.1);
        assert!(!eventfull_store::layout::compact_part(&path).exists(), "no part file");
        drop(store);
        assert_whole(&path);
    }
}
}

/// Whether the project at `path`, which another process writes, says that run `run` is removed.
fn state_removed(path: &Path, run: RunId) -> bool {
    let Ok(reader) = Store::open_read(path, StoreOptions::deterministic(), Follow::OnRefresh) else {
        return false;
    };
    state(&reader).runs.get(&run).is_some_and(|r| r.removed)
}

fn undo_next(store: &Store) -> Option<EntryRef> {
    store.project().undo_next_by(PERSON, UndoKinds::default()).map(|s| s.edit)
}

crate::common::on_both_layouts! {
/// A person's steps over runs: a setting, a run shown over another by one entry with a path beside it, another setting. Once the
/// run shown over is removed, the undo of the middle one is stepped over and the first is still made; so in a follower and
/// after a reopen.
fn an_older_step_is_made_after_one_that_needs_a_removed_run() {
    for by_name in [true, false] {
        let root = tempfile::tempdir().expect("scratch");
        let path = project_path(root.path());
        let store = open(&path);
        let (old, new) = (write(&store, 1), write(&store, 2));
        store.set_current(old).expect("shown");
        let shown = *state(&store).puts.keys().next().expect("a put");
        let first = store.edit_paths_as(PERSON, vec![put_path("settings/a", value(1))]).expect("put");
        let track = id(&volts());
        let over = PreparedPut { run: new, tracks: vec![track], range: None, over: vec![shown] };
        let prepared = store
            .prepare_put(Actor { id: ActorId(70), session: 0 }, over, eventfull_store::Aborted::Allow)
            .expect("prepared");
        let show = ShowPutsOwned {
            show: vec![prepared],
            hide: vec![shown],
            items: vec![],
            paths: vec![put_path(TABLE, value(2))],
        };
        let both = store.call_as(PERSON, CallOwned::ShowPuts(show)).expect("shown by one entry");
        let last = store.edit_paths_as(PERSON, vec![put_path("settings/b", value(3))]).expect("put");
        store.project().flush().expect("flush");
        let follower = Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh).expect("open to read");

        if by_name {
            told_then_compacted(&store, &[old]);
        } else {
            store.delete_run(old).expect("nothing shows it");
            store.compact().expect("compacted");
        }
        let assert_steps = |store: &Store, undone: bool| {
            let step = |over: &UndoKinds| store.project().undo_next_by(PERSON, *over);
            let want = if undone { first } else { last };
            assert_eq!(undo_next(store), Some(want));
            let found = step(&UndoKinds::default()).expect("a step");
            assert_eq!((found.edit, found.stepped_over), (want, if undone { vec![both] } else { vec![] }));
        };
        store.project().flush().expect("flush");
        follower.refresh().expect("refresh");
        assert_steps(&store, false);
        assert_steps(&follower, false);
        store.undo_as(PERSON).expect("the last one undone");
        store.project().flush().expect("flush");
        follower.refresh().expect("refresh");
        assert_steps(&follower, true);
        assert_steps(&store, true);
        store.close().expect("close");
        let store = open(&path);
        assert_steps(&store, true);
        store.undo_as(PERSON).expect("the older one is made");
        let paths = state(&store).paths;
        assert!(paths.contains_key(TABLE) && paths.len() == 1, "the one stepped over is made in no part: {paths:?}");
        assert_eq!(undo_next(&store), None);
        for _ in 0..2 {
            store.redo_as(PERSON).expect("redone");
        }
        assert_eq!(state(&store).paths.len(), 3);
        drop(store);
        assert_whole(&path);
    }
}
}

crate::common::on_both_layouts! {
/// A file and a table with an attachment and a run are deleted, and the table's run is removed once no version in force names
/// it: each undo and redo still offered finds its attachment, at once and after a reopen.
fn an_undo_still_made_finds_its_attachment() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let (gone, other) = (write(&store, 1), write(&store, 2));
    let (file, of_table, redone) = (stored(&store, b"a file"), stored(&store, b"a table's"), stored(&store, b"put once more"));
    let as_person = |store: &Store, edits| store.edit_paths_as(PERSON, edits).expect("edited");
    as_person(&store, vec![put_path("files/a", crate::common_paths::file(file))]);
    as_person(&store, vec![put_path(TABLE, PathValueOwned { blobs: vec![of_table], ..value(1) })]);
    as_person(&store, vec![remove("files/a")]);
    as_person(&store, vec![remove(TABLE)]);
    as_person(&store, vec![put_path("files/b", crate::common_paths::file(redone))]);
    store.undo_as(PERSON).expect("one to redo");

    let blobs = [(file, &b"a file"[..]), (of_table, b"a table's"), (redone, b"put once more")];
    let assert_walk = |store: &Store| {
        store.redo_as(PERSON).expect("redone");
        for (blob, bytes) in blobs {
            assert_eq!(read(store, &blob), bytes);
        }
        let mut steps = 0;
        while undo_next(store).is_some() {
            store.undo_as(PERSON).expect("undone");
            steps += 1;
            assert_named_are_there(store);
        }
        assert_eq!(steps, 5);
        for _ in 0..steps {
            store.redo_as(PERSON).expect("redone");
            assert_named_are_there(store);
        }
        store.undo_as(PERSON).expect("as before");
    };
    assert_eq!(told_then_compacted(&store, &[gone]).attachments, [], "an undo or a redo needs each");
    assert_walk(&store);
    store.close().expect("close");
    let store = open(&path);
    assert_eq!(told_then_compacted(&store, &[other]).attachments, []);
    assert_walk(&store);

    // once undo is ended nothing brings back the one only a redo needed: it goes with the next run. The versions of paths stay
    let third = write(&store, 3);
    store.end_undo().expect("ended");
    assert_eq!(told_then_compacted(&store, &[third]).attachments, [redone]);
    for (blob, bytes) in &blobs[..2] {
        assert_eq!(read(&store, blob), *bytes);
    }
    assert_eq!(undo_next(&store), None, "and no step is offered that would miss one");
    drop(store);
    assert_whole(&path);
}
}

/// Every attachment that a path names now reads.
fn assert_named_are_there(store: &Store) {
    for value in state(store).paths.values() {
        for blob in value.needed_blobs() {
            assert_ne!(read(store, &blob), [] as [u8; 0]);
        }
    }
}

/// The bytes told of runs whose items lie in the project file come close to those freed, and never above.
#[test]
fn the_bytes_told_come_close_to_those_freed() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    let runs: Vec<RunId> = (1..=6).map(|seed| bulk(&store, seed)).collect();
    let kept = notes(&store, runs[5]);
    for named in [&runs[..1], &runs[1..4]] {
        let told = store.bytes_of_compact_runs(named).expect("told");
        assert_eq!(store.bytes_of_compact_runs(named).expect("told again"), told, "nothing changed");
        let done = told_then_compacted(&store, named);
        let freed = done.bytes_freed();
        assert!(told.bytes_freed_min() >= freed / 10 * 9, "{} told, {freed} freed", told.bytes_freed_min());
    }
    assert_eq!(notes(&store, runs[5]), kept);
}
