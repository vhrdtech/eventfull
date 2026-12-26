//! Paths of an open project (CORE-236), written and read back.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use eventfull_core::{
    BlobRef, EDIT_PATHS_MAX, EntryRef, Missing, PATH_VALUE_BYTES_MAX, PathContentOwned, PathFault, PathRefusal, PathValueOwned, Refusal,
    TypedItemOwned, UserRefusal,
};
use eventfull_store::check::{ObjectKind, Undecided, Verdict, check};
use eventfull_store::paths::PathTrail;
use eventfull_store::{LostEntry, MemoryBound, PathPage, ProjectLayout, ProjectOptions, Refused, Store, StoreError, StoreOptions};
use exact_units::Count;

use crate::common::{project_path, reseal};
use crate::common_paths::{FILE, PARTS, SETTING, TABLE, file, moved, open, put, read, remove, stored, value, with_paths};
use crate::recover::boundaries;

/// What each path holds.
type Paths = BTreeMap<String, PathValueOwned>;

fn paths(store: &Store) -> Paths {
    store.project().state().paths
}

/// The values of `path`'s versions, the oldest first; none for a removal.
fn values(store: &Store, path: &str) -> Vec<Option<PathValueOwned>> {
    store.path_versions(path).into_iter().map(|v| v.value).collect()
}

/// The path, the entry and the value of each step of a trail.
fn steps(trail: PathTrail) -> Vec<(String, EntryRef, Option<PathValueOwned>)> {
    trail.steps.into_iter().map(|s| (s.path, s.version.by.at, s.version.value)).collect()
}

/// A typed value of `len` bytes.
fn of_len(len: usize) -> PathValueOwned {
    let typed = TypedItemOwned {
        ty: eventfull_core::type_ref_owned("Marker"),
        value: vec![7; len],
    };
    PathValueOwned { content: PathContentOwned::Typed(typed), ..value(0) }
}

fn page(store: &Store, folder: &str, after: Option<&str>, count: u32) -> PathPage {
    store.paths_below(folder, after, Count::new(count))
}

fn page_of(paths: &[&str], more: bool) -> PathPage {
    PathPage { paths: paths.iter().map(|p| (*p).to_owned()).collect(), more }
}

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
    let checked = check(&project_path(root.path()), &StoreOptions::deterministic()).expect("checked");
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
    let page = |folder: &str, after: Option<&str>, count| page(&p.store, folder, after, count);
    let of = page_of;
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

/// An edit refused in the middle of a list leaves the paths before it as they were, here and in the file.
#[test]
fn an_edit_refused_in_the_middle_changes_nothing() {
    let root = tempfile::tempdir().expect("scratch");
    let p = with_paths(root.path());
    // the open's own entry is written with the first edit asked for
    p.store.edit_paths(vec![put("files/other", value(9))]).expect("put");
    let (before, version) = (paths(&p.store), p.store.project().version());
    let edits = vec![
        put("files/new", value(9)),
        remove(TABLE),
        remove("files/none"),
        put(SETTING, value(9)),
    ];
    let refused = p.store.edit_paths(edits).expect_err("nothing is at files/none");
    let want = PathRefusal { edit: 2, why: PathFault::NotThere };
    assert!(
        matches!(refused, StoreError::Project(Refusal::User(UserRefusal::Path(r))) if r == want),
        "{refused:?}"
    );
    assert_eq!((paths(&p.store), p.store.project().version()), (before.clone(), version));
    drop(p.store);
    assert_eq!(paths(&open(&project_path(root.path()))), before);
}

