//! Attachments (MRK-14): bytes stored once and read back checked, kept while an item or an undo needs them, gone at
//! the next compact or trim after that; through a copy, a spill, a cut file, a crash and damage.

use std::path::Path;
use std::sync::Arc;

use eventfull_core::{
    AnchorOwned, BlobRef, CallOwned, ContentHash, DeleteItem, EntryRef, Missing, OnOwned, Place, ProjectRef, Refusal, TypedItemOwned,
    UserItemOwned, WIRE_WITHOUT_BLOBS, reads_wire,
};
use eventfull_store::check::{Verdict, check};
use eventfull_store::{
    AttachmentLimits, Follow, MemoryBound, ProjectFile, ProjectLayout, ProjectOptions, Refused, Store, StoreError, StoreOptions,
};
use eventfull_time::Tick;
use exact_units::Bytes;

use crate::common::{self, HOST, project_path};

/// Bytes of the pictures the tests put.
const PICTURE_LEN: usize = 20_000;

/// Bytes no codec makes small and no two seeds share.
fn picture(seed: u64) -> Vec<u8> {
    sized(seed, PICTURE_LEN)
}

fn sized(seed: u64, len: usize) -> Vec<u8> {
    let mut out = vec![0; len];
    blake3::Hasher::new().update(&seed.to_le_bytes()).finalize_xof().fill(&mut out);
    out
}

fn open(path: &Path) -> Store {
    Store::open(path, StoreOptions::deterministic()).expect("open")
}

fn folder_options() -> StoreOptions {
    let project = ProjectOptions { layout: ProjectLayout::Pieces, ..ProjectOptions::deterministic() };
    StoreOptions { project, ..StoreOptions::deterministic() }
}

/// Comment `n` naming `attachments`.
fn comment(store: &Store, n: u64, attachments: Vec<BlobRef>) -> CallOwned {
    CallOwned::PutItem(UserItemOwned {
        id: item_id(store, n),
        anchors: vec![AnchorOwned { clock: HOST, place: Place::At(Tick(4)), on: OnOwned::Time }],
        parent: None,
        payload: TypedItemOwned { ty: eventfull_core::type_ref_owned("Marker"), value: Vec::new() },
        based_on: None,
        attachments,
    })
}

fn item_id(store: &Store, n: u64) -> EntryRef {
    EntryRef::Project(ProjectRef { project: store.project().id(), ordinal: 1000 + n })
}

/// Put `bytes` and a comment `n` naming them.
fn put(store: &Store, n: u64, bytes: &[u8]) -> BlobRef {
    let blob = store.put_attachment(bytes).expect("put");
    store.call(comment(store, n, vec![blob])).expect("a comment names them");
    blob
}

fn delete(store: &Store, n: u64) {
    store.call(CallOwned::DeleteItem(DeleteItem { id: item_id(store, n) })).expect("deleted");
}

fn refused(r: Result<impl core::fmt::Debug, StoreError>) -> Refused {
    match r {
        Err(StoreError::Refused(r)) => r,
        other => panic!("not refused: {other:?}"),
    }
}

fn assert_gone(store: &Store, blob: BlobRef) {
    assert_eq!(refused(store.attachment(&blob)), Refused::NoAttachment { blob });
}

fn assert_whole(path: &Path) {
    let check = check(path, &StoreOptions::deterministic()).expect("checked");
    assert_eq!(check.verdict(), Verdict::Whole, "{check:?}");
}

fn file_len(path: &Path) -> u64 {
    std::fs::metadata(path).expect("the file").len()
}

/// Where `needle` lies in `bytes`.
fn find(bytes: &[u8], needle: &[u8]) -> usize {
    bytes
        .windows(needle.len())
        .position(|w| w == needle)
        .expect("the bytes are in the file as they are")
}

