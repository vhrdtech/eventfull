//! Undo and redo by kind over a file (CORE-239): each choice and its refusals, with the project closed and opened between.

use std::path::Path;

use eventfull_core::{
    Actor, ActorId, CallOwned, CutOwned, EditPathsOwned, EntryRef, EventsDef, PathEditOwned, PathValueOwned, ProjectState, Reach, Refusal,
    Stretch, Undo, UndoKind, UndoKinds,
};
use eventfull_datagen::Rng;
use eventfull_store::check::{Verdict, check};
use eventfull_store::describe::track_def_id;
use eventfull_store::{
    CallHook, Change, CloseAs, HookVerdict, ProjectFile, ProjectOptions, Refused, RunOptions, RunWriter, Store, StoreError, StoreOptions,
};
use eventfull_time::Tick;

use crate::common::{HOST, clock, project_path, run_record, track};
use crate::common_paths::{open, put, remove, value};

const ME: Actor = Actor { id: ActorId(1), session: 1 };
const OTHER: Actor = Actor { id: ActorId(2), session: 2 };
const DATA: &str = "data/gain";
const SETTING: &str = "settings/plot";
const NONE: UndoKinds = UndoKinds::NONE;

fn settings() -> UndoKinds {
    UndoKind::Settings.into()
}

/// The store of the project at `path`, closed and opened again.
fn reopened(store: Store, path: &Path) -> Store {
    drop(store);
    open(path)
}

fn put_as(store: &Store, actor: Actor, path: &str, n: u8) -> EntryRef {
    store.edit_paths_as(actor, vec![put(path, value(n))]).expect("put")
}

/// What is at [DATA] and at [SETTING].
fn both(store: &Store) -> (Option<PathValueOwned>, Option<PathValueOwned>) {
    (store.path_value(DATA), store.path_value(SETTING))
}

fn assert_whole(path: &Path) {
    let checked = check(path, &StoreOptions::deterministic()).expect("checked");
    assert_eq!(checked.verdict(), Verdict::Whole, "{checked:?}");
}

#[test]
fn an_undo_and_a_redo_step_over_a_setting_across_an_open() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let data = put_as(&store, ME, DATA, 1);
    let setting = put_as(&store, ME, SETTING, 2);
    let store = reopened(store, &path);

    let next = store.undo_next_by(ME, settings()).expect("an undo");
    assert_eq!((next.edit, &next.stepped_over), (data, &vec![setting]));
    let undone = store.undo_by(ME, settings()).expect("undone");
    assert_eq!((undone.edit, &undone.stepped_over), (data, &vec![setting]), "as was told before");
    assert_eq!(both(&store), (None, Some(value(2))));

    let later = put_as(&store, ME, SETTING, 3);
    let store = reopened(store, &path);
    assert_eq!(store.redo_next_by(ME, NONE), None, "with an empty list the later edit ends redo");
    assert!(matches!(store.redo_by(ME, NONE), Err(StoreError::Refused(Refused::NothingToRedo))));
    let next = store.redo_next_by(ME, settings()).expect("a redo");
    let redone = store.redo_by(ME, settings()).expect("redone");
    assert_eq!((next.edit, next.stepped_over), (data, vec![later]));
    assert_eq!((redone.edit, redone.stepped_over), (data, vec![later]));
    assert_ne!(redone.at, undone.at, "an entry of its own");
    let store = reopened(store, &path);
    assert_eq!(both(&store), (Some(value(1)), Some(value(3))));
    drop(store);
    assert_whole(&path);
}

