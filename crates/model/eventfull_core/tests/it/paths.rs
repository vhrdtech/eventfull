//! Paths of a project (CORE-236): several changed by one entry, all or none; their versions; what holds the runs and
//! bytes they name; the wire version their file states.

use eventfull_core::*;
use shrink_wrap::SerializeShrinkWrapOwned;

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

/// A run that only an older version names is needed, also of a removed path and after a cut; one of a put taken back is not.
#[test]
fn a_run_of_every_version_is_needed() {
    let mut m = begun();
    apply(&mut m, &CallOwned::Began(TracksOwned { run: run(4), tracks: Vec::new() }));
    for (path, n) in [("data/a", 1), ("data/a", 2), ("data/b", 3)] {
        apply(&mut m, &edit(vec![put_value(path, typed_value(n, vec![run(n)]))]));
    }
    apply(&mut m, &edit(vec![remove("data/b")]));
    let of = apply(&mut m, &edit(vec![put_value("data/c", typed_value(4, vec![run(4)]))]));
    let needed = |m: &ProjectModel| m.runs_of_paths().into_iter().collect::<Vec<_>>();
    assert_eq!(needed(&m), [run(1), run(2), run(3), run(4)]);
    let paths = |m: &ProjectModel| [1, 2, 3, 4].map(|n| m.path_needing_run(run(n)).map(str::to_owned));
    let named = |path: &str| Some(path.to_owned());
    assert_eq!(paths(&m), [named("data/a"), named("data/a"), named("data/b"), named("data/c")]);
    let with: Vec<Option<String>> = m.runs_with_paths().into_values().map(|path| Some(path.to_owned())).collect();
    assert_eq!(with, paths(&m), "the same paths, all at once");
    apply(&mut m, &CallOwned::Undo(Undo { of }));
    assert_eq!(needed(&m), [run(1), run(2), run(3)]);
    assert_eq!(paths(&m), [named("data/a"), named("data/a"), named("data/b"), None]);
    assert_eq!(needed(&m.compacted()), [run(1), run(2), run(3)], "after a cut");
}