/// An edit whose entry is too large to write is refused before it changes anything, and the open takes the next.
#[test]
fn an_edit_too_large_for_its_entry_does_not_stop_the_open() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    let many = |count: usize| (0..count).map(|n| put(&format!("data/{n}"), of_len(PATH_VALUE_BYTES_MAX))).collect::<Vec<_>>();
    let refused = |r: Result<EntryRef, StoreError>| match r {
        Err(StoreError::Refused(Refused::EntryTooLong { bytes, bytes_max })) => assert!(bytes > bytes_max, "{bytes} of {bytes_max}"),
        r => panic!("{r:?}"),
    };
    refused(store.edit_paths(many(17)));
    assert_eq!(paths(&store), Paths::new());
    store.edit_paths(many(10)).expect("2.5 MiB fit");
    refused(store.edit_paths(many(10)));
    refused(store.move_paths("data", "files"));
    store.edit_paths(vec![put("files/a", value(1))]).expect("the open takes the next edit");
    let before = paths(&store);
    assert_eq!(before.len(), 11);
    drop(store);
    assert_eq!(paths(&open(&project_path(root.path()))), before);
}

/// A folder of 1 000 paths takes a new name by one entry; one undo gives the old name back, one redo the new one.
#[test]
fn a_folder_of_a_thousand_paths_is_renamed_by_one_entry() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    let mut names: Vec<_> = (0..1000).map(|n| format!("data/old/{:02}/{n:04}", n % 7)).collect();
    names.sort();
    let filled = store.edit_paths(names.iter().map(|n| put(n, value(1))).collect()).expect("put");
    store.edit_paths(vec![put("data/older/x", value(2)), put("data/old-x", value(2))]).expect("put");
    let (before, version) = (paths(&store), store.project().version());

    let renamed = store.move_paths("data/old", "data/new").expect("renamed");
    assert_eq!(store.project().version(), version + 1, "one entry");
    let now: Vec<_> = names.iter().map(|n| n.replacen("data/old", "data/new", 1)).collect();
    assert_eq!(page(&store, "data/new", None, 2000), PathPage { paths: now.clone(), more: false });
    assert_eq!(page(&store, "data/old", None, 2000), page_of(&[], false));
    assert_eq!(
        page(&store, "data", Some("data/old"), 9),
        page_of(&["data/old-x", "data/older/x"], false),
        "beside it"
    );
    let trail = store.path_trail(&now[500], Count::new(9));
    let want = [
        (now[500].clone(), renamed, Some(value(1))),
        (names[500].clone(), filled, Some(value(1))),
    ];
    assert_eq!(steps(trail), want);

    let after = paths(&store);
    let undo = store.undo().expect("undone");
    assert_eq!(paths(&store), before);
    store.redo_entry(undo).expect("redone");
    assert_eq!(paths(&store), after);
    drop(store);
    assert_eq!(paths(&open(&project_path(root.path()))), after);
}

#[test]
fn a_move_that_cannot_be_made_changes_nothing() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    let edits = ["data/a", "data/a/x", "data/a/b/x"].map(|n| put(n, value(1)));
    store.edit_paths(edits.into()).expect("put");
    let before = paths(&store);
    let fault = |from: &str, to: &str| match store.move_paths(from, to) {
        Err(StoreError::Project(Refusal::User(UserRefusal::Path(r)))) => r.why,
        r => panic!("{from} to {to}: {r:?}"),
    };
    assert_eq!(fault("data/none", "data/c"), PathFault::NotThere);
    assert_eq!(fault("data/a", "data/a"), PathFault::Twice, "to itself");
    assert_eq!(fault("data/a", "data/a/b"), PathFault::Twice, "data/a/b/x is there already");
    assert_eq!(fault("data/a", "elsewhere/a"), PathFault::NoRoot);
    assert_eq!(paths(&store), before);
}

