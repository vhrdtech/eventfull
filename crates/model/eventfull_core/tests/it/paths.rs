//! Paths of a project (CORE-236): several changed by one entry, all or none; their versions; what holds the runs and
//! bytes they name; the wire version their file states.

use eventfull_core::*;

use crate::entries::{ACTOR, PROJECT};
use crate::model::{assert_same, begun};
use crate::round_trip::{run, typed};

/// A typed value told apart by `n`, which names `runs`.
pub(crate) fn typed_value(n: u8, runs: Vec<RunId>) -> PathValueOwned {
    PathValueOwned {
        content: PathContentOwned::Typed(typed("Marker", vec![n])),
        runs,
        blobs: Vec::new(),
    }
}

pub(crate) fn put(path: &str, n: u8) -> PathEditOwned {
    put_value(path, typed_value(n, Vec::new()))
}

fn put_value(path: &str, value: PathValueOwned) -> PathEditOwned {
    PathEditOwned::Put(PutPathOwned { path: path.into(), value, moved_from: None })
}

pub(crate) fn remove(path: &str) -> PathEditOwned {
    PathEditOwned::Remove(RemovePathOwned { path: path.into() })
}

pub(crate) fn edit(edits: Vec<PathEditOwned>) -> CallOwned {
    CallOwned::EditPaths(EditPathsOwned { edits })
}

fn rename(from: &str, to: &str, n: u8) -> CallOwned {
    let put = PutPathOwned {
        path: to.into(),
        value: typed_value(n, Vec::new()),
        moved_from: Some(from.into()),
    };
    edit(vec![PathEditOwned::Put(put), remove(from)])
}

fn apply(m: &mut ProjectModel, call: &CallOwned) -> EntryRef {
    m.apply(Tick(0), ACTOR, call).unwrap_or_else(|r| panic!("{call:?} refused: {r:?}")).0
}

fn fault(m: &mut ProjectModel, edits: Vec<PathEditOwned>) -> (u32, PathFault) {
    let before = m.state.clone();
    let refused = m.apply(Tick(0), ACTOR, &edit(edits)).expect_err("refused");
    assert_same(&before, &m.state, "a refused edit changes nothing");
    match refused {
        Refusal::User(UserRefusal::Path(p)) => (p.edit, p.why),
        r => panic!("refused as {r:?}"),
    }
}

fn blob(n: u8) -> BlobRef {
    BlobRef { hash: ContentHash([n; 32]), len: 10 }
}

fn of_blob(n: u8) -> PathValueOwned {
    PathValueOwned {
        content: PathContentOwned::Blob(PathBlobOwned { blob: blob(n), media_type: None }),
        runs: Vec::new(),
        blobs: Vec::new(),
    }
}

#[test]
fn one_entry_changes_several_paths_and_one_undo_takes_it_back() {
    let mut m = ProjectModel::new(PROJECT);
    apply(&mut m, &edit(vec![put("files/a", 1), put("data/b", 2)]));
    let before = m.state.clone();
    apply(&mut m, &edit(vec![put("files/a", 3), remove("data/b"), put("scripts/c", 4)]));
    let names: Vec<_> = m.state.paths.keys().map(String::as_str).collect();
    assert_eq!(names, ["files/a", "scripts/c"]);
    let undo = m.undo_next(ACTOR.id).expect("an edit to undo");
    apply(&mut m, &undo);
    assert_same(&before, &m.state, "after the undo");
}

#[test]
fn a_path_that_breaks_a_rule_is_refused_by_its_edit() {
    let mut m = ProjectModel::new(PROJECT);
    let cases = [
        ("a", PathFault::NoRoot),
        ("files", PathFault::NoRoot),
        ("File/a", PathFault::NoRoot),
        ("/files/a", PathFault::NoRoot),
        ("files/", PathFault::BadPart),
        ("files//a", PathFault::BadPart),
        ("files/../a", PathFault::BadPart),
        ("files/./a", PathFault::BadPart),
        ("files/a\nb", PathFault::BadPart),
    ];
    for (path, why) in cases {
        assert_eq!(fault(&mut m, vec![put("files/good", 1), put(path, 2)]), (1, why), "{path:?}");
    }
    let longest = format!("files/{}", "x".repeat(PATH_BYTES_MAX - 6));
    assert_eq!(fault(&mut m, vec![put(&format!("{longest}x"), 1)]), (0, PathFault::TooLong));
    apply(&mut m, &edit(vec![put(&longest, 1), put("files/ä b", 1)]));
    assert_eq!(fault(&mut m, vec![put("files/a", 1), remove("files/a")]), (1, PathFault::Twice));
    assert_eq!(fault(&mut m, vec![remove("files/a")]), (0, PathFault::NotThere));
}

