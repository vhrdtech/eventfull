//! Compacts of a memory store spilled to a file (CORE-264): as those of a store of a file, in the file it spilled to, while the
//! store goes on in memory's place. The copy becomes the file it writes to: it goes on writing, spilling and undoing, a reader
//! opened before reads on in the old file, and a kill at any step leaves the file before or done.

use std::collections::BTreeMap;
use std::path::Path;

use eventfull_core::{Refusal, RunId};
use eventfull_store::check::{UnsureState, Verdict, check};
use eventfull_store::{
    CloseAs, MEMORY_BYTES_MIN, MemoryBound, ProjectOptions, Refused, RunNeeded, RunRefused, Storage, Store, StoreError, StoreOptions,
};

use crate::common::{piece_spans, project_path};
use crate::common_paths::open;
use crate::compact::{bulk, lay_out, notes};
use crate::compact_runs::told_then_compacted;
use crate::prune::{Reads, reads, reads_of, write};
use crate::recover::boundaries;
use crate::spill::{begin, begin_as, kept, push, starts_of};

/// A memory store whose pieces are cut at `cut` bytes at most, in memory and in a compact's copy.
fn cut_at(cut: u64) -> Store {
    let mut project = ProjectOptions::deterministic();
    project.cut.bytes = exact_units::Bytes::new(cut);
    let options = StoreOptions { project, ..StoreOptions::deterministic() };
    Store::memory(options, MemoryBound::keeping(1 << 30, 1 << 29)).expect("memory")
}

fn assert_whole(path: &Path) {
    let found = check(path, &StoreOptions::deterministic()).expect("checked");
    assert_eq!(found.verdict(), Verdict::Whole, "{found:?}");
}

/// Spill `store` to `path`. A track copied in from pieces of its own has its last summaries with the next cut.
fn spilled(store: &Store, path: &Path) {
    store.spill(path).expect("spill");
    if crate::common::in_folders() {
        store.cut().expect("cut");
    }
}

/// What the runs of a store read as.
struct Whole(BTreeMap<RunId, Reads>);

impl Whole {
    fn of(store: &Store, runs: &[RunId]) -> Self {
        Self(runs.iter().map(|r| (*r, reads(store, *r))).collect())
    }

    /// Every run but those of `gone` reads in `store` as it did.
    fn assert_read(&self, store: &Store, gone: &[RunId]) {
        for (run, whole) in self.0.iter().filter(|(r, _)| !gone.contains(r)) {
            assert_eq!(&reads(store, *run), whole);
        }
    }
}

crate::common::on_both_layouts! {
/// The run named goes and is refused from then on; every other reads the same, and the store has its file still.
fn only_the_run_named_goes_from_a_spilled_store() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = kept(1 << 30);
    let [a, b, c] = [1, 2, 3].map(|seed| write(&store, seed));
    store.cut().expect("cut");
    spilled(&store, &path);
    let whole = Whole::of(&store, &[b, c]);
    for run in [a, b] {
        store.delete_run(run).expect("hidden");
    }
    let done = told_then_compacted(&store, &[a]);
    assert_eq!((&done.runs, &done.kept, done.stream_bytes), (&vec![a], &vec![b], 0));
    assert!(done.bytes_freed() > 0);
    assert_eq!(done.project_bytes.1, std::fs::metadata(&path).expect("the file").len());
    assert_eq!(store.spilled_to().as_deref(), Some(path.as_path()), "still the file it spilled to");
    assert_eq!(store.memory_held().expect("in memory").expect("held").pieces, 0);
    whole.assert_read(&store, &[]);
    let refused = store.restore_run(a);
    assert!(matches!(refused, Err(StoreError::Project(Refusal::Removed { run })) if run == a), "{refused:?}");
}
}

