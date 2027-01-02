//! Needs (CORE-290): a project states what whoever reads it must understand. A host that does not know a need is refused
//! wherever it opens the project, and the needs stay with it for good, in every file made of it.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eventfull_core::{
    CallOwned, NEED_BYTES_MAX, NEEDS_MAX, NeedOwned, NeedRefusal, ProjectId, Refusal, RunId, UserRefusal, WIRE_OF_KEEP_RULES,
    WIRE_OF_NEEDS, reads_wire,
};
use eventfull_store::{
    Aborted, BankChain, CloseAs, Follow, GatherOptions, Gathered, KnownNeeds, MemoryBound, NeedsRefused, ProjectFile, ProjectLayout,
    ProjectOptions, Refused, RunOptions, Storage, Store, StoreError, StoreOptions,
};
use exact_units::Bytes;

use crate::common::project_path;
use crate::live::track_id;
use crate::overlay::write;

const FINE: &str = "fine-clocks";

/// Options of a host that knows `needs`, with project ids of their own.
fn knowing(needs: &[&str]) -> StoreOptions {
    let needs_known = KnownNeeds::named(needs.iter().copied());
    let project = ProjectOptions {
        deterministic: false,
        needs_known,
        ..ProjectOptions::deterministic()
    };
    StoreOptions::new(project)
}

/// Options of a host that knows [FINE], its project laid out and gathered as `change` says.
fn fine_with(change: impl FnOnce(&mut ProjectOptions)) -> StoreOptions {
    let mut options = knowing(&[FINE]);
    change(&mut options.project);
    options
}

/// The needs a refusal names, with the project it is of.
fn unknown<T>(result: Result<T, StoreError>) -> (ProjectId, Vec<String>) {
    match result.err().expect("refused") {
        StoreError::Needs(why) => match *why {
            NeedsRefused::Unknown { project, needs } => (project, needs),
            other @ NeedsRefused::NotListed { .. } => panic!("another refusal: {other}"),
        },
        other => panic!("not for its needs: {other}"),
    }
}

/// Every piece of the project at `path`, a file or a folder.
fn pieces(path: &Path) -> Vec<Vec<u8>> {
    if path.is_dir() {
        let files = ww_tape_fs::chain::piece_files(path).expect("the pieces");
        return files.iter().map(|f| std::fs::read(&f.path).expect("a piece")).collect();
    }
    crate::format::pieces(&std::fs::read(path).expect("the file"))
}

/// Whether the newest piece of the project at `path` is one a build before needs takes.
fn older_takes(path: &Path) -> bool {
    let newest = pieces(path).pop().expect("a piece");
    reads_wire(WIRE_OF_KEEP_RULES, crate::format::wire_of(&newest))
}

/// The project at `path` states [FINE]: refused by its version, by a host without the need to write and to read, and
/// taken by one that lists it.
#[track_caller]
fn assert_stated(path: &Path, options: &StoreOptions) {
    assert!(!older_takes(path), "its newest piece tells an older build");
    let mut without = options.clone();
    without.project.needs_known = KnownNeeds::default();
    // of the project itself or of one it references, whichever is opened first; its own are asked below
    let want = [FINE];
    assert_eq!(unknown(Store::open_read(path, without.clone(), Follow::OnRefresh)).1, want);
    assert_eq!(unknown(Store::open(path, without)).1, want);
    let store = Store::open(path, options.clone()).expect("a host that knows the need");
    assert_eq!(store.project().needs(), BTreeSet::from([FINE.to_owned()]));
    store.close().expect("closed");
}

/// A project at `path` that states [FINE] and holds one closed run, still open.
fn stated(path: &Path, options: &StoreOptions) -> (Store, RunId) {
    let store = Store::open(path, options.clone()).expect("made");
    store.require_need(FINE).expect("stated");
    let run = write(&store, 1, &[1, 2, 3]);
    store.put(run, &[track_id()], None, Aborted::Refuse).expect("put");
    (store, run)
}

/// A scratch folder and the path of a project in it.
fn scratch() -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    (root, path)
}

#[test]
fn an_older_build_opens_a_project_until_it_states_a_need() {
    let (_root, path) = scratch();
    let store = Store::open(&path, knowing(&[FINE])).expect("made");
    write(&store, 1, &[1, 2]);
    store.project().flush().expect("flushed");
    assert!(older_takes(&path));
    store.require_need(FINE).expect("stated");
    assert!(!older_takes(&path), "on the disk, with no flush");
    let newest = pieces(&path).pop().expect("a piece");
    assert_eq!(crate::format::wire_of(&newest), Some(WIRE_OF_NEEDS));
    store.close().expect("closed");
}