#[test]
fn equal_bytes_are_stored_once_and_read_back_by_every_open() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let blob = put(&store, 1, &picture(1));
    let empty = put(&store, 2, &[]);
    assert_eq!(
        blob,
        BlobRef {
            hash: ContentHash(*blake3::hash(&picture(1)).as_bytes()),
            len: PICTURE_LEN as u64
        }
    );
    let before = file_len(&path);
    assert_eq!(put(&store, 3, &picture(1)), blob);
    store.project().flush().expect("flush");
    assert!(file_len(&path) < before + PICTURE_LEN as u64 / 2, "the second put stores no bytes");
    let reader = Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh).expect("open to read");
    for s in [&store, &reader] {
        assert_eq!(s.attachment(&blob).expect("reads"), picture(1));
        assert_eq!(s.attachment(&empty).expect("reads"), [] as [u8; 0]);
    }
    assert_eq!(refused(reader.put_attachment(b"x")), Refused::ReadOnly);
    let later = put(&store, 4, &picture(4));
    reader.refresh().expect("refresh");
    assert_eq!(reader.attachment(&later).expect("a follower reads it"), picture(4));
    store.close().expect("close");
    assert_eq!(open(&path).attachment(&blob).expect("reads"), picture(1));
    assert_whole(&path);
}

#[test]
fn a_reference_of_another_hash_or_length_reads_nothing_and_names_nothing() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    let blob = put(&store, 1, &picture(1));
    for wrong in [
        BlobRef { hash: ContentHash([1; 32]), ..blob },
        BlobRef { len: blob.len + 1, ..blob },
    ] {
        assert_gone(&store, wrong);
        match store.call(comment(&store, 2, vec![wrong])) {
            Err(StoreError::Project(Refusal::Missing(Missing::Blob(b)))) => assert_eq!(b, wrong),
            other => panic!("{other:?}"),
        }
    }
}

/// A byte of a picture changed in the file: the open reads none and succeeds, the picture is refused, the other reads,
/// and the picture put again reads.
#[test]
fn a_damaged_attachment_is_refused_when_read_and_healed_by_a_put() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let (bad, good) = (put(&store, 1, &picture(1)), put(&store, 2, &picture(2)));
    store.close().expect("close");
    let mut bytes = std::fs::read(&path).expect("the file");
    let at = find(&bytes, &picture(1)) + 100;
    bytes[at] ^= 1;
    std::fs::write(&path, &bytes).expect("damaged");
    let store = open(&path);
    assert!(matches!(store.attachment(&bad), Err(StoreError::Read(_))), "{:?}", store.attachment(&bad));
    assert_eq!(store.attachment(&good).expect("reads"), picture(2));
    assert_eq!(store.put_attachment(&picture(1)).expect("put again"), bad);
    assert_eq!(store.attachment(&bad).expect("healed"), picture(1));
    store.close().expect("close");
    assert_eq!(open(&path).attachment(&bad).expect("healed"), picture(1));
}

#[test]
fn a_hosts_limits_refuse_a_put_and_write_nothing() {
    let root = tempfile::tempdir().expect("scratch");
    let mut options = StoreOptions::deterministic();
    options.project.attachments = AttachmentLimits { each: Bytes::new(100), total: Bytes::new(250) };
    let path = project_path(root.path());
    let store = Store::open(&path, options).expect("open");
    let before = {
        store.project().flush().expect("flush");
        file_len(&path)
    };
    assert_eq!(refused(store.put_attachment(&sized(0, 101))), Refused::AttachmentAboveMax { bytes: 101, max: 100 });
    assert_eq!(file_len(&path), before);
    for n in 1..=2 {
        put(&store, n, &sized(n, 100));
    }
    let full = Refused::AttachmentsFull { bytes: 100, held: 200, max: 250 };
    assert_eq!(refused(store.put_attachment(&sized(3, 100))), full);
    store.put_attachment(&sized(1, 100)).expect("bytes held already take no room");
    store.put_attachment(&sized(4, 50)).expect("to the limit");
}

