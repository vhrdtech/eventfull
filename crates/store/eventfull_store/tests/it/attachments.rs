//! Attachments (MRK-14): bytes stored once and read back checked, kept while an item or an undo needs them, gone at
//! the next compact or trim after that; through a copy, a spill, a cut file, a crash and damage.

use std::path::Path;
use std::sync::Arc;

use eventfull_core::{
    AnchorOwned, BlobRef, CallOwned, ContentHash, DeleteItem, EditItemsOwned, EntryRef, ItemEditOwned, Missing, OnOwned, Place, ProjectRef,
    Refusal, TypedItemOwned, UserItemOwned, WIRE_WITHOUT_BLOBS, reads_wire,
};
use eventfull_store::check::{Verdict, check};
use eventfull_store::{
    AttachmentLimits, Follow, MemoryBound, MissingReferences, ProjectFile, ProjectLayout, ProjectOptions, Refused, Store, StoreError,
    StoreOptions,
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
        anchors: vec![AnchorOwned {
            clock: HOST,
            place: Place::At(Tick(4)),
            on: OnOwned::Time,
            run: None,
        }],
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

/// Change a byte of `needle` in the file at `path`.
fn damage(path: &Path, needle: &[u8]) {
    let mut bytes = std::fs::read(path).expect("the file");
    let at = find(&bytes, needle) + 100;
    bytes[at] ^= 1;
    std::fs::write(path, &bytes).expect("damaged");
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
    damage(&path, &picture(1));
    let store = open(&path);
    assert!(matches!(store.attachment(&bad), Err(StoreError::Read(_))), "{:?}", store.attachment(&bad));
    assert_eq!(store.attachment(&good).expect("reads"), picture(2));
    assert_eq!(store.put_attachment(&picture(1)).expect("put again"), bad);
    assert_eq!(store.attachment(&bad).expect("healed"), picture(1));
    store.close().expect("close");
    assert_eq!(open(&path).attachment(&bad).expect("healed"), picture(1));
}

/// A screenshot of a large display is stored without a host raising a limit.
#[test]
fn a_large_picture_fits_the_default_limits() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = Store::open(&path, StoreOptions::deterministic()).expect("open");
    let large = sized(9, 24 << 20);
    let blob = put(&store, 1, &large);
    store.close().expect("close");
    assert_eq!(open(&path).attachment(&blob).expect("reads"), large);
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

/// The undo of an edit and of a delete bring the picture back, through a cut and a compact between; once undo is ended
/// the compact lets both go, and what stays reads on, also from a file of several parts.
#[test]
fn bytes_go_at_the_compact_after_no_item_and_no_undo_needs_them() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = Store::open(&path, StoreOptions::deterministic()).expect("open");
    let large = sized(9, 5 << 20);
    let old = put(&store, 1, &picture(1));
    let kept = put(&store, 2, &large);
    let new = put(&store, 1, &picture(3));
    let last = put(&store, 4, &picture(4));
    delete(&store, 1);

    store.cut().expect("cut");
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

    store.end_undo().expect("ended");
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

/// A picture went with a compact once no undo of that open needed it. The next open reads the entries again: the undo of the
/// delete is stepped over until the same picture is put once more.
#[test]
fn an_undo_brings_back_no_comment_whose_picture_is_gone() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    store.call(comment(&store, 1, Vec::new())).expect("a comment without one");
    let gone = put(&store, 2, &picture(2));
    delete(&store, 2);
    store.end_undo().expect("ended");
    assert_eq!(store.compact().expect("compact").attachments, [gone]);
    store.close().expect("close");

    let store = open(&path);
    let actor = eventfull_core::Actor { session: 0, ..StoreOptions::deterministic().project.actor };
    let step = store.undo_next_by(actor, eventfull_core::UndoKinds::NONE).expect("the first comment");
    assert_eq!(step.stepped_over.len(), 2, "the delete, and the put behind it");
    assert_eq!(
        store.attachment(&gone).map_err(|e| matches!(e, StoreError::Refused(Refused::NoAttachment { .. }))),
        Err(true)
    );
    assert_eq!(store.put_attachment(&picture(2)).expect("put again"), gone);
    store.undo().expect("the delete undone");
    let state = store.project().state();
    assert_eq!(state.items[&item_id(&store, 2)].attachments, [gone]);
    assert_eq!(store.attachment(&gone).expect("reads"), picture(2));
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

/// A closed base project under `root` with comments 1, 2, ... naming a picture each of `pictures`.
fn base_with(root: &Path, pictures: &[Vec<u8>]) -> Vec<BlobRef> {
    let store = open(&project_path(root));
    let blobs = (1..).zip(pictures).map(|(n, bytes)| put(&store, n, bytes)).collect();
    store.close().expect("close the base");
    blobs
}

/// The overlay at `path` on the base project under `base`.
fn open_over(path: &Path, base: &Path, options: StoreOptions) -> Store {
    let base = Store::open_read(&project_path(base), StoreOptions::deterministic(), Follow::OnRefresh).expect("the base");
    Store::open_on(path, options, Arc::new(base)).expect("the overlay")
}

/// The id of comment `n` of the base `over` rests on.
fn base_item(over: &Store, n: u64) -> EntryRef {
    let project = over.project().base().expect("a base");
    EntryRef::Project(ProjectRef { project, ordinal: 1000 + n })
}

/// Comment `n` of the base, as it is now but at `tick`: an edit that leaves its attachments.
fn moved(over: &Store, n: u64, tick: i64) -> UserItemOwned {
    let mut item = over.project().state().items[&base_item(over, n)].clone();
    item.anchors[0].place = Place::At(Tick(tick));
    item
}

/// How often `needle` starts in the project file at `path`.
fn copies(path: &Path, needle: &[u8]) -> usize {
    let bytes = std::fs::read(path).expect("the file");
    bytes.windows(64).filter(|w| *w == &needle[..64]).count()
}

/// A compact after a gather (CORE-248) lets go of no picture that an undo from before the gather brings back.
#[test]
fn a_compact_after_a_gather_keeps_what_an_undo_needs() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = project_path(dir.path());
    let gather = eventfull_store::GatherOptions { bytes_min: Bytes::new(0), times_min: 0, ..Default::default() };
    let project = ProjectOptions { gather, ..ProjectOptions::deterministic() };
    let options = StoreOptions { project, ..StoreOptions::deterministic() };
    let store = Store::open(&path, options.clone()).expect("open");
    let blob = put(&store, 1, &picture(1));
    delete(&store, 1);
    store.close().expect("gathered");

    let store = Store::open(&path, options).expect("open");
    assert_eq!(store.compact().expect("a compact").attachments, Vec::new());
    store.undo().expect("the delete undone");
    assert_eq!(store.attachment(&blob).expect("reads"), picture(1));
}