/// Knowing a need, and asking for one in vain, leaves the bytes as they are.
#[test]
fn a_project_that_states_no_need_keeps_its_bytes() {
    let bytes = |needs_known: KnownNeeds, ask: &[&str]| {
        let (_root, path) = scratch();
        let project = ProjectOptions { needs_known, ..ProjectOptions::deterministic() };
        let store = Store::open(&path, StoreOptions::new(project)).expect("made");
        for need in ask {
            store.require_need(need).expect_err("refused");
        }
        let run = write(&store, 1, &[1, 2, 3]);
        store.put(run, &[track_id()], None, Aborted::Refuse).expect("put");
        store.close().expect("closed");
        std::fs::read(&path).expect("the file")
    };
    let plain = bytes(KnownNeeds::default(), &[]);
    assert!(bytes(KnownNeeds::named([FINE]), &[]) == plain);
    assert!(bytes(KnownNeeds::All, &["Bad Name"]) == plain);
    assert!(bytes(KnownNeeds::default(), &[FINE]) == plain);
}

#[test]
fn a_need_stated_again_writes_nothing() {
    let (_root, path) = scratch();
    let store = Store::open(&path, knowing(&[FINE])).expect("made");
    store.require_need(FINE).expect("stated");
    let before = std::fs::read(&path).expect("the file");
    store.require_need(FINE).expect("again");
    assert!(std::fs::read(&path).expect("the file") == before);
    store.close().expect("closed");
}

/// A host states only what its own next open takes, by either call.
#[test]
fn a_need_the_host_does_not_list_is_not_stated() {
    let (_root, path) = scratch();
    let store = Store::open(&path, knowing(&["other"])).expect("made");
    let call = CallOwned::Need(NeedOwned { name: FINE.to_owned() });
    for refused in [store.require_need(FINE), store.project().call(call).map(|_| ())] {
        match refused {
            Err(StoreError::Needs(why)) => assert_eq!(*why, NeedsRefused::NotListed { need: FINE.to_owned() }),
            other => panic!("{other:?}"),
        }
    }
    assert!(store.project().needs().is_empty());
    store.close().expect("closed");
    Store::open(&path, knowing(&[])).expect("nothing was stated").close().expect("closed");
}

#[test]
fn needs_are_bounded_in_length_and_number() {
    let (_root, path) = scratch();
    let options = fine_with(|p| p.needs_known = KnownNeeds::All);
    let store = Store::open(&path, options).expect("made");
    let why = |need: &str| match store.require_need(need) {
        Err(StoreError::Project(Refusal::User(UserRefusal::Need(why)))) => why,
        other => panic!("{need:?}: {other:?}"),
    };
    for bad in ["", "Fine", "fine clocks", "é", &"a".repeat(NEED_BYTES_MAX + 1)] {
        assert_eq!(why(bad), NeedRefusal::BadName, "{bad:?}");
    }
    store.project().flush().expect("flushed");
    assert!(older_takes(&path), "a refused need raises nothing");
    for n in 0..NEEDS_MAX {
        store.require_need(&format!("need-{n}")).expect("there is room");
    }
    assert_eq!(why("one-more"), NeedRefusal::TooMany);
    store.require_need("need-0").expect("one held still passes");
    store.close().expect("closed");
}