/// A move takes as many paths as one entry has room for, and says how many there are and how many that is past it.
#[test]
fn a_folder_of_the_most_paths_is_renamed_by_one_entry() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    let most = EDIT_PATHS_MAX / 2;
    store
        .edit_paths((0..most).map(|n| put(&format!("data/old/{n:05}"), value(1))).collect())
        .expect("put");
    store.move_paths("data/old", "data/new").expect("renamed");
    let count = |store: &Store, folder: &str| paths(store).keys().filter(|p| p.starts_with(folder)).count();
    assert_eq!((count(&store, "data/new/"), count(&store, "data/old/")), (most, 0));
    store.edit_paths(vec![put("data/new/more", value(1))]).expect("put");
    let (before, version) = (paths(&store), store.project().version());
    let refused = |r: Result<EntryRef, StoreError>| match r {
        Err(StoreError::Refused(Refused::TooManyPaths { paths, paths_max })) => (paths, paths_max),
        r => panic!("{r:?}"),
    };
    assert_eq!(refused(store.move_paths("data/new", "data/old")), (most + 1, most));
    let more = (0..=EDIT_PATHS_MAX).map(|n| put(&format!("files/{n}"), value(1))).collect();
    assert_eq!(refused(store.edit_paths(more)), (EDIT_PATHS_MAX + 1, EDIT_PATHS_MAX));
    assert_eq!((paths(&store), store.project().version()), (before.clone(), version));
    drop(store);
    assert_eq!(paths(&open(&project_path(root.path()))), before);
}

/// A move over a path that is there replaces its value, which stays as a version there and is no part of the moved one's
/// trail.
#[test]
fn a_move_over_a_path_keeps_both_histories() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    let first = store.edit_paths(vec![put("files/a", value(1)), put("files/b", value(2))]).expect("put");
    let second = store.edit_paths(vec![put("files/a", value(3))]).expect("put");
    let before = paths(&store);
    let over = store.move_paths("files/a", "files/b").expect("moved");
    assert_eq!(paths(&store), Paths::from([("files/b".to_owned(), value(3))]));
    assert_eq!(values(&store, "files/a"), [Some(value(1)), Some(value(3)), None]);
    assert_eq!(values(&store, "files/b"), [Some(value(2)), Some(value(3))]);
    let trail = [
        ("files/b".to_owned(), over, Some(value(3))),
        ("files/a".to_owned(), second, Some(value(3))),
        ("files/a".to_owned(), first, Some(value(1))),
    ];
    assert_eq!(steps(store.path_trail("files/b", Count::new(9))), trail);
    let two = store.path_trail("files/b", Count::new(2));
    assert_eq!((two.more, steps(two)), (true, trail[..2].to_vec()));
    assert!(!store.path_trail("files/b", Count::new(3)).more);
    assert_eq!(store.path_trail("files/none", Count::new(3)), PathTrail::default());
    store.undo().expect("undone");
    assert_eq!(paths(&store), before);
}

/// A path moved away and back is followed to its first version, not round and round.
#[test]
fn a_trail_of_a_path_moved_back_ends() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    let put_at = store.edit_paths(vec![put("files/a", value(1))]).expect("put");
    let away = store.edit_paths(moved("files/a", "files/b", value(1)).into()).expect("moved");
    let back = store.edit_paths(moved("files/b", "files/a", value(1)).into()).expect("moved");
    let names = |s: &Store| {
        steps(s.path_trail("files/a", Count::new(99)))
            .into_iter()
            .map(|(p, at, _)| (p, at))
            .collect::<Vec<_>>()
    };
    let want = [
        ("files/a".to_owned(), back),
        ("files/b".to_owned(), away),
        ("files/a".to_owned(), put_at),
    ];
    assert_eq!(names(&store), want);
    store.cut().expect("cut");
    assert_eq!(names(&store), want, "from the slots");
}