/// The undo of an edit and of a delete bring the picture back, through a compact between; once a cut ended the undo
/// history the compact lets both go, and what stays reads on, also from a file of several parts.
#[test]
fn bytes_go_at_the_compact_after_no_item_and_no_undo_needs_them() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let mut options = StoreOptions::deterministic();
    options.project.attachments.each = Bytes::new(eventfull_core::BLOB_BYTES_MAX);
    let store = Store::open(&path, options).expect("open");
    let large = sized(9, 5 << 20);
    let old = put(&store, 1, &picture(1));
    let kept = put(&store, 2, &large);
    let new = put(&store, 1, &picture(3));
    let last = put(&store, 4, &picture(4));
    delete(&store, 1);

    let done = store.compact().expect("nothing to let go");
    assert_eq!((done.attachments, done.project_bytes.0), (Vec::new(), done.project_bytes.1));
    store.undo().expect("the delete undone");
    assert_eq!(store.attachment(&new).expect("reads"), picture(3));
    store.undo().expect("the fourth comment undone");
    store.undo().expect("the edit undone");
    let state = store.project().state();
    assert_eq!(state.items[&item_id(&store, 1)].attachments, [old], "the older version is back");
    assert_eq!(store.attachment(&old).expect("with its picture"), picture(1));
    for _ in 0..3 {
        store.redo().expect("redone");
    }

    store.cut().expect("the undo history ends");
    let before = file_len(&path);
    let done = store.compact().expect("compact");
    let mut gone = done.attachments.clone();
    gone.sort_by_key(|b| b.len);
    let mut want = vec![old, new];
    want.sort_by_key(|b| b.hash);
    gone.sort_by_key(|b| b.hash);
    assert_eq!(gone, want);
    assert!(file_len(&path) + PICTURE_LEN as u64 * 2 <= before, "their bytes are given back");
    for s in [old, new] {
        assert_gone(&store, s);
    }
    let read = |store: &Store| {
        assert_eq!(store.attachment(&kept).expect("reads"), large);
        assert_eq!(store.attachment(&last).expect("reads"), picture(4));
    };
    read(&store);
    let again = put(&store, 5, &picture(1));
    assert_eq!(again, old);
    read(&store);
    store.close().expect("close");
    let store = open(&path);
    read(&store);
    assert_eq!(store.attachment(&old).expect("put again"), picture(1));
    drop(store);
    assert_whole(&path);
}

/// A project opened again reads what it is given in that open, before it is closed.
#[test]
fn a_reopened_project_reads_an_attachment_at_once() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let first = put(&store, 1, &picture(1));
    store.close().expect("close");
    let store = open(&path);
    let second = put(&store, 2, &picture(2));
    let reader = Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh).expect("open to read");
    for s in [&store, &reader] {
        assert_eq!(s.attachment(&first).expect("reads"), picture(1));
        assert_eq!(s.attachment(&second).expect("reads"), picture(2));
    }
}

/// Bytes put for a comment still being written stay through a compact; an open that ended before it named them does
/// not hold them back.
#[test]
fn bytes_no_item_names_yet_stay_in_the_open_that_put_them() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let blob = store.put_attachment(&picture(1)).expect("put");
    assert_eq!(store.compact().expect("compact").attachments, []);
    store.call(comment(&store, 1, vec![blob])).expect("named");
    let left = store.put_attachment(&picture(2)).expect("put");
    store.close().expect("close");
    let store = open(&path);
    assert_eq!(store.compact().expect("compact").attachments, [left]);
    assert_eq!(store.attachment(&blob).expect("reads"), picture(1));
    assert_gone(&store, left);
}

#[test]
fn a_copy_of_the_project_holds_its_attachments() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let blob = put(&store, 1, &picture(1));
    let copy = root.path().join("copy.wwt");
    store.transfer(&copy).expect("saved as");
    store.close().expect("close");
    std::fs::remove_file(&path).expect("the first file gone");
    let store = open(&copy);
    assert_eq!(store.attachment(&blob).expect("reads"), picture(1));
    let bytes = std::fs::read(&copy).expect("the file");
    let loaded = Store::from_file_bytes(&bytes, StoreOptions::deterministic(), MemoryBound::keeping(1 << 30, 1 << 29)).expect("loaded");
    assert_eq!(loaded.attachment(&blob).expect("reads from memory"), picture(1));
}

/// A project laid over another shows its base's pictures. A comment of its own names bytes put in it, which then stay
/// without the base.
#[test]
fn an_overlay_reads_its_bases_attachments_and_stores_its_own() {
    let (base, over) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
    let store = open(&project_path(base.path()));
    let theirs = put(&store, 1, &picture(1));
    store.close().expect("close");
    let open_base = || Store::open_read(&project_path(base.path()), StoreOptions::deterministic(), Follow::OnRefresh).expect("the base");
    let path = project_path(over.path());
    let store = Store::open_on(&path, StoreOptions::deterministic(), Arc::new(open_base())).expect("the overlay");
    assert_eq!(store.attachment(&theirs).expect("the base's"), picture(1));
    let unput = store.call(comment(&store, 2, vec![theirs]));
    assert!(matches!(unput, Err(StoreError::Project(Refusal::Missing(Missing::Blob(_))))), "{unput:?}");
    assert_eq!(put(&store, 2, &picture(1)), theirs);
    let own = put(&store, 3, &picture(3));
    let bytes = {
        store.project().flush().expect("flush");
        std::fs::read(&path).expect("the overlay's file")
    };
    find(&bytes, &picture(1));
    assert_eq!(store.attachment(&own).expect("reads"), picture(3));
    store.close().expect("close");
    let store = Store::open_on(&path, StoreOptions::deterministic(), Arc::new(open_base())).expect("again");
    assert_eq!(store.attachment(&own).expect("reads"), picture(3));
}

