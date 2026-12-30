//! Undo, redo and revert over cuts (CORE-268): a project cut again and again offers and does what its twin does that is never
//! cut, in one file and in memory spilled to one; where entries can be gone, a cut ends undo as an open there does.

use std::path::Path;

use eventfull_core::{Actor, ActorId, CallOwned, EntryRef, Missing, PathValueOwned, Refusal, Revert, UndoKind, UndoKinds, UndoStep};
use eventfull_store::check::{Verdict, check};
use eventfull_store::{MEMORY_BYTES_MIN, MemoryBound, ProjectLayout, ProjectOptions, Refused, Store, StoreError, StoreOptions};

use crate::common::project_path;
use crate::common_paths::{open, put, remove, value};
use crate::spill::kept;

const ME: Actor = Actor { id: ActorId(1), session: 1 };
const DATA: &str = "data/gain";
const SETTING: &str = "settings/plot";
const NONE: UndoKinds = UndoKinds::NONE;

/// Edits of the person, a pause between two of them is where a project is cut: `settle` is called there. The entries made.
fn edited(store: &Store, mut settle: impl FnMut()) -> Vec<EntryRef> {
    let mut made = Vec::new();
    let mut edit = |edits| made.push(store.edit_paths_as(ME, edits).expect("edited"));
    edit(vec![put(DATA, value(1))]);
    edit(vec![put(SETTING, value(2))]);
    settle();
    edit(vec![put(DATA, value(3)), put("data/other", value(4))]);
    edit(vec![put(SETTING, value(5))]);
    settle();
    settle();
    edit(vec![remove(DATA)]);
    store.undo_as(ME).expect("the removal undone");
    store.undo_as(ME).expect("the setting undone");
    settle();
    made
}

/// What is at each path, and the steps offered: for each, the edit it is of and how many it steps over.
type Look = (Vec<(String, PathValueOwned)>, Vec<Option<(CallOwned, usize)>>);

fn look(store: &Store) -> Look {
    let told = |step: UndoStep| (store.project().call_of(step.edit).expect("an edit held"), step.stepped_over.len());
    let over = [NONE, UndoKind::Settings.into(), UndoKind::Data.into()];
    let steps = over.into_iter().flat_map(|over| [store.undo_next_by(ME, over), store.redo_next_by(ME, over)]);
    let paths = store.project().state().paths.into_iter();
    (paths.collect(), steps.map(|s| s.map(told)).collect())
}

/// Redo, undo and revert in `store` as in its `twin`, `settle` after each: both are alike all the way. `made` are the edits of each.
fn assert_walks_alike((store, made): (&Store, &[EntryRef]), (twin, twin_made): (&Store, &[EntryRef]), mut settle: impl FnMut()) {
    let settings = UndoKind::Settings.into();
    type Turn = fn(&Store, UndoKinds) -> Result<EntryRef, StoreError>;
    let undo: Turn = |s, over| s.undo_by(ME, over).map(|u| u.at);
    let redo: Turn = |s, over| s.redo_by(ME, over).map(|u| u.at);
    let turns = [
        (redo, NONE),
        (redo, NONE),
        (undo, settings),
        (redo, settings),
        (undo, NONE),
        (undo, NONE),
        (undo, NONE),
    ];
    assert_eq!(look(store), look(twin));
    for (n, (turn, over)) in turns.into_iter().enumerate() {
        turn(store, over).unwrap_or_else(|e| panic!("turn {n}: {e}"));
        turn(twin, over).expect("the twin's");
        settle();
        assert_eq!(look(store), look(twin), "after turn {n}");
    }
    // the first edit of all, from before every cut
    for (s, made) in [(store, made), (twin, twin_made)] {
        s.call_as(ME, CallOwned::Revert(Revert { of: made[1] })).expect("reverted");
    }
    assert_eq!(look(store), look(twin), "reverted");
    for (s, _) in [(store, made), (twin, twin_made)] {
        while s.undo_as(ME).is_ok() {}
    }
    assert_eq!(look(store), look(twin), "all undone");
}

fn assert_opens_alike(path: &Path, twin: &Store) {
    let store = open(path);
    assert_eq!(look(&store), look(twin), "opened again");
    drop(store);
    let checked = check(path, &StoreOptions::deterministic()).expect("checked");
    assert_eq!(checked.verdict(), Verdict::Whole, "{checked:?}");
}

#[test]
fn undo_and_redo_stay_over_the_cuts_of_a_file() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let (store, twin) = (open(&path), kept(MEMORY_BYTES_MIN));
    let cut = || store.cut().expect("cut");
    let made = edited(&store, cut);
    let twin_made = edited(&twin, || {});
    assert_walks_alike((&store, &made), (&twin, &twin_made), cut);
    drop(store);
    assert_opens_alike(&path, &twin);
}