#[test]
fn a_value_names_only_runs_and_bytes_the_project_holds_or_those_it_named() {
    let mut m = begun();
    let of_run = |n: u8| edit(vec![put_value("data/a", typed_value(1, vec![run(n)]))]);
    assert_eq!(m.check_attachments(&of_run(1)), Ok(()));
    assert_eq!(m.check_attachments(&of_run(9)), Err(Refusal::Missing(Missing::Run(run(9)))));
    let file = edit(vec![put_value("files/a", of_blob(1))]);
    assert_eq!(m.check_attachments(&file), Err(Refusal::Missing(Missing::Blob(blob(1)))));
    apply(&mut m, &CallOwned::PutBlob(StoredBlob { blob: blob(1), value: 0, parts: 2, lane: 0 }));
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
        apply(&mut m, &CallOwned::PutBlob(StoredBlob { blob: blob(n), value: u64::from(n), parts: 2, lane: 0 }));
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
fn a_file_with_a_path_states_the_wire_of_paths() {
    let mut m = ProjectModel::new(PROJECT);
    assert_eq!(m.wire(), WIRE_WITHOUT_BLOBS);
    let call = edit(vec![put("settings/a", 1)]);
    assert_eq!(call.wire(), WIRE_OF_PATHS);
    let of = apply(&mut m, &call);
    assert_eq!(m.wire(), WIRE_OF_PATHS);
    apply(&mut m, &CallOwned::Undo(Undo { of }));
    assert_eq!(m.wire(), WIRE_OF_PATHS, "its entries are of that wire");
    assert_eq!(m.compacted().wire(), WIRE_WITHOUT_BLOBS, "no slot is of a path no entry in force changed");
}

/// A slot that names another path than its key, or a path no call could put, is refused with its key.
#[test]
fn a_slot_of_another_path_is_refused() {
    let mut m = ProjectModel::new(PROJECT);
    apply(&mut m, &edit(vec![put("files/a", 1)]));
    let made = |key: &str, path: &str| {
        let mut slots = m.slots();
        let mut of = None;
        for (k, slot) in &mut slots {
            if let (SlotKey::PathVersion(k), SlotOwned::PathVersion(v)) = (k, slot) {
                (k.path, v.path) = (PathKey::of(key), path.to_owned());
                of = Some(*k);
            }
        }
        let made = ProjectModel::from_slots(PROJECT, slots).map(|m| m.path_versions(path).count());
        (made, SlotKey::PathVersion(of.expect("a version")))
    };
    assert_eq!(made("files/b", "files/b").0, Ok(1));
    for (key, path) in [("files/a", "files/b"), ("etc/a", "etc/a"), ("files/../a", "files/../a")] {
        let (made, of) = made(key, path);
        assert_eq!(made, Err(of), "{path}");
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
    let mut slots = m.slots();
    let mut key = None;
    for (k, slot) in &mut slots {
        if let SlotOwned::PathVersion(v) = slot
            && v.path == "files/a"
        {
            v.path = "files/../a".into();
            key = Some(*k);
        }
    }
    assert_eq!(ProjectModel::from_slots(m.project, slots.clone()).map(|_| ()), Err(key.expect("its version")));
    let held = ProjectModel::from_held_slots(m.project, slots);
    assert_eq!(held.slots_left_out(), 1);
    assert_eq!(held.state.paths.keys().collect::<Vec<_>>(), ["files/b"]);
    assert_eq!(held.path_versions("files/b").count(), 2);
    assert_eq!(held.state.runs, m.state.runs);
    // a run whose own slot is gone takes its tracks along
    let no_run: Vec<_> = m.slots().into_iter().filter(|(k, _)| !matches!(k, SlotKey::Run(_))).collect();
    let of_tracks: Vec<_> = no_run
        .iter()
        .map(|(k, _)| *k)
        .filter(|k| matches!(k, SlotKey::Tracks(_) | SlotKey::Track(_)))
        .collect();
    let held = ProjectModel::from_held_slots(m.project, no_run);
    assert!(!of_tracks.is_empty(), "the run has tracks");
    assert_eq!(held.slots_left_out(), of_tracks.len() as u64);
    assert!(of_tracks.iter().all(|k| held.is_slot_left_out(*k)), "each is told by its key");
    assert_eq!((held.state.runs.len(), held.state.paths.len()), (0, 2));
}

/// A path has a slot for each version and no other: the newest one says what is there.
#[test]
fn a_value_lies_in_the_slots_once() {
    let mut m = ProjectModel::new(PROJECT);
    apply(&mut m, &edit(vec![put("files/a", 1), put("files/b", 1)]));
    apply(&mut m, &edit(vec![put("files/a", 2), remove("files/b")]));
    let of_paths = m.slots().into_iter().filter(|(_, s)| matches!(s, SlotOwned::PathVersion(_))).count();
    assert_eq!(of_paths, 4, "four versions");
    let again = ProjectModel::from_slots(PROJECT, m.slots()).expect("reads");
    assert_same(&m.state, &again.state, "from the slots");
    assert_eq!(again.state.paths.get("files/a"), Some(&typed_value(2, Vec::new())));
    assert_eq!(again.state.paths.get("files/b"), None, "the newest version is a removal");
}

/// The bytes said to undo a call are never fewer than those that do, for paths, items with children, and undos of them.
#[test]
fn the_undo_of_a_call_takes_no_more_than_said() {
    let mut m = begun();
    let made = |m: &mut ProjectModel, call: CallOwned| {
        let max = m.undo_bytes_max(&call).expect("encodes");
        let before = m.state.clone();
        let (at, inverse) = m.apply(Tick(0), ACTOR, &call).unwrap_or_else(|r| panic!("{call:?} refused: {r:?}"));
        let bytes: usize = inverse.iter().map(|c| c.to_ww_bytes_owned().expect("encodes").len()).sum();
        assert!(bytes <= max, "{bytes} bytes undo {call:?}, {max} said");
        assert!(!inverse.is_empty() || before == m.state, "{call:?} says what undoes it");
        at
    };
    let long = |n: usize| typed_value(0, vec![run(1); n]);
    made(&mut m, edit(vec![put_value("files/a", long(200)), put("files/b", 1)]));
    let replaced = made(&mut m, edit(vec![put("files/a", 1), remove("files/b"), put("files/c", 1)]));
    let undo = made(&mut m, CallOwned::Undo(Undo { of: replaced }));
    made(&mut m, CallOwned::Redo(Redo { of: undo }));
    let next = |m: &ProjectModel| match m.next_ref(EntryTrack::Project) {
        EntryRef::Project(at) => at.ordinal,
        EntryRef::Fact(_) => panic!("a user item is the project's"),
    };
    let first = next(&m);
    let comment = |n: u64, parent: Option<u64>| CallOwned::PutItem(crate::thread::comment(n, parent, &"x".repeat(300)));
    let root = crate::thread::id(first);
    made(&mut m, comment(first, None));
    for n in first + 1..first + 4 {
        made(&mut m, comment(n, Some(first)));
    }
    let gone = made(&mut m, CallOwned::DeleteItem(DeleteItem { id: root }));
    made(&mut m, CallOwned::Undo(Undo { of: gone }));
    let edits = vec![ItemEditOwned::Delete(DeleteItem { id: root })];
    made(&mut m, CallOwned::EditItems(EditItemsOwned { edits }));
}