/// Versions go on over a removal and a new value, with the bytes of each, and are the same after a cut and an open. An
/// older one is put back as a new version.
#[test]
fn versions_go_on_over_a_removal() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    let (old, new) = (stored(&store, b"old"), stored(&store, b"new"));
    let first = store.edit_paths(vec![put(FILE, file(old))]).expect("put");
    let gone = store.edit_paths(vec![remove(FILE)]).expect("removed");
    store.edit_paths(vec![put(FILE, file(new))]).expect("put again");
    let want = [Some(file(old)), None, Some(file(new))];
    assert_eq!(values(&store, FILE), want);
    let versions = store.path_versions(FILE);
    store.cut().expect("cut");
    assert_eq!(store.path_versions(FILE), versions, "after a cut");
    drop(store);
    let store = open(&project_path(root.path()));
    assert_eq!(store.path_versions(FILE), versions, "after an open");
    assert_eq!((read(&store, &old), read(&store, &new)), (b"old".to_vec(), b"new".to_vec()));

    store.restore_path(FILE, first).expect("put back");
    assert_eq!(store.path_value(FILE), Some(file(old)));
    assert_eq!(values(&store, FILE), [&want[..], &[Some(file(old))]].concat());
    store.restore_path(FILE, gone).expect("removed as it was");
    assert_eq!(store.path_value(FILE), None);
    let none = store.restore_path(TABLE, first);
    assert!(
        matches!(none, Err(StoreError::Project(Refusal::Missing(Missing::Entry(at)))) if at == first),
        "{none:?}"
    );
}

/// An undo of an edit whose path a later entry changed is refused and names that entry; the paths of both tell which. Once
/// the later one is undone it is let, and a redo gives the same state again.
#[test]
fn an_undo_under_a_later_change_is_refused_and_names_it() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    let of = store.edit_paths(vec![put("files/a", value(1)), put("files/b", value(1))]).expect("put");
    let by = store.edit_paths(vec![put("files/b", value(2)), put("files/c", value(2))]).expect("put");
    drop(store);
    let store = open(&project_path(root.path()));
    let after = paths(&store);
    let refused = store.undo_entry(of);
    assert!(
        matches!(refused, Err(StoreError::Project(Refusal::ChangedSince { of: o, by: b })) if (o, b) == (of, by)),
        "{refused:?}"
    );
    assert_eq!(paths(&store), after);
    let changed = |at| store.paths_changed_by(at).into_iter().collect::<BTreeSet<_>>();
    assert_eq!(changed(of).intersection(&changed(by)).collect::<Vec<_>>(), ["files/b"]);

    let versions = store.path_versions("files/b");
    let undo_by = store.undo_entry(by).expect("undone");
    assert_eq!(changed(undo_by), changed(by), "an undo changes the paths of its edit");
    let undo_of = store.undo_entry(of).expect("undone");
    assert_eq!(paths(&store), Paths::new());
    store.redo_entry(undo_of).expect("redone");
    store.redo_entry(undo_by).expect("redone");
    assert_eq!((paths(&store), store.path_versions("files/b")), (after, versions));
}

#[test]
fn a_folder_is_listed_at_its_edges() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    let names = [
        "data/a",
        "data/a/b/c",
        "data/a/z",
        "data/a/\u{e9}",
        "data/a-b",
        "data/ab",
        "data/ab/x",
        "data/\u{e9}/x",
        "files/a",
    ];
    store.edit_paths(names.iter().map(|n| put(n, value(1))).collect()).expect("put");
    let page = |folder: &str, after: Option<&str>, count| page(&store, folder, after, count);
    let in_a = ["data/a/b/c", "data/a/z", "data/a/\u{e9}"];
    assert_eq!(page("data/a", None, 9), page_of(&in_a, false), "not data/a itself, nor data/ab");
    assert_eq!(page("data/a/", None, 9), page_of(&in_a, false));
    assert_eq!(page("data/a", None, 3), page_of(&in_a, false), "a page just full");
    assert_eq!(page("data/ab", None, 9), page_of(&["data/ab/x"], false));
    assert_eq!(page("data/\u{e9}", None, 9), page_of(&["data/\u{e9}/x"], false));
    assert_eq!(page("data/a/b", None, 0), page_of(&[], true), "a page of none says there are some");
    for (empty, why) in [
        ("data/none", "not there"),
        ("data/a/z", "a path, no folder"),
        ("dat", "part of a name"),
        ("", "no root"),
    ] {
        assert_eq!(page(empty, None, 9), page_of(&[], false), "{why}");
    }
    store.edit_paths(vec![remove("data/a/z")]).expect("removed");
    assert_eq!(page("data/a", Some("data/a/z"), 9), page_of(&["data/a/\u{e9}"], false), "after one that is gone");
    assert_eq!(page("data/a", Some("data/a/\u{e9}"), 9), page_of(&[], false), "after the last");
    assert_eq!(page("data/a", Some("data"), 1), page_of(&["data/a/b/c"], true), "after one before the folder");
    assert_eq!(page("data/a", Some("files/a"), 9), page_of(&[], false), "after one behind the folder");

    let mut walked = Vec::new();
    loop {
        let p = page("data", walked.last().map(String::as_str), 1);
        walked.extend(p.paths);
        if !p.more {
            break;
        }
    }
    let all: Vec<_> = paths(&store).into_keys().filter(|p| p.starts_with("data/")).collect();
    assert_eq!(walked, all, "a page of one at a time passes each once");
}