/// As the person saves: each cut a spill or a cut after one.
#[test]
fn undo_and_redo_stay_over_the_spills_of_a_memory_project() {
    let root = tempfile::tempdir().expect("scratch");
    for bound in [
        MemoryBound::keeping(MEMORY_BYTES_MIN, MEMORY_BYTES_MIN / 2),
        MemoryBound::dropping(MEMORY_BYTES_MIN),
    ] {
        let dir = tempfile::tempdir_in(root.path()).expect("scratch");
        let store = Store::memory(StoreOptions::deterministic(), bound).expect("memory");
        let twin = kept(MEMORY_BYTES_MIN);
        let saves = std::cell::Cell::new(0u32);
        let path = |n: u32| dir.path().join(format!("{n}.wwt"));
        let save = || {
            let n = saves.get();
            if n.is_multiple_of(3) {
                store.spill(&path(n / 3)).expect("spilled");
            } else {
                store.cut().expect("cut");
            }
            saves.set(n + 1);
        };
        let made = edited(&store, save);
        let twin_made = edited(&twin, || {});
        assert_walks_alike((&store, &made), (&twin, &twin_made), save);
        store.close().expect("closed");
        assert_opens_alike(&path((saves.get() - 1) / 3), &twin);
    }
}

/// A project closed and opened starts from its slots: the entries before them are read once, and a cut lets go of none.
#[test]
fn a_cut_after_an_open_keeps_the_entries_before_it() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let gather = eventfull_store::GatherOptions {
        bytes_min: exact_units::Bytes::new(0),
        times_min: 0,
        ..Default::default()
    };
    let project = ProjectOptions { gather, ..ProjectOptions::deterministic() };
    let options = StoreOptions { project, ..StoreOptions::deterministic() };
    let store = Store::open(&path, options.clone()).expect("open");
    let made = edited(&store, || {});
    store.close().expect("gathered");
    for asks_first in [false, true] {
        let store = Store::open(&path, options.clone()).expect("open");
        if asks_first {
            assert!(store.undo_next_by(ME, NONE).is_some());
        }
        store.cut().expect("cut");
        assert_eq!(store.undo_next_by(ME, NONE).map(|s| s.edit), Some(made[2]));
        assert_eq!(store.redo_next_by(ME, NONE).map(|s| s.edit), Some(made[3]));
        store.undo_as(ME).expect("undone");
        store.redo_as(ME).expect("redone");
    }
}

/// Undo ended on purpose: nothing made before is undone, redone or reverted, later edits are, and an open offers all again.
#[test]
fn an_undo_ended_on_purpose_is_back_after_an_open() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let made = edited(&store, || {});
    let before = look(&store);
    store.end_undo().expect("ended");
    assert_eq!(look(&store), (before.0.clone(), vec![None; 6]));
    assert!(matches!(store.undo_as(ME), Err(StoreError::Refused(Refused::NothingToUndo))));
    assert!(matches!(store.redo_as(ME), Err(StoreError::Refused(Refused::NothingToRedo))));
    let reverted = store.call_as(ME, CallOwned::Revert(Revert { of: made[2] }));
    assert!(matches!(reverted, Err(StoreError::Project(Refusal::Missing(Missing::BeforeSnapshot(at)))) if at == made[2]));
    let later = store.edit_paths_as(ME, vec![put(SETTING, value(9))]).expect("edited");
    assert_eq!(store.undo_next_by(ME, NONE).map(|s| s.edit), Some(later));
    store.undo_as(ME).expect("undone");
    drop(store);
    let store = open(&path);
    assert_eq!(look(&store).0, before.0);
    assert_eq!(store.undo_next_by(ME, NONE).map(|s| s.edit), Some(made[2]));

    let reader = Store::open_read(&path, StoreOptions::deterministic(), eventfull_store::Follow::OnRefresh).expect("open to read");
    assert!(matches!(reader.end_undo(), Err(StoreError::Refused(Refused::ReadOnly))));
}

/// A trim takes entries from a folder, and a bound from memory: a cut there ends undo, so that no entry names one that is gone.
#[test]
fn a_cut_ends_undo_where_entries_can_be_gone() {
    let root = tempfile::tempdir().expect("scratch");
    let project = ProjectOptions { layout: ProjectLayout::Pieces, ..ProjectOptions::deterministic() };
    let folder = Store::open(&root.path().join("p"), StoreOptions { project, ..StoreOptions::deterministic() }).expect("open");
    let memory = Store::memory(StoreOptions::deterministic(), MemoryBound::dropping(MEMORY_BYTES_MIN)).expect("memory");
    for store in [folder, memory] {
        edited(&store, || {});
        store.cut().expect("cut");
        assert_eq!(look(&store).1, vec![None; 6]);
    }
}