#[test]
fn an_empty_list_undoes_and_redoes_in_the_order_without_one() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let mut store = open(&path);
    let edits = [
        put_as(&store, ME, DATA, 1),
        put_as(&store, ME, SETTING, 2),
        put_as(&store, ME, DATA, 3),
    ];
    for edit in edits.iter().rev() {
        assert_eq!(store.undo_next_by(ME, NONE).map(|s| s.call), store.project().undo_next_of(ME));
        let undone = store.undo_by(ME, NONE).expect("undone");
        assert_eq!((undone.edit, undone.stepped_over.len()), (*edit, 0));
        store = reopened(store, &path);
    }
    assert_eq!(both(&store), (None, None));
    assert!(matches!(store.undo_by(ME, NONE), Err(StoreError::Refused(Refused::NothingToUndo))));
    for edit in &edits {
        assert_eq!(store.redo_next_by(ME, NONE).map(|s| s.call), store.project().redo_next_of(ME));
        let redone = store.redo_by(ME, NONE).expect("redone");
        assert_eq!((redone.edit, redone.stepped_over.len()), (*edit, 0));
        store = reopened(store, &path);
    }
    assert_eq!(both(&store), (Some(value(3)), Some(value(2))));
}

#[test]
fn an_entry_of_two_kinds_is_stepped_over_only_with_both_on_the_list() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    let first = put_as(&store, ME, "scripts/a", 1);
    let two = store.edit_paths_as(ME, vec![put(SETTING, value(2)), put(DATA, value(2))]).expect("put");
    assert_eq!(store.undo_next_by(ME, settings()).expect("an undo").edit, two);
    let list = [UndoKind::Settings, UndoKind::Data].into_iter().collect();
    let undone = store.undo_by(ME, list).expect("undone");
    assert_eq!((undone.edit, undone.stepped_over), (first, vec![two]));
    assert_eq!(both(&store), (Some(value(2)), Some(value(2))));
}

#[test]
fn a_refusal_names_the_entry_stepped_over_and_changes_nothing() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let two = store.edit_paths_as(ME, vec![put(SETTING, value(1)), put(DATA, value(1))]).expect("put");
    let setting = put_as(&store, ME, SETTING, 2);
    let store = reopened(store, &path);
    // the first entry of an open brings the one that tells of the open: a change of its own
    put_as(&store, OTHER, "scripts/a", 1);
    let mut sub = store.subscribe();
    sub.take();
    let state = store.project().state();
    let told = (store.path_versions(SETTING), store.undo_next_by(ME, NONE), store.redo_next_by(ME, NONE));
    let refused = store.undo_by(ME, settings());
    assert!(
        matches!(refused, Err(StoreError::Project(Refusal::ChangedSince { of, by })) if (of, by) == (two, setting)),
        "{refused:?}"
    );
    assert_eq!(store.project().state(), state);
    assert_eq!((store.path_versions(SETTING), store.undo_next_by(ME, NONE), store.redo_next_by(ME, NONE)), told);
    assert!(!sub.take().iter().any(|c| matches!(c, Change::Project { .. })), "a refusal wakes nobody");
    drop(sub);
    let store = reopened(store, &path);
    assert_eq!(store.project().state(), state);

    // once the later change is taken back it goes, and its redo is refused alike
    store.undo_by(ME, NONE).expect("the setting");
    let undone = store.undo_by(ME, settings()).expect("undone");
    assert_eq!((undone.edit, both(&store)), (two, (None, None)));
    let again = put_as(&store, ME, SETTING, 3);
    let store = reopened(store, &path);
    let refused = store.redo_by(ME, settings());
    assert!(
        matches!(refused, Err(StoreError::Project(Refusal::ChangedSince { of, by })) if (of, by) == (undone.at, again)),
        "{refused:?}"
    );
    assert_eq!(both(&store), (None, Some(value(3))));
}

#[test]
fn a_list_never_reaches_the_entries_of_another_actor() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    put_as(&store, OTHER, DATA, 1);
    put_as(&store, ME, SETTING, 2);
    put_as(&store, OTHER, "settings/theirs", 3);
    let store = reopened(store, &path);
    let state = store.project().state();
    let all: UndoKinds = UndoKind::ALL.into_iter().collect();
    for list in [all, settings()] {
        assert_eq!(store.undo_next_by(ME, list), None);
        assert!(matches!(store.undo_by(ME, list), Err(StoreError::Refused(Refused::NothingToUndo))));
        assert!(matches!(store.redo_by(ME, list), Err(StoreError::Refused(Refused::NothingToRedo))));
    }
    assert_eq!(store.project().state(), state);
    let undone = store.undo_by(ME, UndoKind::Data.into()).expect("the own one");
    assert!(undone.stepped_over.is_empty(), "theirs is not counted as stepped over");
    assert_eq!(both(&store), (Some(value(1)), None));
    assert_eq!(store.redo_next_by(OTHER, all), None);
}

