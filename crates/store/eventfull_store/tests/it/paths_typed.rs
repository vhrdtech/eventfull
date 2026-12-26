//! Types and watchers of paths (CORE-238).

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use eventfull_core::{
    EntryRef, PathContentOwned, PathEditOwned, PathValueOwned, PutPathOwned, TypedItemOwned, WIRE_WITHOUT_BLOBS, WireVersion,
};
use eventfull_store::paths::{PathChange, PathReads, PathType, PathValueType, RootTypes};
use eventfull_store::{Follow, Store, StoreError, StoreOptions};

use crate::common::project_path;
use crate::common_paths::{FILE, SETTING, TABLE, file, open, put, remove, value, with_paths};

/// A value of type `path` of eventfull_core, stored on `wire`.
fn typed(path: &str, wire: WireVersion) -> PathValueOwned {
    let mut ty = eventfull_core::type_ref_owned(path);
    ty.wire = Some(wire);
    PathValueOwned {
        content: PathContentOwned::Typed(TypedItemOwned { ty, value: vec![7] }),
        runs: Vec::new(),
        blobs: Vec::new(),
    }
}

/// The type of [value], read by the wire that [value] states.
fn marker() -> PathType {
    PathType::typed("eventfull_core", "Marker", WIRE_WITHOUT_BLOBS)
}

fn comment() -> PathType {
    PathType::typed("eventfull_core", "Comment", WIRE_WITHOUT_BLOBS)
}

fn types(allowed: &[(&str, PathType)]) -> RootTypes {
    let mut types = RootTypes::new();
    for (folder, ty) in allowed {
        types.allow(folder, ty.clone());
    }
    types
}

fn open_typed(path: &Path, types: RootTypes) -> Store {
    Store::open(path, StoreOptions::deterministic().with_path_types(types)).expect("open")
}

/// How the application reads what is at `path`.
fn reads(store: &Store, path: &str) -> PathReads {
    store.path_entry(path).expect("a value").reads
}

fn moved(from: &str, to: &str, value: PathValueOwned) -> Vec<PathEditOwned> {
    let put = PutPathOwned { path: to.into(), value, moved_from: Some(from.into()) };
    vec![remove(from), PathEditOwned::Put(put)]
}

fn change(path: &str, by: EntryRef, has_value: bool) -> PathChange {
    PathChange { path: path.into(), by, has_value }
}

/// A wire later than `w`, on its line.
fn later(w: WireVersion) -> WireVersion {
    WireVersion::new(w.line.0, w.revision.0 + 1)
}

#[test]
fn a_wrong_type_refuses_the_whole_edit_and_is_named() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open_typed(&project_path(root.path()), types(&[("data", marker())]));
    let wrong = typed("Comment", WIRE_WITHOUT_BLOBS);
    let refused = store.edit_paths(vec![put("data/a", value(1)), put("data/b/c", wrong), put("files/x", value(2))]);
    let Err(StoreError::PathType(why)) = refused else {
        panic!("{refused:?}")
    };
    assert_eq!(
        (why.path.as_str(), why.folder.as_str(), why.allowed.as_slice()),
        ("data/b/c", "data", &[marker()][..])
    );
    assert!(matches!(&why.ty, PathValueType::Typed(ty) if ty.path == "Comment"), "{why:?}");
    let told = StoreError::PathType(why).to_string();
    for name in ["data/b/c", "eventfull_core::Comment", "eventfull_core::Marker"] {
        assert!(told.contains(name), "{told}");
    }
    assert_eq!((store.path_value("data/a"), store.path_value("files/x")), (None, None));
    store.edit_paths(vec![put("data/a", value(1))]).expect("a type it takes");
    store
        .edit_paths(vec![put("files/x", typed("Comment", WIRE_WITHOUT_BLOBS))])
        .expect("no types are given there");
}

#[test]
fn the_deepest_folder_decides_and_bytes_are_a_type() {
    let root = tempfile::tempdir().expect("scratch");
    let p = with_paths(root.path());
    drop(p.store);
    let given = types(&[
        ("data", marker()),
        ("data/notes", comment()),
        ("data/raw", PathType::Bytes),
        ("data/raw", comment()),
    ]);
    let store = open_typed(&project_path(root.path()), given);
    let is_taken = |path: &str, value: PathValueOwned| match store.edit_paths(vec![put(path, value)]) {
        Ok(_) => true,
        Err(StoreError::PathType(_)) => false,
        Err(e) => panic!("{e}"),
    };
    let note = || typed("Comment", WIRE_WITHOUT_BLOBS);
    assert!(is_taken("data/notes/a", note()));
    assert!(!is_taken("data/notes/b", value(1)), "the folder above has no say");
    assert!(!is_taken("data/notes-2/a", note()), "a name that begins alike is another folder");
    assert!(is_taken("data/raw/a", file(p.blob)));
    assert!(is_taken("data/raw/b", note()));
    assert!(!is_taken("data/c", file(p.blob)));
}