crate::common::on_both_layouts! {
/// After a compact the store writes, spills on, compacts again and closes, and its file opens with everything.
fn a_spilled_store_goes_on_after_a_compact() {
    let root = tempfile::tempdir().expect("scratch");
    let (first, second) = (root.path().join("first.wwt"), root.path().join("second.wwt"));
    let store = kept(1 << 30);
    let [a, b, c, d] = [1, 2, 3, 4].map(|seed| write(&store, seed));
    store.cut().expect("cut");
    spilled(&store, &first);
    let whole = Whole::of(&store, &[b, c, d]);
    store.delete_run(b).expect("hidden");
    store.compact_runs(&[a]).expect("compacted");

    let mut w = begin_as(&store, 7);
    let live = w.id();
    push(&mut w, 0..300).expect("push");
    store.cut().expect("cut");
    push(&mut w, 300..400).expect("push");
    w.seal_all().expect("seal");
    let expected = crate::spill::expected(600);
    assert_eq!(starts_of(&store, live), expected[..400], "written into the copy");
    let while_written = store.compact_runs(&[b]);
    assert!(matches!(while_written, Err(StoreError::Runs(RunRefused::Writing { .. }))), "{while_written:?}");
    store.spill(&second).expect("a move");
    push(&mut w, 400..600).expect("push after the move");
    w.close(CloseAs::Closed).expect("close");
    assert_eq!(starts_of(&store, live), expected);

    let done = told_then_compacted(&store, &[d]);
    assert_eq!((&done.runs, &done.kept), (&vec![d], &vec![b]));
    assert!(!first.exists(), "the copy took the name in force");
    whole.assert_read(&store, &[d]);
    assert_eq!(starts_of(&store, live), expected);
    let last = bulk(&store, 5);
    let of_last = notes(&store, last);
    store.close().expect("close");

    assert_whole(&second);
    let store = open(&second);
    assert!(store.project().holes().is_empty(), "{:?}", store.project().holes());
    store.restore_run(b).expect("it kept its bytes");
    whole.assert_read(&store, &[d]);
    assert_eq!((starts_of(&store, live), notes(&store, last)), (expected, of_last));
}
}

/// A copy of several pieces: each is found by its place in the new file, and the last one is written on.
#[test]
fn a_copy_of_many_pieces_reads_and_is_written_on() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = cut_at(128 << 10);
    let [a, b, c] = [1, 2, 3].map(|seed| bulk(&store, seed));
    let whole = [a, c].map(|r| notes(&store, r));
    store.spill(&path).expect("spill");
    let done = store.compact_runs(&[b]).expect("compacted");
    assert_eq!(done.runs, [b]);
    let pieces = piece_spans(&path).len();
    assert!(pieces >= 3, "the project's own cut size stays: {pieces} pieces");
    assert_eq!([a, c].map(|r| notes(&store, r)), whole);
    let d = bulk(&store, 4);
    let of_d = notes(&store, d);
    assert_eq!(store.compact_runs(&[a]).expect("compacted").runs, [a]);
    assert_eq!([c, d].map(|r| notes(&store, r)), [whole[1].clone(), of_d.clone()]);
    store.close().expect("close");
    assert_whole(&path);
    let store = open(&path);
    assert_eq!([c, d].map(|r| notes(&store, r)), [whole[1].clone(), of_d]);
}

crate::common::on_both_layouts! {
/// A reader opened before the compact reads the file it opened, what it never read before too; a run it holds is refused.
fn a_reader_held_over_a_compact_reads_the_old_file() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = kept(1 << 30);
    let [a, b, c] = [1, 2, 3].map(|seed| write(&store, seed));
    // the reads before the compact need a series' last summary block, which a cut places
    store.cut().expect("cut");
    let whole = [reads(&store, b), reads(&store, c)];
    spilled(&store, &path);
    let (of_b, mut of_c) = (store.read_run(b).expect("reader"), store.read_run(c).expect("reader"));
    let held = store.compact_runs(&[b]);
    assert!(matches!(held, Err(StoreError::Runs(RunRefused::Held { run })) if run == b), "{held:?}");
    store.compact_runs(&[a]).expect("compacted");
    // nothing kept: each read goes to the file
    store.cache().set_budget(0);
    store.cache().set_times_budget(0);
    assert_eq!([reads_of(&of_b), reads_of(&of_c)], whole, "read in the old file");
    assert_eq!([reads(&store, b), reads(&store, c)], whole, "read in the new one");
    let mut w = begin_as(&store, 7);
    push(&mut w, 0..500).expect("push");
    w.close(CloseAs::Closed).expect("close");
    drop(of_b);
    store.compact_runs(&[b]).expect("let go of");
    let found = of_c.events.refresh().expect("refreshed");
    assert!(found.tracks.is_empty() && !found.reopened, "no piece of another file joins those it holds");
    assert_eq!(reads_of(&of_c), whole[1], "over a second compact too");
    store.close().expect("close");
    assert_eq!(reads_of(&of_c), whole[1], "and once the store closed");
    assert_whole(&path);
}
}