#[test]
fn an_undo_and_a_redo_are_heard() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    put_as(&store, ME, DATA, 1);
    let mut sub = store.subscribe();
    sub.take();
    store.undo_by(ME, settings()).expect("undone");
    assert!(sub.take().iter().any(|c| matches!(c, Change::Project { .. })), "the undo is heard");
    store.redo_by(ME, settings()).expect("redone");
    assert!(sub.take().iter().any(|c| matches!(c, Change::Project { .. })), "the redo is heard");
}

#[test]
fn edits_after_a_cut_of_the_file_are_undone_and_redone() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    put_as(&store, ME, DATA, 1);
    store.cut().expect("cut");
    let data = put_as(&store, ME, DATA, 2);
    put_as(&store, ME, SETTING, 2);
    let mut store = reopened(store, &path);
    for _ in 0..2 {
        assert_eq!(store.undo_by(ME, settings()).expect("undone").edit, data);
        store = reopened(store, &path);
        assert_eq!(both(&store), (Some(value(1)), Some(value(2))), "the value from before the cut");
        assert_eq!(store.redo_by(ME, settings()).expect("redone").edit, data);
        store = reopened(store, &path);
        assert_eq!(both(&store), (Some(value(2)), Some(value(2))));
    }
    drop(store);
    assert_whole(&path);
}

/// A redo cuts a run's track again under a name of its own: the next undo, after an open too, takes that cut back.
#[test]
fn a_cut_redone_is_undone_again_across_opens() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let mut project = ProjectFile::create(&path, ProjectOptions::deterministic()).expect("created");
    let options = RunOptions { lineage: None, live_log: None, ..RunOptions::deterministic() };
    let mut w = RunWriter::begin_in(&project, &run_record(1), options).expect("begun");
    w.add_clock(&clock(HOST, "host")).expect("clock");
    let def = track(1, 1, "rx", "a", EventsDef::INSTANTS);
    let mut h = w.add_events_track(&def).expect("track");
    h.push(Tick(1), Tick(1), 0, b"x").expect("push");
    drop(h);
    let (run, id) = (w.id(), track_def_id(&def));
    w.close(CloseAs::Closed).expect("closed");

    let stretch = Stretch {
        track: id,
        reach: Reach { start: Tick(0), end: None },
        frontier: None,
    };
    let cut = CallOwned::Cut(CutOwned { run, stretches: vec![stretch], why: None });
    project.call_as(ME, cut).expect("cut");
    for (round, cut) in [true, false, true, false].into_iter().enumerate() {
        project.close().expect("closed");
        assert_whole(&path);
        project = ProjectFile::open(&path, ProjectOptions::deterministic()).expect("opened");
        let is_cut = project.state().removed(run, id, Tick(1), 0).is_some();
        assert_eq!(is_cut, cut, "round {round}");
        let made = if is_cut {
            project.undo_by(ME, settings())
        } else {
            project.redo_by(ME, settings())
        };
        made.unwrap_or_else(|e| panic!("round {round}: {e}"));
    }
}

/// An edit of paths made, and whether it is in force.
struct Edit {
    at: EntryRef,
    edits: Vec<PathEditOwned>,
    in_force: bool,
}

const NAMES: [&str; 5] = [DATA, SETTING, "settings/axis", "scripts/a", "files/a"];

/// What the edits in force left at `path`: what the newest of them that names it did.
fn left_at(log: &[Edit], path: &str) -> Option<PathValueOwned> {
    let newest = log
        .iter()
        .rev()
        .filter(|e| e.in_force)
        .find_map(|e| e.edits.iter().rev().find(|p| p.path() == Some(path)));
    match newest {
        Some(PathEditOwned::Put(p)) => Some(p.value.clone()),
        _ => None,
    }
}