/// The base's comments edited, deleted, and deleted and undone in the overlay; then the base deletes them all and lets
/// their pictures go. The overlay reads each, also the one only an undo brings back, and holds each once.
#[test]
fn an_overlay_keeps_the_pictures_its_edits_and_their_undo_need() {
    let (base, over) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
    let blobs = base_with(base.path(), &[picture(1), picture(2), picture(3), picture(4)]);
    let path = project_path(over.path());
    let store = open_over(&path, base.path(), StoreOptions::deterministic());
    store.call(CallOwned::DeleteItem(DeleteItem { id: base_item(&store, 3) })).expect("deleted");
    store.undo().expect("the delete undone");
    for tick in [5, 6] {
        store.call(CallOwned::PutItem(moved(&store, 1, tick))).expect("edited");
    }
    store.call(CallOwned::DeleteItem(DeleteItem { id: base_item(&store, 2) })).expect("deleted");

    let below = open(&project_path(base.path()));
    for n in 1..=4 {
        delete(&below, n);
    }
    below.end_undo().expect("ended");
    assert_eq!(below.compact().expect("compact").attachments.len(), 4, "the base lets all go");
    below.close().expect("close");

    store.undo().expect("the delete undone");
    assert_eq!(store.project().state().items[&base_item(&store, 2)].attachments, [blobs[1]]);
    let read = |store: &Store| {
        for (n, blob) in (1..=3).zip(&blobs) {
            assert_eq!(store.attachment(blob).expect("the overlay's own"), picture(n), "picture {n}");
        }
    };
    read(&store);
    // this open still has the base as it was before its compact: where the bytes were, nothing reads
    store.attachment(&blobs[3]).expect_err("the base let it go");
    store.close().expect("close");
    for n in 1..=3 {
        assert_eq!(copies(&path, &picture(n)), 1, "picture {n} is stored once");
    }
    assert_eq!(copies(&path, &picture(4)), 0, "a comment the overlay never changed is the base's");
    let again = open_over(&path, base.path(), StoreOptions::deterministic());
    read(&again);
    assert_gone(&again, blobs[3]);
}