crate::common::on_both_layouts! {
/// A store with no file is refused by name, whatever is asked; one that spilled refuses a run by the names a store of a file
/// gives, its file unchanged.
fn a_store_in_memory_is_refused_and_a_spilled_one_refuses_by_name() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = kept(1 << 30);
    let (a, b) = (write(&store, 1), write(&store, 2));
    store.delete_run(a).expect("hidden");
    let in_memory = |r: Result<(), StoreError>| assert!(matches!(r, Err(StoreError::Refused(Refused::InMemory { .. }))), "{r:?}");
    let state = store.project().state();
    in_memory(store.compact().map(drop));
    in_memory(store.compact_runs(&[a]).map(drop));
    in_memory(store.bytes_of_compact_runs(&[a]).map(drop));
    assert_eq!(store.project().state(), state, "nothing written");

    store.spill(&path).expect("spill");
    store.set_current(b).expect("shown");
    store.project().flush().expect("flush");
    let before = std::fs::read(&path).expect("the file");
    let unknown = RunId { record: [9; 16], nonce: 3 };
    for run in [b, unknown] {
        for refused in [
            store.compact_runs(&[a, run]).map(drop),
            store.bytes_of_compact_runs(&[a, run]).map(drop),
        ] {
            match refused {
                Err(StoreError::Runs(RunRefused::Needed { run, why: RunNeeded::Shown })) if run == b => {}
                Err(StoreError::Runs(RunRefused::NotFound { run })) if run == unknown => {}
                other => panic!("{run:?}: {other:?}"),
            }
        }
    }
    assert_eq!(store.compact_runs(&[]).expect("nothing asked").runs, []);
    assert_eq!(std::fs::read(&path).expect("the file"), before, "not a byte changed");
}
}

crate::common::on_both_layouts! {
/// What was written last lies in the writer, not yet in the file, when the compact begins: it is in the copy. So is what the
/// spill had in memory alone.
fn what_is_not_in_the_file_yet_is_in_the_copy() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = kept(1 << 30);
    let a = write(&store, 1);
    store.spill(&path).expect("spill");
    // no flush after any of these
    let b = bulk(&store, 2);
    let mut w = begin_as(&store, 7);
    let short = w.id();
    push(&mut w, 0..3).expect("push");
    w.close(CloseAs::Closed).expect("close");
    store.set_current(b).expect("shown");
    store.delete_run(a).expect("hidden");
    store.compact_runs(&[a]).expect("compacted");
    let whole = notes(&store, b);
    let state = store.project().state();
    store.close().expect("close");
    let store = open(&path);
    assert_eq!(store.project().state(), state);
    assert_eq!((notes(&store, b), starts_of(&store, short)), (whole, crate::spill::expected(3)));
}
}

crate::common::on_both_layouts! {
/// An unsaved run is in memory of its own: a compact neither writes nor loses anything of it, written or closed.
fn an_unsaved_run_stays_as_it_is() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = kept(1 << 30);
    let a = write(&store, 1);
    let mut w = crate::unsaved::begin(&store, 3, Storage::unsaved());
    let run = w.id();
    let starts: Vec<i64> = (0..40).map(|i| i * 3).collect();
    crate::unsaved::push(&mut w, starts.clone(), 8);
    w.close(CloseAs::Closed).expect("close");
    store.spill(&path).expect("spill");
    let unsaved = store.compact_runs(&[run]);
    assert!(matches!(unsaved, Err(StoreError::Runs(RunRefused::Unsaved { run: r })) if r == run), "{unsaved:?}");
    store.compact_runs(&[a]).expect("compacted");
    assert!(store.is_unsaved(run));
    assert_eq!(crate::unsaved::shown(&store).0, starts);
}
}

/// A store that dropped its oldest pieces before it spilled has no first entries: it is compacted, and told why its state can't
/// be held against them, or refused where the options say so.
#[test]
fn a_store_that_dropped_pieces_is_told_unsure_or_refused() {
    for unsure_state in [UnsureState::GoOn, UnsureState::Refuse] {
        let root = tempfile::tempdir().expect("scratch");
        let path = project_path(root.path());
        let options = StoreOptions { unsure_state, ..StoreOptions::deterministic() };
        let store = Store::memory(options, MemoryBound::dropping(MEMORY_BYTES_MIN)).expect("memory");
        let mut w = begin(&store);
        let long = w.id();
        let mut pushed = 0;
        while store.memory_held().expect("in memory").expect("held").dropped_pieces < 3 {
            push(&mut w, pushed..pushed + 100).expect("push");
            pushed += 100;
        }
        w.close(CloseAs::Closed).expect("close");
        let mut w = begin_as(&store, 7);
        let named = w.id();
        push(&mut w, 0..500).expect("push");
        w.close(CloseAs::Closed).expect("close");
        store.spill(&path).expect("spill");
        store.project().flush().expect("flush");
        let (starts, before) = (starts_of(&store, long), std::fs::read(&path).expect("the file"));
        assert!(!starts.is_empty() && starts[0] > 0, "its first items were dropped");
        let done = store.compact_runs(&[named]);
        if unsure_state == UnsureState::Refuse {
            assert!(matches!(done, Err(StoreError::State(_))), "{done:?}");
            assert_eq!(std::fs::read(&path).expect("the file"), before, "not a byte changed");
        } else {
            let done = done.expect("compacted");
            assert_eq!(done.runs, [named]);
            assert!(!done.unsure.is_empty(), "told why");
        }
        assert_eq!(starts_of(&store, long), starts);
        store.close().expect("close");
        assert_eq!(starts_of(&open(&path), long), starts);
    }
}