#[test]
fn a_value_above_a_limit_is_refused() {
    let mut m = ProjectModel::new(PROJECT);
    let of_len = |len: usize| PathValueOwned {
        content: PathContentOwned::Typed(typed("Marker", vec![0; len])),
        ..typed_value(0, Vec::new())
    };
    assert_eq!(
        fault(&mut m, vec![put_value("files/a", of_len(PATH_VALUE_BYTES_MAX + 1))]),
        (0, PathFault::ValueBytes)
    );
    let fit = PATH_EDIT_BYTES_MAX / PATH_VALUE_BYTES_MAX;
    let many = |count: usize| {
        (0..count)
            .map(|n| put_value(&format!("files/{n}"), of_len(PATH_VALUE_BYTES_MAX)))
            .collect::<Vec<_>>()
    };
    assert_eq!(fault(&mut m, many(fit + 1)), (u32::try_from(fit).expect("small"), PathFault::ValueBytes));
    apply(&mut m, &edit(many(fit)));
    let named = PathValueOwned { runs: vec![run(1); PATH_NAMED_MAX + 1], ..of_len(0) };
    assert_eq!(fault(&mut m, vec![put_value("files/a", named)]), (0, PathFault::Named));
    let media_type = Some("x".repeat(MEDIA_TYPE_BYTES_MAX + 1));
    let media = PathValueOwned {
        content: PathContentOwned::Blob(PathBlobOwned { blob: blob(1), media_type }),
        ..of_len(0)
    };
    assert_eq!(fault(&mut m, vec![put_value("files/a", media)]), (0, PathFault::MediaType));
    let edits = (0..=EDIT_PATHS_MAX).map(|n| put(&format!("files/{n}"), 1)).collect();
    assert_eq!(m.apply(Tick(0), ACTOR, &edit(edits)).expect_err("too many"), Refusal::TooMany);
}

#[test]
fn a_rename_leads_to_the_versions_before_it() {
    let mut m = ProjectModel::new(PROJECT);
    let first = apply(&mut m, &edit(vec![put("data/a", 1)]));
    let second = apply(&mut m, &edit(vec![put("data/a", 2)]));
    let moved = apply(&mut m, &rename("data/a", "data/b", 2));
    let of = |m: &ProjectModel, path: &str| m.path_versions(path).map(|v| (v.by.at, v.value.cloned())).collect::<Vec<_>>();
    let value = |n| Some(typed_value(n, Vec::new()));
    assert_eq!(of(&m, "data/a"), [(first, value(1)), (second, value(2)), (moved, None)]);
    assert_eq!(of(&m, "data/b"), [(moved, value(2))]);
    assert_eq!(m.path_versions("data/b").next().and_then(|v| v.moved_from), Some("data/a"));
    let not_removed = PutPathOwned {
        path: "data/c".into(),
        value: typed_value(2, Vec::new()),
        moved_from: Some("data/b".into()),
    };
    assert_eq!(fault(&mut m, vec![PathEditOwned::Put(not_removed)]), (0, PathFault::NotMoved));
    let undo = m.undo_next(ACTOR.id).expect("an edit to undo");
    apply(&mut m, &undo);
    assert_eq!(of(&m, "data/a"), [(first, value(1)), (second, value(2))], "an undone version is none");
    assert_eq!(of(&m, "data/b"), []);
}

#[test]
fn an_undo_under_a_later_change_of_the_path_names_it() {
    let mut m = ProjectModel::new(PROJECT);
    let of = apply(&mut m, &edit(vec![put("files/a", 1), put("files/b", 1)]));
    apply(&mut m, &edit(vec![put("files/c", 1)]));
    let by = apply(&mut m, &edit(vec![put("files/b", 2)]));
    let refused = m.apply(Tick(0), ACTOR, &CallOwned::Undo(Undo { of })).expect_err("changed since");
    assert_eq!(refused, Refusal::ChangedSince { of, by });
}

