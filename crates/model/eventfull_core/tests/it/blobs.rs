//! Bytes kept beside the items that name them (MRK-14): what a model says must stay, what it refuses, and the wire
//! version its file states.

use eventfull_core::*;
use shrink_wrap::prelude::*;

use crate::entries::{ACTOR, PROJECT};
use crate::round_trip::item_at;

fn blob(n: u8) -> BlobRef {
    BlobRef { hash: ContentHash([n; 32]), len: 10 }
}

fn put_blob(n: u8) -> CallOwned {
    CallOwned::PutBlob(StoredBlob { blob: blob(n), value: u64::from(n) * 2, parts: 2, lane: 0 })
}

fn item(attachments: Vec<BlobRef>) -> UserItemOwned {
    UserItemOwned {
        id: EntryRef::Project(ProjectRef { project: PROJECT, ordinal: 100 }),
        attachments,
        ..item_at(Place::At(Tick(4)))
    }
}

fn apply(m: &mut ProjectModel, call: &CallOwned) {
    m.apply(Tick(0), ACTOR, call).unwrap_or_else(|r| panic!("{call:?} refused: {r:?}"));
}

fn needed(m: &ProjectModel) -> Vec<u8> {
    m.needed_blobs().iter().map(|h| h.0[0]).collect()
}

/// An edit and a delete keep the bytes of what they took away while they can be undone; a cut ends that.
#[test]
fn bytes_are_needed_while_an_item_or_an_undo_names_them() {
    let mut m = ProjectModel::new(PROJECT);
    for n in 1..=3 {
        apply(&mut m, &put_blob(n));
    }
    assert_eq!(needed(&m), [] as [u8; 0], "no item names them");
    apply(&mut m, &CallOwned::PutItem(item(vec![blob(1)])));
    apply(&mut m, &CallOwned::PutItem(item(vec![blob(2)])));
    assert_eq!(needed(&m), [1, 2], "an undo of the edit names the first");
    assert_eq!(m.blob_users(blob(1).hash).count(), 0);
    assert_eq!(m.blob_users(blob(2).hash).count(), 1);
    let cut = m.compacted();
    assert_eq!(needed(&cut), [2], "the edit can't be undone after a cut");
    apply(&mut m, &CallOwned::DeleteItem(DeleteItem { id: item(Vec::new()).id }));
    assert_eq!(needed(&m), [1, 2], "an undo of the delete names the second");
    assert_eq!(needed(&m.compacted()), [] as [u8; 0]);
    assert_eq!(m.compacted().state.blobs.len(), 3, "a cut drops none itself");
}

#[test]
fn an_item_names_only_bytes_the_project_holds_or_those_it_named() {
    let mut m = ProjectModel::new(PROJECT);
    let names = |n: u8| CallOwned::PutItem(item(vec![blob(n)]));
    assert_eq!(m.check_attachments(&names(1)), Err(Refusal::Missing(Missing::Blob(blob(1)))));
    apply(&mut m, &put_blob(1));
    assert_eq!(m.check_attachments(&names(1)), Ok(()));
    let other_len = CallOwned::PutItem(item(vec![BlobRef { len: 11, ..blob(1) }]));
    assert!(m.check_attachments(&other_len).is_err(), "the same hash with another length is other bytes");
    apply(&mut m, &names(1));
    apply(&mut m, &CallOwned::DropBlobs(DropBlobsOwned { hashes: vec![blob(1).hash] }));
    assert_eq!(m.check_attachments(&names(1)), Ok(()), "an item whose bytes are lost still takes an edit");
}

/// What a call or its undo names and the project doesn't hold: the version an edit takes away, a deleted item's
/// children, and what the entry an undo names would bring back.
#[test]
fn blobs_a_call_or_its_undo_names_are_told_until_held() {
    let mut m = ProjectModel::new(PROJECT);
    let unheld = |m: &ProjectModel, call: &CallOwned| m.unheld_blobs(call).iter().map(|b| b.hash.0[0]).collect::<Vec<_>>();
    let id = item(Vec::new()).id;
    let reply = EntryRef::Project(ProjectRef { project: PROJECT, ordinal: 101 });
    apply(&mut m, &CallOwned::PutItem(item(vec![blob(1)])));
    apply(&mut m, &CallOwned::PutItem(UserItemOwned { id: reply, parent: Some(id), ..item(vec![blob(2)]) }));
    let edit = CallOwned::PutItem(item(vec![blob(3)]));
    let delete = CallOwned::DeleteItem(DeleteItem { id });
    assert_eq!(unheld(&m, &edit), [1, 3]);
    assert_eq!(unheld(&m, &delete), [1, 2]);
    let edits = vec![ItemEditOwned::Delete(DeleteItem { id: reply })];
    assert_eq!(unheld(&m, &CallOwned::EditItems(EditItemsOwned { edits })), [2]);
    let (of, _) = m.apply(Tick(0), ACTOR, &delete).expect("deleted");
    assert_eq!(unheld(&m, &CallOwned::Undo(Undo { of })), [1, 2]);
    apply(&mut m, &put_blob(1));
    assert_eq!(unheld(&m, &CallOwned::Undo(Undo { of })), [2]);
}