/// One entry that edits a base's comment and puts a new one, whose id comes from the entry's own.
#[test]
fn an_overlays_edit_with_a_new_item_keeps_the_pictures_too() {
    let (base, over) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
    let blobs = base_with(base.path(), &[picture(1)]);
    let path = project_path(over.path());
    let store = open_over(&path, base.path(), StoreOptions::deterministic());
    let actor = ProjectOptions::deterministic().actor;
    let edited = moved(&store, 1, 5);
    let mut new = None;
    let at = store
        .call_made_as(actor, |_, next| {
            let id = next.item_id(1).expect("room for an id");
            new = Some((next, id));
            let added = UserItemOwned { id, attachments: Vec::new(), ..edited.clone() };
            let edits = vec![ItemEditOwned::Put(edited), ItemEditOwned::Put(added)];
            Ok::<_, core::convert::Infallible>(CallOwned::EditItems(EditItemsOwned { edits }))
        })
        .expect("both in one entry");
    let (next, id) = new.expect("made");
    assert_eq!(at, next, "the entry is the one its maker was told");
    let state = store.project().state();
    assert!(state.items.contains_key(&id));
    assert!(state.blobs.contains_key(&blobs[0].hash), "the edited comment's picture is the overlay's");
    store.close().expect("close");
    assert_eq!(copies(&path, &picture(1)), 1);
}

/// The overlay's own copy of a picture is damaged and its base's is whole: the base's is read.
#[test]
fn a_damaged_copy_is_read_from_the_base_that_holds_it_whole() {
    let (base, over) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
    let blobs = base_with(base.path(), &[picture(1)]);
    let path = project_path(over.path());
    let store = open_over(&path, base.path(), StoreOptions::deterministic());
    let own = put(&store, 2, &picture(2));
    assert_eq!(put(&store, 3, &picture(1)), blobs[0]);
    store.close().expect("close");
    for n in 1..=2 {
        damage(&path, &picture(n));
    }
    let store = open_over(&path, base.path(), StoreOptions::deterministic());
    assert_eq!(store.attachment(&blobs[0]).expect("the base's"), picture(1));
    assert!(matches!(store.attachment(&own), Err(StoreError::Read(_))), "held nowhere else: its damage is told");
}

/// Pictures of many parts: an edit copies the base's into the overlay, and a copy damaged in its middle is read on from
/// the base's, the parts given before it not given again.
#[test]
fn a_picture_of_many_parts_is_copied_and_read_on_from_the_base() {
    const MIB: usize = 1 << 20;
    let (base, over) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
    let picture = sized(1, 5 * MIB + 3);
    let blobs = base_with(base.path(), core::slice::from_ref(&picture));
    let path = project_path(over.path());
    let store = open_over(&path, base.path(), StoreOptions::deterministic());
    store.call(CallOwned::PutItem(moved(&store, 1, 5))).expect("edited");
    assert!(store.project().state().blobs.contains_key(&blobs[0].hash), "the overlay holds its own");
    store.close().expect("close");
    drop(store);
    assert_eq!(copies(&path, &picture), 1);
    let listed = || StoreOptions {
        missing_references: MissingReferences::Listed,
        ..StoreOptions::deterministic()
    };
    let open_alone = || Store::open(&path, listed()).expect("without the base");
    let alone = open_alone();
    assert_eq!(alone.attachment(&blobs[0]).expect("without the base"), picture);
    drop(alone);
    damage(&path, &picture[2 * MIB + 1000..][..200]);
    assert!(
        matches!(open_alone().attachment(&blobs[0]), Err(StoreError::Read(_))),
        "the overlay's own is damaged"
    );
    let store = open_over(&path, base.path(), StoreOptions::deterministic());
    assert_eq!(store.attachment(&blobs[0]).expect("read on from the base's"), picture);
}