#[test]
fn a_memory_projects_attachments_go_with_it_to_its_file() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::memory(StoreOptions::deterministic(), MemoryBound::keeping(1 << 30, 1 << 29)).expect("in memory");
    let first = put(&store, 1, &picture(1));
    store.cut().expect("cut");
    assert_eq!(store.attachment(&first).expect("reads"), picture(1));
    let path = root.path().join("spilled.wwt");
    store.spill(&path).expect("spill");
    let second = put(&store, 2, &picture(2));
    let read = |store: &Store| {
        assert_eq!(store.attachment(&first).expect("reads"), picture(1));
        assert_eq!(store.attachment(&second).expect("reads"), picture(2));
    };
    read(&store);
    store.close().expect("close");
    drop(store);
    read(&open(&path));

    let dropping = Store::memory(StoreOptions::deterministic(), MemoryBound::dropping(1 << 26)).expect("in memory");
    assert!(
        matches!(refused(dropping.put_attachment(b"x")), Refused::InMemory { .. }),
        "its oldest pieces are dropped"
    );
}

/// The file cut at every block a put and its comment wrote, and inside the next block: it opens, a comment that is there
/// has its picture, and the picture put again reads.
#[test]
fn a_file_cut_anywhere_in_a_put_never_shows_a_comment_without_its_picture() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let held = put(&store, 1, &picture(1));
    store.project().flush().expect("flush");
    let before = file_len(&path);
    let blob = put(&store, 2, &picture(2));
    drop(store);
    let after = std::fs::read(&path).expect("the file");
    let before = usize::try_from(before).expect("in memory");
    let picture_at = find(&after, &picture(2));
    let cuts: Vec<usize> = crate::recover::boundaries(&after)
        .into_iter()
        .filter(|e| *e >= before)
        .flat_map(|e| [e, e + 7])
        .chain([picture_at + PICTURE_LEN / 2])
        .filter(|c| *c <= after.len())
        .collect();
    let (mut without, mut stored, mut named) = (0, 0, 0);
    for cut in cuts {
        let scratch = tempfile::tempdir().expect("scratch");
        let path = project_path(scratch.path());
        std::fs::write(&path, &after[..cut]).expect("cut");
        let store = open(&path);
        assert_eq!(store.attachment(&held).expect("the one before"), picture(1), "at {cut}");
        let state = store.project().state();
        let has_blob = state.blobs.contains_key(&blob.hash);
        if state.items.contains_key(&item_id(&store, 2)) {
            named += 1;
            assert!(has_blob, "at {cut}: the comment's picture is there");
        }
        if has_blob {
            stored += 1;
            assert_eq!(store.attachment(&blob).expect("reads"), picture(2), "at {cut}");
        } else {
            without += 1;
            assert_gone(&store, blob);
        }
        assert_eq!(put(&store, 2, &picture(2)), blob);
        assert_eq!(store.attachment(&blob).expect("put again"), picture(2), "at {cut}");
        store.compact().expect("compact");
        let bytes = std::fs::read(&path).expect("the file");
        let copies = bytes.windows(64).filter(|w| *w == &picture(2)[..64]).count();
        store.close().expect("close");
        let store = open(&path);
        assert_eq!(store.attachment(&held).expect("reads"), picture(1), "at {cut}");
        assert_eq!(store.attachment(&blob).expect("reads"), picture(2), "at {cut}: {copies} copies");
    }
    assert!(without > 0 && stored > named && named > 0, "{without} without, {stored} stored, {named} named");
}