#[test]
fn a_store_open_to_read_states_no_need() {
    let (_root, path) = scratch();
    stated(&path, &knowing(&[FINE])).0.close().expect("closed");
    let read = Store::open_read(&path, knowing(&[FINE, "other"]), Follow::OnRefresh).expect("read");
    for need in [FINE, "other"] {
        match read.require_need(need) {
            Err(StoreError::Refused(Refused::ReadOnly)) => {}
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(read.project().needs(), BTreeSet::from([FINE.to_owned()]), "it tells them");
}

/// An open to write that is refused changes no byte, also where a stopped writer left runs to recover.
#[test]
fn a_refused_open_leaves_the_file_as_it_was() {
    let (root, path) = scratch();
    let store = Store::open(&path, knowing(&[FINE])).expect("made");
    store.require_need(FINE).expect("stated");
    let run = crate::unsaved::begin(&store, 3, Storage::default());
    store.project().flush().expect("flushed");
    let stopped = root.path().join("stopped.wwt");
    std::fs::copy(&path, &stopped).expect("copied");
    let before = std::fs::read(&stopped).expect("the copy");
    unknown(Store::open(&stopped, knowing(&[])));
    assert!(std::fs::read(&stopped).expect("the copy") == before);
    drop(run);
}

#[test]
fn a_need_holds_after_a_close_and_an_undo() {
    let (_root, path) = scratch();
    let options = knowing(&[FINE]);
    let store = Store::open(&path, options.clone()).expect("made");
    store.require_need(FINE).expect("stated");
    assert!(store.undo().is_err(), "nothing to undo");
    store.close().expect("closed");
    assert_stated(&path, &options);
}

#[test]
fn a_need_holds_after_a_compact() {
    let (_root, path) = scratch();
    let options = knowing(&[FINE]);
    let (store, _) = stated(&path, &options);
    let gone = write(&store, 2, &[4, 5]);
    store.cut().expect("cut");
    store.delete_run(gone).expect("deleted");
    store.close().expect("closed");
    let store = Store::open(&path, options.clone()).expect("open");
    store.compact().expect("compacted");
    store.close().expect("closed");
    assert_stated(&path, &options);
}

/// An opening reads the newest piece alone once it is gathered: the needs are in it.
#[test]
fn a_need_holds_after_a_gather() {
    let (_root, path) = scratch();
    let options = fine_with(|p| p.gather = GatherOptions { bytes_min: Bytes::new(0), times_min: 0, ..Default::default() });
    let (store, _) = stated(&path, &options);
    store.cut().expect("cut");
    write(&store, 2, &[4, 5]);
    let closed = store.close_told().expect("closed");
    assert!(matches!(closed.gathered, Some(Ok(Gathered::Done))), "{closed:?}");
    assert_stated(&path, &options);
}

/// Pieces of a project in a folder: a new one states the need, and the first ones may go.
#[test]
fn a_need_holds_in_new_piece_files_and_after_a_trim() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p");
    let options = fine_with(|p| p.layout = ProjectLayout::Pieces);
    let store = Store::open(&path, options.clone()).expect("made");
    store.require_need(FINE).expect("stated");
    store.cut().expect("cut");
    store.cut().expect("cut");
    assert_eq!(store.project().trim(1).expect("trimmed").removed, 1);
    store.close().expect("closed");
    assert_stated(&path, &options);
    let joined = root.path().join("joined.wwt");
    Store::join_pieces(&path, &joined, options.clone()).expect("joined");
    assert_stated(&joined, &options);
}

/// Killed at every block from the need on: a run's first data is never there without the need.
#[test]
fn a_kill_leaves_no_data_without_the_need() {
    let (root, path) = scratch();
    let options = knowing(&[FINE]);
    let store = Store::open(&path, options.clone()).expect("made");
    store.require_need(FINE).expect("stated");
    let right_after = std::fs::metadata(&path).expect("the file").len();
    write(&store, 1, &[1, 2, 3]);
    store.project().flush().expect("flushed");
    let bytes = std::fs::read(&path).expect("the file");
    store.close().expect("closed");
    let cuts: Vec<usize> = crate::recover::boundaries(&bytes).into_iter().filter(|at| *at as u64 >= right_after).collect();
    assert_eq!(cuts.first().map(|at| *at as u64), Some(right_after), "a whole block ends where the call returned");
    for at in cuts {
        let killed = root.path().join(format!("killed-{at}.wwt"));
        std::fs::write(&killed, &bytes[..at]).expect("written");
        assert_stated(&killed, &options);
    }
}

#[test]
fn a_need_goes_into_every_copy() {
    let root = tempfile::tempdir().expect("scratch");
    let options = knowing(&[FINE]);
    let (lib, lib_run) = stated(&root.path().join("lib.wwt"), &options);
    let lib_id = lib.project().id();
    let copy = root.path().join("copy.wwt");
    lib.copy_runs(lib_id, &BTreeSet::from([lib_run]), &copy).expect("copied");
    assert_stated(&copy, &options);
    lib.close().expect("closed");

    let path = project_path(root.path());
    let (store, _) = stated(&path, &options);
    store.refer(lib_id, "lib.wwt", false).expect("referenced");
    store.put_from(lib_id, lib_run, &[track_id()], None, Aborted::Refuse).expect("put");
    let moved = root.path().join("moved/p.wwt");
    std::fs::create_dir(root.path().join("moved")).expect("a folder");
    store.transfer(&moved).expect("transferred");
    store.self_contain().expect("contained");
    store.close().expect("closed");
    for project in [&path, &moved] {
        assert_stated(project, &options);
        let held = eventfull_store::layout::ref_file(&eventfull_store::layout::files_dir(project), lib_id);
        if held.exists() {
            assert_stated(&held, &options);
        }
    }
    let contained = eventfull_store::layout::ref_file(&eventfull_store::layout::files_dir(&path), lib_id);
    assert!(contained.exists(), "the project holds its copy of the other");
}

/// A project in memory takes the need to the file it is spilled to, and to each file an unsaved run is saved in.
#[test]
fn a_need_stated_in_memory_goes_into_its_files() {
    let (_root, path) = scratch();
    let options = knowing(&[FINE]);
    let store = Store::memory(options.clone(), MemoryBound::keeping(1 << 30, 1 << 29)).expect("memory");
    let mut early = crate::unsaved::begin(&store, 2, Storage::unsaved());
    store.require_need(FINE).expect("stated");
    let mut late = crate::unsaved::begin(&store, 3, Storage::unsaved());
    for w in [&mut early, &mut late] {
        crate::unsaved::push(w, 0..8, 8);
    }
    store.spill(&path).expect("spilled");
    let runs = [early.id(), late.id()];
    for run in runs {
        store.save_run(run).expect("saved");
    }
    early.close(CloseAs::Closed).expect("closed");
    late.close(CloseAs::Closed).expect("closed");
    store.close().expect("closed");
    assert_stated(&path, &options);
    let files = eventfull_store::layout::files_dir(&path);
    for run in runs {
        assert_stated(&eventfull_store::layout::saved_run_file(&files, run), &options);
    }
}

/// A project without a need of its own is refused for one it references, whoever finds that.
#[test]
fn a_referenced_project_is_refused_for_its_needs() {
    let root = tempfile::tempdir().expect("scratch");
    let below = root.path().join("below.wwt");
    let knows = knowing(&[FINE]);
    stated(&below, &knows).0.close().expect("closed");
    let id = ProjectFile::read_id(&below).expect("its id");
    let read = || Arc::new(Store::open_read(&below, knows.clone(), Follow::OnRefresh).expect("the one below"));
    let path = project_path(root.path());
    Store::open_on(&path, knows.clone(), read()).expect("made on it").close().expect("closed");

    let want = (id, vec![FINE.to_owned()]);
    assert_eq!(unknown(Store::open(&path, knowing(&[]))), want);
    assert_eq!(unknown(Store::open_read(&path, knowing(&[]), Follow::OnRefresh)), want);
    // the store given was opened by another host's options
    assert_eq!(unknown(Store::open_on(&path, knowing(&[]), read())), want);
    Store::open(&path, knows).expect("known").close().expect("closed");
}

/// A reader of a project being written is refused from the refresh that meets the need on, and shows nothing after it.
#[test]
fn a_follower_stops_at_a_need_it_does_not_know() {
    for cut in [false, true] {
        let (_root, path) = scratch();
        let store = Store::open(&path, knowing(&[FINE])).expect("made");
        let first = write(&store, 1, &[1, 2]);
        store.project().flush().expect("flushed");
        let follows = |needs: &[&str]| Store::open_read(&path, knowing(needs), Follow::OnRefresh).expect("read");
        let (stays, refused) = (follows(&[FINE]), follows(&[]));
        store.require_need(FINE).expect("stated");
        let second = write(&store, 2, &[3, 4]);
        if cut {
            store.cut().expect("cut");
        }
        store.project().flush().expect("flushed");

        stays.refresh().expect("it knows the need");
        assert!(stays.run_state(second).is_some());
        for _ in 0..3 {
            assert_eq!(unknown(refused.refresh()), (store.project().id(), vec![FINE.to_owned()]), "cut: {cut}");
            assert!(refused.run_state(first).is_some(), "what it read stays");
            assert!(refused.run_state(second).is_none(), "nothing after the need");
        }
        store.close().expect("closed");
    }
}

/// A reader of a project refuses once one that it references states a need it does not know.
#[test]
fn a_follower_stops_at_a_need_of_a_referenced_project() {
    let root = tempfile::tempdir().expect("scratch");
    let below = root.path().join("below.wwt");
    let lib = Store::open(&below, knowing(&[FINE])).expect("made");
    write(&lib, 1, &[1, 2]);
    lib.project().flush().expect("flushed");
    let path = project_path(root.path());
    let on = Arc::new(Store::open_read(&below, knowing(&[]), Follow::OnRefresh).expect("the one below"));
    Store::open_on(&path, knowing(&[]), on).expect("made on it").close().expect("closed");
    let read = Store::open_read(&path, knowing(&[]), Follow::OnRefresh).expect("read");
    lib.require_need(FINE).expect("stated");
    let want = (lib.project().id(), vec![FINE.to_owned()]);
    assert_eq!(unknown(read.refresh_references()), want);
    lib.close().expect("closed");
}

/// A project with a need unknown here is refused as it gets referenced, by a writer and by a reader that follows.
#[test]
fn a_reference_made_to_a_project_with_an_unknown_need_is_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let below = root.path().join("below.wwt");
    let (lib, run) = stated(&below, &knowing(&[FINE]));
    let id = lib.project().id();
    lib.close().expect("closed");
    let want = (id, vec![FINE.to_owned()]);

    let path = project_path(root.path());
    let store = Store::open(&path, knowing(&[])).expect("made");
    assert_eq!(unknown(store.refer(id, "below.wwt", false)), want);
    store.close().expect("closed");

    let store = Store::open(&path, knowing(&[FINE])).expect("open");
    let read = Store::open_read(&path, knowing(&[]), Follow::OnRefresh).expect("read");
    store.refer(id, "below.wwt", false).expect("referenced");
    store.put_from(id, run, &[track_id()], None, Aborted::Refuse).expect("put");
    store.project().flush().expect("flushed");
    for _ in 0..2 {
        assert_eq!(unknown(read.refresh()), want);
        read.read_run(run).expect_err("no data of it is given");
    }
    store.close().expect("closed");
}