#[test]
fn a_run_a_path_names_is_not_deleted() {
    let mut m = begun();
    let of = apply(&mut m, &edit(vec![put_value("data/a", typed_value(1, vec![run(1)]))]));
    let delete = CallOwned::DeleteRun(RunOnly { run: run(1) });
    assert_eq!(m.apply(Tick(0), ACTOR, &delete).expect_err("in use"), Refusal::Shown { run: run(1) });
    assert_eq!(m.paths_of_run(run(1)).collect::<Vec<_>>(), ["data/a"]);
    apply(&mut m, &CallOwned::Undo(Undo { of }));
    apply(&mut m, &delete);
    let again = edit(vec![put_value("data/a", typed_value(1, vec![run(1)]))]);
    assert_eq!(m.apply(Tick(0), ACTOR, &again).expect_err("hidden"), Refusal::Hidden { run: run(1) });
}

#[test]
fn a_value_names_only_runs_and_bytes_the_project_holds_or_those_it_named() {
    let mut m = begun();
    let of_run = |n: u8| edit(vec![put_value("data/a", typed_value(1, vec![run(n)]))]);
    assert_eq!(m.check_attachments(&of_run(1)), Ok(()));
    assert_eq!(m.check_attachments(&of_run(9)), Err(Refusal::Missing(Missing::Run(run(9)))));
    let file = edit(vec![put_value("files/a", of_blob(1))]);
    assert_eq!(m.check_attachments(&file), Err(Refusal::Missing(Missing::Blob(blob(1)))));
    apply(&mut m, &CallOwned::PutBlob(StoredBlob { blob: blob(1), value: 0, parts: 2 }));
    assert_eq!(m.check_attachments(&file), Ok(()));
    apply(&mut m, &file);
    apply(&mut m, &CallOwned::DropBlobs(DropBlobsOwned { hashes: vec![blob(1).hash] }));
    let moved = PutPathOwned {
        path: "files/b".into(),
        value: of_blob(1),
        moved_from: Some("files/a".into()),
    };
    let moved = edit(vec![PathEditOwned::Put(moved), remove("files/a")]);
    assert_eq!(m.check_attachments(&moved), Ok(()), "a file whose bytes are lost still takes a new name");
}

/// The bytes of an older version stay with it, through a cut too: it can be brought back at any time.
#[test]
fn bytes_of_every_version_are_needed() {
    let mut m = ProjectModel::new(PROJECT);
    for n in 1..=3 {
        apply(&mut m, &CallOwned::PutBlob(StoredBlob { blob: blob(n), value: u64::from(n), parts: 2 }));
    }
    apply(&mut m, &edit(vec![put_value("files/a", of_blob(1))]));
    let beside = PathValueOwned { blobs: vec![blob(3)], ..of_blob(2) };
    apply(&mut m, &edit(vec![put_value("files/a", beside)]));
    assert_eq!(m.blob_paths(blob(1).hash).count(), 0);
    assert_eq!(m.blob_paths(blob(3).hash).collect::<Vec<_>>(), ["files/a"]);
    let needed = |m: &ProjectModel| m.needed_blobs().iter().map(|h| h.0[0]).collect::<Vec<_>>();
    assert_eq!(needed(&m), [1, 2, 3]);
    assert_eq!(needed(&m.compacted()), [1, 2, 3], "after a cut");
}

#[test]
fn a_file_with_a_path_states_the_newest_wire() {
    let mut m = ProjectModel::new(PROJECT);
    assert_eq!(m.wire(), WIRE_WITHOUT_BLOBS);
    let call = edit(vec![put("settings/a", 1)]);
    assert_eq!(call.wire(), VERSION);
    let of = apply(&mut m, &call);
    assert_eq!(m.wire(), VERSION);
    apply(&mut m, &CallOwned::Undo(Undo { of }));
    assert_eq!(m.compacted().wire(), VERSION, "an older reader knows no slot of a path");
}