/// A series of edits with blobs, and what the file held once each had returned.
struct Series {
    bytes: Vec<u8>,
    /// After each edit: the length of the file, and what each path held
    done: Vec<(usize, Paths)>,
    blobs: BTreeMap<BlobRef, Vec<u8>>,
}

/// Twelve edits, each with a blob of its own: files replaced, tables put, removed and moved, and an undo of each fourth.
fn series(root: &Path) -> Series {
    let path = project_path(root);
    let store = open(&path);
    let (mut done, mut blobs) = (Vec::new(), BTreeMap::new());
    let mut table: Option<(String, PathValueOwned)> = None;
    let mut note = |store: &Store| {
        let len = std::fs::metadata(&path).expect("the file").len();
        done.push((usize::try_from(len).expect("in memory"), paths(store)));
    };
    for n in 0..12u8 {
        let bytes = vec![n; 40 + usize::from(n)];
        let blob = stored(&store, &bytes);
        blobs.insert(blob, bytes);
        let mut edits = vec![put(&format!("files/{}", n % 3), file(blob))];
        let new = format!("data/{n}");
        table = match table {
            Some((at, v)) if n % 3 == 2 => {
                edits.extend(moved(&at, &new, v.clone()));
                Some((new, v))
            }
            Some((at, _)) => {
                edits.extend([remove(&at), put(&new, value(n))]);
                Some((new, value(n)))
            }
            None => {
                edits.push(put(&new, value(n)));
                Some((new, value(n)))
            }
        };
        store.edit_paths(edits).expect("edited");
        note(&store);
        if n % 4 == 3 {
            let undo = store.undo().expect("undone");
            note(&store);
            store.redo_entry(undo).expect("redone");
            note(&store);
        }
    }
    let bytes = std::fs::read(&path).expect("the file");
    Series { bytes, done, blobs }
}