/// The version of a bank lives on as a need does: nothing makes a project's file new from its state alone.
#[test]
fn a_banks_version_holds_in_every_file_too() {
    let root = tempfile::tempdir().expect("scratch");
    let options = fine_with(|p| p.layout = ProjectLayout::Pieces);
    let path = root.path().join("p");
    let banked = |store: &Store| {
        let mut w = crate::banks::begin(store, RunOptions::deterministic());
        drop(crate::banks::bank(&mut w, 2, crate::banks::on(BankChain::Shared)));
        let run = w.id();
        w.close(CloseAs::Closed).expect("closed");
        store.delete_run(run).expect("removed");
    };
    let store = Store::open(&path, options.clone()).expect("made");
    banked(&store);
    store.cut().expect("cut");
    store.cut().expect("cut");
    assert_eq!(store.project().trim(1).expect("trimmed").removed, 1);
    store.close().expect("closed");
    let store = Store::open(&path, options.clone()).expect("open");
    store.cut().expect("cut");
    store.close().expect("closed");
    assert!(!older_takes(&path), "a trim");

    let memory = Store::memory(options, MemoryBound::keeping(1 << 30, 1 << 29)).expect("memory");
    banked(&memory);
    let spilled = project_path(root.path());
    memory.spill(&spilled).expect("spilled");
    assert!(!older_takes(&spilled), "a spill");
    memory.cut().expect("cut");
    memory.compact().expect("compacted");
    memory.close().expect("closed");
    assert!(!older_takes(&spilled), "a compact of it");
    let store = Store::open(&spilled, knowing(&[])).expect("open");
    let moved = root.path().join("moved.wwt");
    store.transfer(&moved).expect("transferred");
    assert!(!older_takes(&moved), "a transfer");
    let copy = root.path().join("copy.wwt");
    store.copy_runs(store.project().id(), &BTreeSet::new(), &copy).expect("copied");
    assert!(!older_takes(&copy), "a copy");
    store.close().expect("closed");
}

/// The check of a project's bytes shows no data, so it needs no list.
#[test]
fn a_check_takes_any_need() {
    let (_root, path) = scratch();
    let (store, _) = stated(&path, &knowing(&[FINE]));
    store.cut().expect("cut");
    store.close().expect("closed");
    let found = eventfull_store::check::check(&path, &knowing(&[])).expect("checked");
    assert_eq!(found.verdict(), eventfull_store::check::Verdict::Whole, "{found:?}");
}