/// A trim of the pieces a picture lies in stores it again first; one nothing needs goes with them. With the pieces
/// still there, as a crash before their removal leaves them, the project reads the same.
#[test]
fn a_trim_keeps_the_attachments_still_needed() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p");
    let copy = |from: &Path, to: &Path| {
        std::fs::create_dir_all(to).expect("a folder");
        for f in ww_tape_fs::chain::piece_files(from).expect("the pieces") {
            let to = to.join(f.path.file_name().expect("a name"));
            if !to.exists() {
                std::fs::copy(&f.path, to).expect("copied");
            }
        }
    };
    let store = Store::open(&path, folder_options()).expect("open");
    let (kept, dropped) = (put(&store, 1, &picture(1)), put(&store, 2, &picture(2)));
    delete(&store, 2);
    store.cut().expect("cut");
    let later = put(&store, 3, &picture(3));
    store.cut().expect("cut");
    store.project().flush().expect("flush");
    let whole = root.path().join("whole");
    copy(&path, &whole);

    let read = |store: &Store, what: &str| {
        assert_eq!(store.attachment(&kept).expect(what), picture(1), "{what}");
        assert_eq!(store.attachment(&later).expect(what), picture(3), "{what}");
        assert_gone(store, dropped);
    };
    let removed = store.project().trim(1).expect("trim").removed;
    assert_eq!(removed, 1);
    read(&store, "after the trim");
    store.close().expect("close");
    let crashed = root.path().join("crashed");
    copy(&path, &crashed);
    copy(&whole, &crashed);
    read(&Store::open(&path, folder_options()).expect("open"), "reopened");
    read(&Store::open(&crashed, folder_options()).expect("open"), "with the pieces still there");
}

/// Every piece of a file states the wire before attachments until the first put, which an older build refuses from then
/// on; a closed file never opened again stays as it was.
#[test]
fn an_older_build_reads_a_file_until_it_holds_an_attachment() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let reads = |bytes: &[u8]| reads_wire(WIRE_WITHOUT_BLOBS, crate::format::wire_of(bytes));
    let store = open(&path);
    store.call(comment(&store, 1, Vec::new())).expect("a comment without a picture");
    store.cut().expect("cut");
    store.close().expect("close");
    let plain = std::fs::read(&path).expect("the file");
    assert!(crate::format::pieces(&plain).iter().all(|p| reads(p)), "a plain file");
    let store = open(&path);
    put(&store, 2, &picture(2));
    store.cut().expect("cut");
    store.call(comment(&store, 3, Vec::new())).expect("a comment");
    store.close().expect("close");
    let bytes = std::fs::read(&path).expect("the file");
    assert!(!reads(&bytes), "the whole file");
    let states: Vec<bool> = crate::format::pieces(&bytes).iter().map(|p| reads(p)).collect();
    assert_eq!(states.last(), Some(&false), "the pieces after the put too: {states:?}");
    let store = open(&path);
    store.cut().expect("cut");
    store.call(comment(&store, 4, Vec::new())).expect("a comment");
    store.close().expect("close");
    let bytes = std::fs::read(&path).expect("the file");
    assert!(!reads(crate::format::pieces(&bytes).last().expect("a piece")), "and those of a later open");
}

/// A file an older release wrote (wire w4.8) reads as before and takes an attachment.
#[test]
fn a_file_of_an_older_release_takes_an_attachment() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/w4_8_backfill/p.wwt");
    std::fs::copy(fixture, &path).expect("the fixture");
    let runs = {
        let store = Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh).expect("reads");
        store.project().state().runs
    };
    assert!(!runs.is_empty());
    let store = open(&path);
    let blob = put(&store, 1, &picture(1));
    store.close().expect("close");
    let store = open(&path);
    assert_eq!(store.attachment(&blob).expect("reads"), picture(1));
    let held = store.project().state().runs;
    assert!(runs.keys().all(|r| held.contains_key(r)), "its runs are there");
}

#[test]
fn a_caller_makes_no_blob_entry_of_its_own() {
    let root = tempfile::tempdir().expect("scratch");
    let project: ProjectFile = common::project(root.path());
    let stored = eventfull_core::StoredBlob {
        blob: BlobRef { hash: ContentHash([1; 32]), len: 1 },
        value: 0,
        parts: 2,
    };
    let drop = eventfull_core::DropBlobsOwned { hashes: vec![stored.blob.hash] };
    for call in [CallOwned::PutBlob(stored), CallOwned::DropBlobs(drop)] {
        assert!(matches!(refused(project.call(call)), Refused::OwnApi { .. }));
    }
}