/// A slot that names another path than its key, or a path no call could put, is refused with its key.
#[test]
fn a_slot_of_another_path_is_refused() {
    let slot = |key: &str, path: &str| {
        (SlotKey::Path(PathKey::of(key)), SlotOwned::Path(PathSlotOwned { path: path.into() }))
    };
    let made = |s| ProjectModel::from_slots(PROJECT, vec![s]).map(|m| m.path_versions("files/a").count());
    assert_eq!(made(slot("files/a", "files/a")), Ok(0));
    for (key, path) in [("files/a", "files/b"), ("etc/a", "etc/a"), ("files/../a", "files/../a")] {
        assert_eq!(made(slot(key, path)), Err(SlotKey::Path(PathKey::of(key))), "{path}");
    }
}

/// Each version of an entry with the most paths is found by its own path, whichever place its edit has.
#[test]
fn every_path_of_a_full_entry_has_its_own_version() {
    let mut m = ProjectModel::new(PROJECT);
    let name = |n: usize| format!("files/{n}");
    let of = |n: usize| u8::try_from(n % 251).expect("small");
    let at = apply(&mut m, &edit((0..EDIT_PATHS_MAX).map(|n| put(&name(n), of(n))).collect()));
    for n in 0..EDIT_PATHS_MAX {
        let versions: Vec<_> = m.path_versions(&name(n)).map(|v| (v.by.at, v.value.cloned())).collect();
        assert_eq!(versions, [(at, Some(typed_value(of(n), Vec::new())))], "{n}");
    }
}

/// Where the slots are all there is of a state, one that breaks a rule is left out and counted, and costs no other.
#[test]
fn a_held_slot_that_breaks_a_rule_is_left_out() {
    let mut m = begun();
    apply(&mut m, &edit(vec![put("files/a", 1), put("files/b", 1)]));
    apply(&mut m, &edit(vec![put("files/b", 2)]));
    let key = SlotKey::Path(PathKey::of("files/a"));
    let mut slots = m.slots();
    for (k, slot) in &mut slots {
        if *k == key {
            *slot = SlotOwned::Path(PathSlotOwned { path: "files/../a".into() });
        }
    }
    assert_eq!(ProjectModel::from_slots(m.project, slots.clone()).map(|_| ()), Err(key));
    let held = ProjectModel::from_held_slots(m.project, slots);
    assert_eq!(held.slots_left_out(), 2, "its name, and its version that has none now");
    assert_eq!(held.state.paths.keys().collect::<Vec<_>>(), ["files/b"]);
    assert_eq!(held.path_versions("files/b").count(), 2);
    assert_eq!(held.state.runs, m.state.runs);
    // a run whose own slot is gone takes its tracks along
    let no_run = m.slots().into_iter().filter(|(k, _)| !matches!(k, SlotKey::Run(_)));
    let held = ProjectModel::from_held_slots(m.project, no_run);
    assert!(held.slots_left_out() > 0);
    assert_eq!((held.state.runs.len(), held.state.paths.len()), (0, 2));
}

/// A value lies in the slots once, in that of its version: the newest one says what is at the path.
#[test]
fn a_value_lies_in_the_slots_once() {
    let mut m = ProjectModel::new(PROJECT);
    apply(&mut m, &edit(vec![put("files/a", 1), put("files/b", 1)]));
    apply(&mut m, &edit(vec![put("files/a", 2), remove("files/b")]));
    let of_path = |(k, _): &(SlotKey, SlotOwned)| matches!(k, SlotKey::Path(_) | SlotKey::PathVersion(_));
    let slots: Vec<_> = m.slots().into_iter().filter(of_path).map(|(_, s)| s).collect();
    let names = slots.iter().filter(|s| matches!(s, SlotOwned::Path(_))).count();
    assert_eq!((names, slots.len()), (2, 6), "two names and four versions");
    let again = ProjectModel::from_slots(PROJECT, m.slots()).expect("reads");
    assert_same(&m.state, &again.state, "from the slots");
    assert_eq!(again.state.paths.get("files/a"), Some(&typed_value(2, Vec::new())));
    assert_eq!(again.state.paths.get("files/b"), None, "the newest version is a removal");
}