#[test]
fn an_agents_call_is_checked_too() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open_typed(&project_path(root.path()), types(&[("data", marker())]));
    let agent = eventfull_core::Actor { id: eventfull_core::ActorId(9), session: 0 };
    let refused = store.edit_paths_as(agent, vec![put("data/a", typed("Comment", WIRE_WITHOUT_BLOBS))]);
    assert!(matches!(refused, Err(StoreError::PathType(_))), "{refused:?}");
}

#[test]
#[should_panic(expected = "is no folder of a project")]
fn types_of_a_folder_under_no_root_are_a_mistake() {
    RootTypes::new().allow("tables", PathType::Bytes);
}

#[test]
fn a_value_of_a_later_version_stays_and_shows_as_such() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let newer = later(WIRE_WITHOUT_BLOBS);
    let next_line = WIRE_WITHOUT_BLOBS.next_line();
    let store = open(&path);
    let held = vec![
        put("data/known", value(1)),
        put("data/newer", typed("Marker", newer)),
        put("data/line", typed("Marker", next_line)),
        put("data/other", typed("Comment", newer)),
    ];
    store.edit_paths(held).expect("no types are given");
    assert_eq!(reads(&store, "data/other"), PathReads::Known, "every value where no types are given");
    drop(store);

    let store = open_typed(&path, types(&[("data", marker())]));
    assert_eq!(reads(&store, "data/known"), PathReads::Known);
    assert_eq!(reads(&store, "data/newer"), PathReads::Newer { wire: newer });
    assert_eq!(reads(&store, "data/line"), PathReads::Newer { wire: next_line });
    assert!(matches!(reads(&store, "data/other"), PathReads::Other { ty: PathValueType::Typed(ty) } if ty.path == "Comment"));
    assert_eq!(store.path_entry("data/newer").map(|e| e.value), Some(typed("Marker", newer)));
    assert_eq!(store.path_entry("data/none"), None);
    let refused = store.edit_paths(vec![put("data/new", typed("Marker", newer))]);
    assert!(matches!(refused, Err(StoreError::PathType(_))), "one the project does not hold: {refused:?}");
}

#[test]
fn what_the_project_holds_is_moved_removed_and_put_back() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let other = || typed("Comment", WIRE_WITHOUT_BLOBS);
    let store = open(&path);
    store.edit_paths(vec![put("data/a", other()), put("files/a", other())]).expect("no types are given");
    drop(store);

    let store = open_typed(&path, types(&[("data", marker())]));
    store.edit_paths(moved("data/a", "data/b", other())).expect("a new name in its folder");
    store.edit_paths(vec![remove("data/b")]).expect("removed");
    store.undo().expect("the removal undone");
    assert_eq!(store.path_value("data/b"), Some(other()));
    store.edit_paths(vec![put("data/b", value(1))]).expect("replaced");
    store.edit_paths(vec![put("data/b", other())]).expect("an older version put back");
    let refused = store.edit_paths(moved("files/a", "data/c", other()));
    assert!(matches!(refused, Err(StoreError::PathType(_))), "from a folder with no types: {refused:?}");
    assert_eq!(store.path_value("files/a"), Some(other()));
}

#[test]
fn a_watch_hears_each_change_once_from_its_start_on() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    store.edit_paths(vec![put("data/a", value(1))]).expect("before the watch");
    let mut watch = store.watch_paths("data");
    assert_eq!(watch.poll(), []);
    let second = store
        .edit_paths(vec![put("data/b", value(2)), put("files/x", value(3)), remove("data/a")])
        .expect("put");
    assert_eq!(watch.poll(), [change("data/b", second, true), change("data/a", second, false)]);
    assert_eq!(watch.poll(), []);
    let refused = store.edit_paths(vec![put("data/c", value(1)), remove("data/none")]);
    assert!(refused.is_err());
    assert_eq!(watch.poll(), [], "a refused edit is no change");
}