crate::common::on_both_layouts! {
/// An undo and a redo after a compact step over what needs the removed run, and the older step is made.
fn an_older_step_is_undone_after_a_compact() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = kept(1 << 30);
    let (a, b) = (write(&store, 1), write(&store, 2));
    store.spill(&path).expect("spill");
    let hidden = |store: &Store, run: RunId| store.project().state().runs[&run].hidden;
    store.delete_run(b).expect("the older step");
    store.delete_run(a).expect("needs the run that goes");
    store.compact_runs(&[a]).expect("compacted");
    store.undo().expect("undo");
    assert!(!hidden(&store, b), "the older step was undone");
    // a save of the copy in between: a cut, and a spill to another name
    store.cut().expect("cut");
    store.redo().expect("redo");
    assert!(hidden(&store, b));
    let path = root.path().join("saved.wwt");
    store.spill(&path).expect("spill");
    store.undo().expect("undo");
    assert!(!hidden(&store, b), "undone after a save");
    store.close().expect("close");
    assert_whole(&path);
    let opened = open(&path);
    assert!(!hidden(&opened, b));
    opened.redo().expect("redo");
    assert!(hidden(&opened, b));
}
}

crate::common::on_both_layouts! {
/// Every place a kill can come at: the part file cut at each block, and the copy renamed. The file opens as the project before
/// the compact, or after it.
fn a_compact_of_a_spilled_store_killed_at_any_step_is_before_or_done() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = kept(1 << 30);
    let [a, b, c] = [1, 2, 3].map(|seed| write(&store, seed));
    store.cut().expect("cut");
    spilled(&store, &path);
    store.delete_run(b).expect("hidden, not named");
    let whole = [a, b, c].map(|r| reads(&store, r));
    store.project().flush().expect("flush");
    let before = std::fs::read(&path).expect("the file");
    store.compact_runs(&[a]).expect("compacted");
    let done = std::fs::read(&path).expect("the file");
    // the writer took the copy up again: what is in the file then is what a kill leaves
    drop(store);
    let closed = std::fs::read(&path).expect("the file");

    let assert_state = |scratch: &Path, gone: bool, what: &str| {
        let store = open(&project_path(scratch));
        assert!(!eventfull_store::layout::compact_part(&project_path(scratch)).exists(), "{what}: no part file");
        let state = store.project().state();
        let of = |r: RunId| (state.runs[&r].hidden, state.runs[&r].removed);
        assert_eq!([of(a), of(b), of(c)], [(gone, gone), (true, false), (false, false)], "{what}");
        store.restore_run(b).expect("restored");
        for (run, whole) in [a, b, c].into_iter().zip(&whole).skip(usize::from(gone)) {
            assert_eq!(&reads(&store, run), whole, "{what}");
        }
    };
    let ends = boundaries(&done).into_iter().flat_map(|e| [e, e + 7]).filter(|c| *c < done.len());
    let cuts: Vec<usize> = ends.chain([done.len()]).collect();
    assert!(cuts.len() > 8, "the copy takes blocks: {cuts:?}");
    for cut in cuts {
        let scratch = tempfile::tempdir().expect("scratch");
        lay_out(scratch.path(), &before, Some(&done[..cut]), &BTreeMap::new(), &[]);
        assert_state(scratch.path(), false, &format!("part file cut at {cut}"));
    }
    for (file, what) in [(&done, "renamed"), (&closed, "closed")] {
        let scratch = tempfile::tempdir().expect("scratch");
        lay_out(scratch.path(), file, None, &BTreeMap::new(), &[]);
        assert_state(scratch.path(), true, what);
    }
}
}

const ROLE: &str = "EVENTFULL_TEST_COMPACT_SPILLED";