/// The design's crash test: the file of [series] cut at block boundaries and inside the next block, as a kill leaves it. Each
/// opens clean, holds every edit that had returned, whole, with its bytes, and takes the next edit.
#[test]
fn edits_killed_at_any_point_keep_every_one_that_had_returned() {
    let root = tempfile::tempdir().expect("scratch");
    let s = series(root.path());
    let first = s.done.first().expect("an edit").0;
    let ends: Vec<usize> = boundaries(&s.bytes).into_iter().filter(|e| *e >= first).collect();
    let kills: BTreeSet<usize> = ends.iter().flat_map(|e| [*e, *e + 7]).filter(|c| *c <= s.bytes.len()).collect();
    // every third of them, so each part of an edit is met at a boundary and inside a block
    let kills: Vec<usize> = kills.into_iter().step_by(3).collect();
    assert!(kills.len() >= 50, "{} kills", kills.len());
    for cut in kills {
        let scratch = tempfile::tempdir().expect("scratch");
        let path = project_path(scratch.path());
        std::fs::write(&path, &s.bytes[..cut]).expect("cut");
        let store = Store::open(&path, StoreOptions::deterministic()).unwrap_or_else(|e| panic!("open at {cut}: {e:?}"));
        assert!(store.project().lost().is_empty(), "at {cut}: {:?}", store.project().lost());
        let returned = s.done.iter().rposition(|(len, _)| *len <= cut).expect("the first had returned");
        let now = paths(&store);
        // the edit being written is there whole or not at all
        let may_be = s.done[returned..].iter().take(2).any(|(_, paths)| *paths == now);
        assert!(may_be, "at {cut}, {returned} returned: {now:?}");
        for value in now.values() {
            if let PathContentOwned::Blob(b) = &value.content {
                assert_eq!(Some(&read(&store, &b.blob)), s.blobs.get(&b.blob), "at {cut}");
            }
        }
        store
            .edit_paths(vec![put("settings/after", value(1))])
            .unwrap_or_else(|e| panic!("edit at {cut}: {e:?}"));
        store.close().unwrap_or_else(|e| panic!("close at {cut}: {e:?}"));
        let checked = check(&path, &StoreOptions::deterministic()).expect("checked");
        assert_eq!(checked.verdict(), Verdict::Whole, "at {cut}: {checked:?}");
    }
}

/// The blocks of the file at `path` that hold `from` with `to` in its place, sealed again: a file of a writer that knows no
/// rule of paths, in a file without a final index. The blocks changed.
pub(crate) fn renamed_in_file(path: &Path, from: &str, to: &str) -> usize {
    assert_eq!(from.len(), to.len(), "every length in the file stays");
    let mut bytes = std::fs::read(path).expect("read");
    let ends = boundaries(&bytes);
    let mut changed = 0;
    for (start, end) in ends.iter().zip(ends.iter().skip(1)) {
        let block = &mut bytes[*start..*end];
        let found: Vec<usize> = block
            .windows(from.len())
            .enumerate()
            .filter(|(_, w)| *w == from.as_bytes())
            .map(|(k, _)| k)
            .collect();
        for k in &found {
            block[*k..*k + to.len()].copy_from_slice(to.as_bytes());
        }
        if !found.is_empty() {
            reseal(block);
            changed += 1;
        }
    }
    std::fs::write(path, bytes).expect("write");
    changed
}

const SOUND: &str = "files/ab/x";
const BROKEN: &str = "files/../x";

/// A path in the file that breaks a rule of names is left out and told; those of the other entries are there, and the project
/// takes the next edit.
#[test]
fn a_path_that_breaks_a_rule_is_left_out_and_told() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    for name in ["files/first", SOUND, "files/last"] {
        store.edit_paths(vec![put(name, value(1))]).expect("put");
    }
    drop(store);
    assert!(renamed_in_file(&path, SOUND, BROKEN) >= 2, "its entry and its slot");
    let store = open(&path);
    assert_eq!(page(&store, "files", None, 9), page_of(&["files/first", "files/last"], false));
    let why = PathRefusal { edit: 0, why: PathFault::BadPart };
    let told: Vec<_> = store.project().lost().refused.iter().map(|(_, e)| e.clone()).collect();
    assert_eq!(told, [LostEntry::Refused(Refusal::User(UserRefusal::Path(why)))]);
    store.edit_paths(vec![put("files/next", value(1))]).expect("the next edit");
    drop(store);
    assert_eq!(page(&open(&path), "files", None, 9), page_of(&["files/first", "files/last", "files/next"], false));
}