#[test]
fn undo_and_redo_are_changes_by_their_own_entries() {
    let root = tempfile::tempdir().expect("scratch");
    let p = with_paths(root.path());
    let mut watch = p.store.watch_paths("");
    let edit = p.store.edit_paths(vec![put(SETTING, value(9)), remove(FILE)]).expect("changed");
    assert_eq!(watch.poll(), [change(SETTING, edit, true), change(FILE, edit, false)]);
    let undo = p.store.undo().expect("undone");
    assert_eq!(watch.poll(), [change(FILE, undo, true), change(SETTING, undo, true)]);
    let redo = p.store.redo().expect("redone");
    assert_eq!(watch.poll(), [change(SETTING, redo, true), change(FILE, redo, false)]);
    assert_eq!(p.store.path_value(TABLE), Some(value(1)));
}

#[test]
fn a_slow_watch_keeps_the_newest_change_of_each_path() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    let mut watch = store.watch_paths("data");
    let first = store.edit_paths(vec![put("data/a", value(0)), put("data/b", value(0))]).expect("put");
    let mut last = first;
    for n in 1..100 {
        last = store.edit_paths(vec![put("data/a", value(n))]).expect("put");
    }
    let gone = store.edit_paths(vec![remove("data/a"), put("data/c", value(0))]).expect("removed");
    assert_ne!(last, gone);
    assert_eq!(
        watch.poll(),
        [
            change("data/b", first, true),
            change("data/a", gone, false),
            change("data/c", gone, true)
        ],
        "in the order of the entries that made them"
    );
}

#[test]
fn a_thousand_paths_of_one_edit_are_one_batch() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    let mut watch = store.watch_paths("data/many");
    let woken = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&woken);
    watch.on_change(move || {
        counted.fetch_add(1, Ordering::SeqCst);
    });
    let names: Vec<String> = (0..1000).map(|n| format!("data/many/{n:04}")).collect();
    let by = store.edit_paths(names.iter().map(|n| put(n, value(1))).collect()).expect("put");
    assert_eq!(woken.load(Ordering::SeqCst), 1);
    let expected: Vec<PathChange> = names.iter().map(|n| change(n, by, true)).collect();
    assert_eq!(watch.poll(), expected);
    assert_eq!(watch.poll(), []);
}

#[test]
fn a_watch_wakes_a_wait_and_a_task() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    let mut watch = store.watch_paths("data");
    let mut cx = Context::from_waker(Waker::noop());
    assert_eq!(watch.poll_changed(&mut cx), Poll::Pending);
    let first = store.edit_paths(vec![put("data/a", value(1))]).expect("put");
    // raised before the wait: it returns at once, whatever the timeout
    assert_eq!(watch.wait(Duration::from_secs(3600)), [change("data/a", first, true)]);
    let second = store.edit_paths(vec![put("data/a", value(2))]).expect("put");
    assert_eq!(watch.poll_changed(&mut cx), Poll::Ready(Some(vec![change("data/a", second, true)])));
    let third = store.edit_paths(vec![remove("data/a")]).expect("removed");
    drop(store);
    assert_eq!(
        watch.poll_changed(&mut cx),
        Poll::Ready(Some(vec![change("data/a", third, false)])),
        "told though the store is gone"
    );
    assert_eq!(watch.poll_changed(&mut cx), Poll::Ready(None));
}

#[test]
fn a_watch_of_a_store_open_to_read_hears_the_writer_across_a_compact() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let writer = open(&path);
    writer
        .edit_paths(vec![put("data/a", value(1)), put("data/b", value(1)), put("data/c", value(1))])
        .expect("put");
    let reader = Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh).expect("open to read");
    let mut watch = reader.watch_paths("data");
    let by = writer.edit_paths(vec![put("data/a", value(2))]).expect("put");
    assert_eq!(watch.poll(), [], "not read yet");
    reader.refresh().expect("refresh");
    assert_eq!(watch.poll(), [change("data/a", by, true)]);

    let replaced = writer.edit_paths(vec![put("data/b", value(2))]).expect("put");
    writer.compact().expect("compacted");
    let removed = writer.edit_paths(vec![remove("data/c"), put("data/d", value(1))]).expect("removed");
    reader.refresh().expect("refresh");
    let changes = watch.poll();
    assert_eq!(
        changes,
        [
            change("data/b", replaced, true),
            change("data/c", removed, false),
            change("data/d", removed, true)
        ],
        "nothing of what the new file tells again"
    );
}