/// Spills two runs, compacts the first away, then writes a third.
#[test]
#[ignore = "the child of a two-process test; does nothing when run alone"]
fn killed_child() {
    use std::io::{BufRead as _, Write as _};
    let Some(path) = std::env::var_os(ROLE) else { return };
    let store = kept(1 << 30);
    let (a, _) = (bulk(&store, 1), write(&store, 2));
    store.cut().expect("cut");
    store.spill(Path::new(&path)).expect("spill");
    store.project().sync().expect("sync");
    writeln!(std::io::stdout(), "ready").expect("stdout");
    std::io::stdin().lock().read_line(&mut String::new()).expect("stdin");
    store.compact_runs(&[a]).expect("compacted");
    bulk(&store, 3);
    store.project().flush().expect("flush");
    writeln!(std::io::stdout(), "done").expect("stdout");
    std::io::stdin().lock().read_line(&mut String::new()).expect("stdin");
}

crate::common::on_both_layouts! {
/// A process killed while it compacts its spilled store, or once it wrote on after: the file opens as one of the two.
fn a_killed_process_leaves_the_spilled_file_before_or_done() {
    use std::io::Write as _;
    let whole = {
        let store = kept(1 << 30);
        let (a, b, c) = (bulk(&store, 1), write(&store, 2), bulk(&store, 3));
        store.cut().expect("cut");
        ((a, notes(&store, a)), (b, reads(&store, b)), (c, notes(&store, c)))
    };
    let ((a, of_a), (b, of_b), (c, of_c)) = &whole;
    for wait_done in [false, true] {
        let root = tempfile::tempdir().expect("scratch");
        let path = project_path(root.path());
        let (mut child, mut stdin, mut lines) = crate::procs::spawn_child("compact_spilled::killed_child", (ROLE, &path));
        let first = std::fs::metadata(&path).expect("the file").len();
        writeln!(stdin, "go").expect("stdin");
        if wait_done {
            assert_eq!(lines.next().expect("an answer").expect("stdout"), "done");
        } else {
            // whichever step it is at: every one is a good place to die
            let part = eventfull_store::layout::compact_part(&path);
            while !part.exists() && std::fs::metadata(&path).is_ok_and(|m| m.len() >= first) {
                std::thread::yield_now();
            }
        }
        child.kill().expect("killed");
        child.wait().expect("gone");
        let store = open(&path);
        let run = store.project().state().runs[a].clone();
        assert_eq!(run.hidden, run.removed, "both or none");
        assert!(run.removed || !wait_done);
        if !run.removed {
            assert_eq!(&notes(&store, *a), of_a);
        }
        assert_eq!(&reads(&store, *b), of_b);
        if wait_done {
            assert_eq!(&notes(&store, *c), of_c, "written into the copy");
        }
        assert!(!eventfull_store::layout::compact_part(&path).exists(), "no part file");
        drop(store);
        assert_whole(&path);
    }
}
}

crate::common::on_both_layouts! {
/// Spills and compacts asked at once take turns: whichever comes first, nothing is lost.
fn spills_and_compacts_at_once_take_turns() {
    let root = tempfile::tempdir().expect("scratch");
    let store = kept(1 << 30);
    let stay = write(&store, 1);
    store.cut().expect("cut");
    let whole = reads(&store, stay);
    let go: Vec<RunId> = (2..8).map(|seed| write(&store, seed)).collect();
    store.spill(&root.path().join("0.wwt")).expect("spill");
    std::thread::scope(|s| {
        s.spawn(|| {
            for n in 1..8 {
                store.spill(&root.path().join(format!("{n}.wwt"))).expect("spill");
            }
        });
        for run in &go {
            assert_eq!(store.compact_runs(&[*run]).expect("compacted").runs, [*run]);
        }
    });
    assert_eq!(reads(&store, stay), whole);
    let path = store.spilled_to().expect("spilled");
    assert_eq!(path, root.path().join("7.wwt"));
    let files = std::fs::read_dir(root.path()).expect("the folder").count();
    assert_eq!(files, 1, "no other file is left");
    store.close().expect("close");
    assert_whole(&path);
    assert_eq!(reads(&open(&path), stay), whole);
}
}

crate::common::on_both_layouts! {
/// [Store::compact] of every hidden run does the same in a spilled store.
fn every_hidden_run_goes_from_a_spilled_store() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = kept(1 << 30);
    let [a, b, c] = [1, 2, 3].map(|seed| write(&store, seed));
    spilled(&store, &path);
    let whole = reads(&store, c);
    for run in [a, b] {
        store.delete_run(run).expect("hidden");
    }
    let mut gone = vec![a, b];
    gone.sort();
    assert_eq!(store.compact().expect("compacted").runs, gone);
    assert_eq!(store.compact().expect("nothing left").runs, []);
    assert_eq!(reads(&store, c), whole);
    store.close().expect("close");
    assert_whole(&path);
}
}