/// The same where the pieces with the entries are trimmed away, and the slots alone hold the paths.
#[test]
fn a_slot_of_a_path_that_breaks_a_rule_costs_no_other_path() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("pieces");
    let options = || StoreOptions::new(ProjectOptions { layout: ProjectLayout::Pieces, ..ProjectOptions::deterministic() });
    let store = Store::open(&path, options()).expect("open");
    store.edit_paths(["files/first", SOUND].map(|n| put(n, value(1))).into()).expect("put");
    store.cut().expect("cut");
    store.edit_paths(vec![put("files/last", value(1))]).expect("put");
    assert_eq!(store.project().trim(1).expect("trimmed").removed, 1);
    drop(store);
    let pieces = std::fs::read_dir(&path)
        .expect("the folder")
        .map(|f| f.expect("a file").path())
        .filter(|f| f.is_file());
    assert!(pieces.map(|f| renamed_in_file(&f, SOUND, BROKEN)).sum::<usize>() >= 1, "its slot");
    let store = Store::open(&path, options()).expect("the other paths are whole");
    assert_eq!(page(&store, "files", None, 9), page_of(&["files/first", "files/last"], false));
    assert_eq!(store.project().lost().slots, 1, "its version is told");
    drop(store);
    let told = check(&path, &options()).expect("checks").undecided;
    assert!(told.contains(&Undecided::SlotsLost { slots: 1 }), "{told:?}");
}

/// A writer killed before the slots of its last entry were written leaves them behind, so the next one writes them all again:
/// the slot that was left out stays and is told by every later open.
#[test]
fn a_slot_left_out_is_told_after_the_slots_are_written_again() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("pieces");
    let options = || StoreOptions::new(ProjectOptions { layout: ProjectLayout::Pieces, ..ProjectOptions::deterministic() });
    let store = Store::open(&path, options()).expect("open");
    store.edit_paths(["files/first", SOUND].map(|n| put(n, value(1))).into()).expect("put");
    store.cut().expect("cut");
    store.edit_paths(vec![put("files/last", value(1))]).expect("put");
    assert_eq!(store.project().trim(1).expect("trimmed").removed, 1);
    store.project().flush().expect("flush");
    let pieces = ww_tape_fs::chain::piece_files(&path).expect("the pieces");
    let [piece] = &pieces[..] else {
        panic!("one piece is left: {pieces:?}")
    };
    let blocks = |bytes: &[u8]| boundaries(bytes).last().copied().expect("a boundary");
    let before = blocks(&std::fs::read(&piece.path).expect("read"));
    store.edit_paths(vec![put("files/more", value(1))]).expect("put");
    drop(store);
    assert!(renamed_in_file(&piece.path, SOUND, BROKEN) >= 1, "its slot");
    let whole = std::fs::read(&piece.path).expect("read");
    let cuts: Vec<usize> = boundaries(&whole).into_iter().filter(|at| *at >= before).collect();
    assert!(cuts.len() > 2, "an entry and its slots");
    let mut kept = BTreeSet::new();
    for cut in cuts {
        let path = root.path().join(format!("cut-{cut}"));
        std::fs::create_dir(&path).expect("a folder");
        std::fs::write(path.join(piece.path.file_name().expect("a name")), &whole[..cut]).expect("write");
        let store = Store::open(&path, options()).expect("open");
        assert_eq!(store.project().lost().slots, 1, "cut at {cut}");
        kept.insert(store.path_value("files/more").is_some());
        store.edit_paths(vec![put("files/next", value(1))]).expect("put");
        drop(store);
        let store = Store::open(&path, options()).expect("open again");
        assert_eq!(store.project().lost().slots, 1, "cut at {cut}, after an edit");
        assert_eq!(store.path_value("files/next"), Some(value(1)));
    }
    assert_eq!(kept, BTreeSet::from([false, true]), "cut before the entry and after it");
}