#[test]
fn too_many_attachments_are_refused_and_no_length_is() {
    let mut m = ProjectModel::new(PROJECT);
    let over = |limit| Refusal::User(UserRefusal::OverLimit(limit));
    let large = StoredBlob {
        blob: BlobRef { len: u64::MAX, ..blob(1) },
        value: 0,
        parts: 2,
        lane: 0,
    };
    apply(&mut m, &CallOwned::PutBlob(large));
    let many = CallOwned::PutItem(item(vec![blob(1); ATTACHMENTS_MAX + 1]));
    assert_eq!(m.apply(Tick(0), ACTOR, &many).expect_err("too many"), over(Limit::Attachments));
}

/// The limits hold for slots read from a file as for calls: a read takes no memory they don't bound.
#[test]
fn slots_above_the_limits_are_refused() {
    let slot = |hash: ContentHash, len: u64| {
        let stored = StoredBlob { blob: BlobRef { hash, len }, value: 0, parts: 2, lane: 0 };
        (SlotKey::Blob(hash), SlotOwned::Blob(stored))
    };
    let made = |slots: Vec<(SlotKey, SlotOwned)>| ProjectModel::from_slots(PROJECT, slots).map(|m| m.state.blobs.len());
    let one = blob(1).hash;
    assert_eq!(made(vec![slot(one, u64::MAX)]), Ok(1), "no length is above a limit");
    let hash = |n: usize| {
        let mut h = [0; 32];
        h[..8].copy_from_slice(&(n as u64).to_le_bytes());
        ContentHash(h)
    };
    let many = |count: usize| (0..count).map(|n| slot(hash(n), 1)).collect();
    assert_eq!(made(many(BLOBS_MAX)), Ok(BLOBS_MAX));
    assert_eq!(made(many(BLOBS_MAX + 1)), Err(SlotKey::Blob(hash(BLOBS_MAX))));
}

#[test]
fn a_file_states_a_newer_wire_only_for_attachments() {
    assert!(reads_wire(VERSION, Some(WIRE_WITHOUT_BLOBS)), "this build reads the files it writes without them");
    assert!(!reads_wire(WIRE_WITHOUT_BLOBS, Some(VERSION)), "a build before them refuses the others");
    let mut m = ProjectModel::new(PROJECT);
    apply(&mut m, &CallOwned::PutItem(item(Vec::new())));
    assert_eq!(m.wire(), WIRE_WITHOUT_BLOBS);
    apply(&mut m, &put_blob(1));
    assert_eq!(m.wire(), WIRE_OF_OWNED_CLOCKS);
}

/// A blob an older build would not find or not take: a long one, and one on a lane of its own.
#[test]
fn a_file_with_a_large_blob_or_a_lane_states_the_wire_of_both() {
    let stored = |len, lane| StoredBlob { blob: BlobRef { len, ..blob(1) }, value: 0, parts: 2, lane };
    let cases = [
        (stored(LARGE_BLOB_BYTES, 0), WIRE_OF_OWNED_CLOCKS),
        (stored(LARGE_BLOB_BYTES + 1, 0), WIRE_OF_LARGE_BLOBS),
        (stored(1, 1), WIRE_OF_LARGE_BLOBS),
    ];
    for (stored, wire) in cases {
        let mut m = ProjectModel::new(PROJECT);
        let call = CallOwned::PutBlob(stored);
        assert_eq!(call.wire(), wire, "{stored:?}");
        apply(&mut m, &call);
        assert_eq!(m.wire(), wire, "{stored:?}");
    }
}

/// [UserItem] as wire w4.16 wrote it, before [UserItem::attachments].
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq))]
struct UserItemBefore<'i> {
    id: EntryRef,
    anchors: RefVec<'i, Anchor<'i>>,
    parent: Option<EntryRef>,
    payload: TypedItem<'i>,
    based_on: Option<ItemRef>,
}

/// An item of wire w4.16 reads as one of no attachments, and one of none is written in the bytes w4.16 wrote and at most
/// one more.
#[test]
fn an_item_before_attachments_reads_as_one_without() {
    let now = item(Vec::new());
    let old = UserItemBeforeOwned {
        id: now.id,
        anchors: now.anchors.clone(),
        parent: now.parent,
        payload: now.payload.clone(),
        based_on: now.based_on,
    };
    let old = old.to_ww_bytes_owned().expect("encodes");
    assert_eq!(UserItemOwned::from_ww_bytes_owned(&old).expect("reads"), now);
    let bytes = now.to_ww_bytes_owned().expect("encodes");
    assert!(bytes.len() <= old.len() + 1, "{} bytes, {} before", bytes.len(), old.len());
    let with = item(vec![blob(1), blob(2)]);
    let read = UserItemOwned::from_ww_bytes_owned(&with.to_ww_bytes_owned().expect("encodes")).expect("reads");
    assert_eq!(read, with);
}