/// A random edit of one or two paths; a removal only of what is there.
fn some_edit(store: &Store, rng: &mut Rng) -> Vec<PathEditOwned> {
    let mut below = |n: u64| usize::try_from(rng.next_u64() % n).expect("small");
    let (a, b) = (below(5), below(5));
    let n = u8::try_from(below(200)).expect("below 200");
    let mut edits = match NAMES.get(a) {
        Some(path) if below(4) == 0 && store.path_value(path).is_some() => vec![remove(path)],
        Some(path) => vec![put(path, value(n))],
        None => Vec::new(),
    };
    if a != b && below(3) == 0 {
        edits.extend(NAMES.get(b).map(|path| put(path, value(n))));
    }
    edits
}

/// After any edits, undos and redos of two actors under lists that change, the file holds what the edits in force left.
#[test]
fn the_file_holds_what_the_edits_in_force_left() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let mut store = open(&path);
    let mut rng = Rng::new(239);
    let mut log: Vec<Edit> = Vec::new();
    let (mut turned, mut changed_since) = (0, 0);
    for step in 0..600 {
        let actor = if rng.next_u64().is_multiple_of(3) { OTHER } else { ME };
        let kind = rng.next_u64() % 10;
        if kind < 4 {
            let edits = some_edit(&store, &mut rng);
            let at = store.edit_paths_as(actor, edits.clone()).expect("edited");
            log.push(Edit { at, edits, in_force: true });
        } else {
            let bits = rng.next_u64();
            let list = UndoKind::ALL
                .into_iter()
                .enumerate()
                .filter(|(i, _)| (bits >> i) & 1 == 1)
                .map(|(_, k)| k)
                .collect();
            let redo = kind > 6;
            let made = if redo {
                store.redo_by(actor, list)
            } else {
                store.undo_by(actor, list)
            };
            match made {
                Ok(undone) => {
                    let edit = log.iter_mut().find(|e| e.at == undone.edit).expect("an edit made here");
                    assert_eq!(edit.in_force, !redo, "step {step} turns it");
                    edit.in_force = redo;
                    turned += 1;
                }
                Err(StoreError::Project(Refusal::ChangedSince { .. })) => changed_since += 1,
                Err(StoreError::Refused(Refused::NothingToUndo | Refused::NothingToRedo)) => {}
                Err(e) => panic!("step {step}: {e}"),
            }
        }
        if step % 40 == 39 {
            store = reopened(store, &path);
        }
        for name in NAMES {
            assert_eq!(store.path_value(name), left_at(&log, name), "step {step}: {name}");
        }
    }
    assert!(turned > 50, "undos and redos were made: {turned}");
    assert!(changed_since > 5, "some were refused for a later change: {changed_since}");
    drop(store);
    assert_whole(&path);
}

/// A hook that makes `instead` of every undo.
struct Instead(CallOwned);

impl CallHook for Instead {
    fn check(&self, call: &CallOwned, _: Actor, _: &ProjectState) -> HookVerdict {
        match call {
            CallOwned::Undo(_) => HookVerdict::Adjust(Box::new(self.0.clone())),
            _ => HookVerdict::Accept,
        }
    }
}

/// What a hook made of an undo is what is told: the edit it took back, not the one chosen.
#[test]
fn an_undo_a_hook_adjusts_tells_what_was_made() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    let first = put_as(&store, ME, DATA, 1);
    put_as(&store, ME, "files/a", 2);
    put_as(&store, ME, SETTING, 3);
    let undo_first = CallOwned::Undo(Undo { of: first });
    let put_other = CallOwned::EditPaths(EditPathsOwned { edits: vec![put("files/b", value(4))] });
    store.project().set_hook(Some(std::sync::Arc::new(Instead(undo_first))));
    let undone = store.undo_by(ME, settings()).expect("undone");
    assert_eq!((undone.edit, undone.stepped_over), (first, Vec::new()));
    assert_eq!(store.path_value(DATA), None);
    store.project().set_hook(Some(std::sync::Arc::new(Instead(put_other))));
    let made = store.undo_by(ME, settings()).expect("made");
    assert_eq!((made.edit, made.stepped_over), (made.at, Vec::new()), "it takes nothing back");
}