/// A trim that stores a file again adds nothing to the state, so it goes on where the state is full.
#[test]
fn a_trim_goes_on_when_the_state_is_full() {
    let root = tempfile::tempdir().expect("scratch");
    let project = ProjectOptions {
        layout: ProjectLayout::Pieces,
        state_bytes_max: exact_units::Bytes::new(1 << 20),
        ..ProjectOptions::deterministic()
    };
    let store = Store::open(&root.path().join("pieces"), StoreOptions::new(project)).expect("open");
    let blob = stored(&store, PARTS[0]);
    store.edit_paths(vec![put(FILE, file(blob))]).expect("put");
    store.cut().expect("cut");
    fill(&store);
    assert_eq!(store.project().trim(1).expect("trimmed").removed, 1);
    assert_eq!(read(&store, &blob), PARTS[0]);
}

/// Each piece of a memory project carries the state, so the state is refused at a share of the memory's bound.
#[test]
fn the_state_of_a_memory_project_stays_within_its_bound() {
    let bound = MemoryBound::dropping(4 << 20);
    let store = Store::memory(StoreOptions::deterministic(), bound).expect("memory");
    assert_eq!(fill(&store), bound.bytes_max / 4);
}

/// Put large values until the state is full; the most bytes it takes.
fn fill(store: &Store) -> u64 {
    for n in 0..100 {
        match store.edit_paths(vec![put(&format!("data/{n}"), of_len(PATH_VALUE_BYTES_MAX))]) {
            Ok(_) => {}
            Err(StoreError::Refused(Refused::StateFull { bytes_max, .. })) => return bytes_max,
            Err(e) => panic!("{e}"),
        }
    }
    panic!("no refusal");
}

/// Values of more than 64 MiB, the state a tape's writer keeps by itself, are carried by a cut and there after it.
#[test]
fn a_project_with_many_large_values_is_cut() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    for n in 0..27 {
        let edits = (0..10).map(|k| put(&format!("data/{n}/{k}"), of_len(PATH_VALUE_BYTES_MAX))).collect();
        store.edit_paths(edits).expect("put");
    }
    store.cut().expect("cut");
    drop(store);
    assert_eq!(page(&open(&project_path(root.path())), "data", None, 300).paths.len(), 270);
}

/// A state at its limit refuses what adds to it and says so, before anything is changed. An undo and a cut go on, and the
/// file holds every edit that was taken.
#[test]
fn an_edit_past_the_limit_of_the_state_is_refused() {
    let small = |entries: u64, bytes: u64| {
        let mut project = ProjectOptions {
            state_bytes_max: exact_units::Bytes::new(bytes),
            ..ProjectOptions::deterministic()
        };
        project.index.state_entries_max = Count::new(entries);
        StoreOptions::new(project)
    };
    for (options, value) in [
        (small(1 << 20, 1 << 20), of_len(PATH_VALUE_BYTES_MAX)),
        (small(256, 64 << 20), value(1)),
    ] {
        let root = tempfile::tempdir().expect("scratch");
        let path = project_path(root.path());
        let store = Store::open(&path, options.clone()).expect("open");
        let mut taken = 0;
        let refused = loop {
            assert!(taken < 200, "no refusal");
            let before = (paths(&store), store.project().version());
            match store.edit_paths(vec![put(&format!("data/{taken:03}"), value.clone())]) {
                Ok(_) => taken += 1,
                Err(e) => {
                    assert_eq!((paths(&store), store.project().version()), before, "nothing changed");
                    break e;
                }
            }
        };
        assert!(taken > 2, "{taken} fit");
        assert!(matches!(refused, StoreError::Refused(Refused::StateFull { .. })), "{refused:?}");
        store.cut().expect("the state is carried whole");
        assert!(store.edit_paths(vec![remove("data/000")]).is_err(), "a cut makes no room");
        let before = paths(&store);
        drop(store);
        let store = Store::open(&path, options).expect("open");
        assert_eq!(paths(&store), before);
        assert!(store.edit_paths(vec![put("data/more", value)]).is_err(), "an open counts what the file holds");
    }
}
