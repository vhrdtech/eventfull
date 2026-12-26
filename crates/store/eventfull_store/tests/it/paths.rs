//! Paths of an open project (CORE-236), written and read back.

use eventfull_core::{Missing, Refusal};
use eventfull_store::check::{ObjectKind, Verdict, check};
use eventfull_store::{PathPage, StoreError};
use exact_units::Count;

use crate::common::project_path;
use crate::common_paths::{FILE, PARTS, SETTING, TABLE, file, open, put, read, remove, value, with_paths};

#[test]
fn paths_are_there_after_an_undo_and_an_open() {
    let root = tempfile::tempdir().expect("scratch");
    let p = with_paths(root.path());
    assert_eq!(p.store.path_value(FILE), Some(file(p.blob)));
    assert_eq!(p.store.path_value(TABLE), Some(value(1)));
    assert_eq!(p.store.path_value(SETTING), Some(value(2)));
    assert_eq!(read(&p.store, &p.blob), PARTS.concat());
    let versions = p.store.path_versions(SETTING);
    assert_eq!(versions.iter().map(|v| (v.by.at, v.value.clone())).collect::<Vec<_>>(), [(p.put, Some(value(2)))]);
    p.store.redo_entry(p.undo).expect("redone");
    assert_eq!((p.store.path_value(SETTING), p.store.path_value(TABLE)), (Some(value(3)), None));
    drop(p.store);
    let again = open(&project_path(root.path()));
    assert_eq!((again.path_value(SETTING), again.path_value(TABLE)), (Some(value(3)), None));
    drop(again);
    let checked = check(&project_path(root.path()), &eventfull_store::StoreOptions::deterministic()).expect("checked");
    assert_eq!(checked.verdict(), Verdict::Whole, "{checked:?}");
    let paths = checked.objects.iter().find(|o| o.kind == ObjectKind::Path).expect("paths are counted");
    assert_eq!((paths.made, paths.in_file, paths.when_opened), (3, Some(3), Some(3)));
}

#[test]
fn a_refused_edit_changes_no_path() {
    let root = tempfile::tempdir().expect("scratch");
    let p = with_paths(root.path());
    let lost = eventfull_core::BlobRef { len: p.blob.len + 1, ..p.blob };
    let refused = p.store.edit_paths(vec![remove(TABLE), put("files/other", file(lost))]);
    assert!(
        matches!(refused, Err(StoreError::Project(Refusal::Missing(Missing::Blob(b)))) if b == lost),
        "{refused:?}"
    );
    assert_eq!(p.store.path_value(TABLE), Some(value(1)));
}

#[test]
fn a_folder_is_listed_by_pages() {
    let root = tempfile::tempdir().expect("scratch");
    let p = with_paths(root.path());
    let names = ["files/a", "files/bench-2/x", "files/bench/a", "files/z"];
    p.store.edit_paths(names.iter().map(|n| put(n, value(1))).collect()).expect("put");
    let page = |folder: &str, after: Option<&str>, count| p.store.paths_below(folder, after, Count::new(count));
    let of = |paths: &[&str], more| PathPage { paths: paths.iter().map(|p| (*p).to_owned()).collect(), more };
    assert_eq!(page("files/bench", None, 9), of(&["files/bench/a", FILE], false), "no folder beside it");
    assert_eq!(page("files", None, 2), of(&["files/a", "files/bench-2/x"], true));
    assert_eq!(page("files", Some("files/bench-2/x"), 3), of(&["files/bench/a", FILE, "files/z"], false));
    assert_eq!(page("scripts", None, 2), of(&[], false));
}

#[test]
fn a_blob_writer_dropped_stores_nothing() {
    let root = tempfile::tempdir().expect("scratch");
    let p = with_paths(root.path());
    let mut writer = p.store.blob_writer();
    writer.write(b"given up").expect("a part");
    drop(writer);
    assert_eq!(p.store.project().state().blobs.len(), 1);
}