/// A base's picture that no longer reads: its comment still takes a new text, a delete and an undo.
#[test]
fn a_lost_picture_of_the_base_stops_no_edit_in_the_overlay() {
    let (base, over) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
    let blobs = base_with(base.path(), &[picture(1)]);
    damage(&project_path(base.path()), &picture(1));
    let store = open_over(&project_path(over.path()), base.path(), StoreOptions::deterministic());
    store.call(CallOwned::PutItem(moved(&store, 1, 5))).expect("edited");
    store.call(CallOwned::DeleteItem(DeleteItem { id: base_item(&store, 1) })).expect("deleted");
    store.undo().expect("undone");
    let state = store.project().state();
    assert_eq!(state.items[&base_item(&store, 1)].attachments, [blobs[0]]);
    assert!(state.blobs.is_empty(), "nothing wrong is stored");
    assert!(matches!(store.attachment(&blobs[0]), Err(StoreError::Read(_))));
}

/// The limit of all attachments refuses an edit whose picture doesn't fit, and writes nothing; the limit of one doesn't
/// apply to a base's.
#[test]
fn an_overlays_total_refuses_an_edit_and_its_limit_of_one_does_not() {
    let (base, over) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
    let blobs = base_with(base.path(), &[picture(1), picture(2)]);
    let mut options = StoreOptions::deterministic();
    let max = PICTURE_LEN as u64 * 3 / 2;
    options.project.attachments = AttachmentLimits { each: Bytes::new(100), total: Bytes::new(max) };
    let path = project_path(over.path());
    let store = open_over(&path, base.path(), options);
    store.call(CallOwned::PutItem(moved(&store, 1, 5))).expect("a picture above the limit of one");
    let before = store.project().state();
    let len = PICTURE_LEN as u64;
    let full = Refused::AttachmentsFull { bytes: len, held: len, max };
    assert_eq!(refused(store.call(CallOwned::PutItem(moved(&store, 2, 5)))), full);
    assert_eq!(refused(store.call(CallOwned::DeleteItem(DeleteItem { id: base_item(&store, 2) }))), full);
    let after = store.project().state();
    assert_eq!((after.items, after.blobs), (before.items, before.blobs), "a refused edit changes nothing");
    assert_eq!(store.attachment(&blobs[1]).expect("the base's"), picture(2));
    store.close().expect("close");
    assert_eq!((copies(&path, &picture(1)), copies(&path, &picture(2))), (1, 0));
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
    assert!(dropping.drops_oldest(), "until it is spilled");
    let path = root.path().join("dropping.wwt");
    dropping.spill(&path).expect("spill");
    assert!(!dropping.drops_oldest(), "a file keeps all");
    let blob = put(&dropping, 1, &picture(3));
    assert_eq!(dropping.attachment(&blob).expect("a file drops nothing"), picture(3));
    dropping.close().expect("close");
    drop(dropping);
    assert_eq!(open(&path).attachment(&blob).expect("reads"), picture(3));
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
        lane: 0,
    };
    let drop = eventfull_core::DropBlobsOwned { hashes: vec![stored.blob.hash] };
    for call in [CallOwned::PutBlob(stored), CallOwned::DropBlobs(drop)] {
        assert!(matches!(refused(project.call(call)), Refused::OwnApi { .. }));
    }
}
