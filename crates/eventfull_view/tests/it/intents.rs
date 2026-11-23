//! Edit intents turned into ops with their inverses.

use eventfull_core::{
    ActorId, AnchorOwned, ChangeOwned, LabelOwned, MarkerKind, MarkerOwned, OpId, OpKindOwned, Place, Tick, TrackId, UserItemOwned,
};
use eventfull_view::{EditIntent, IntentError, ItemVersion, OpStamp};
use shrink_wrap::prelude::*;

use crate::{item, span};

fn op_id(seq: u64) -> OpId {
    OpId { actor: ActorId(5), session: 77, seq }
}

/// The log's answer when every item is still at the version it was created at.
#[expect(clippy::unnecessary_wraps, reason = "the shape of the log's answer: none when gone")]
fn fresh(id: OpId) -> Option<ItemVersion> {
    Some(ItemVersion(id))
}

fn stamp(seq: u64) -> OpStamp {
    OpStamp { id: op_id(seq), wall: Tick(1_700_000_000_000_000_000) }
}

fn anchor(place: Place) -> AnchorOwned {
    AnchorOwned {
        clock: eventfull_time::ClockKey(1),
        place,
        track: Some(TrackId(3)),
        item: Some(item(3, 9)),
        field: "header.len".into(),
    }
}

fn marker() -> MarkerOwned {
    MarkerOwned {
        name: "clap".into(),
        colour: None,
        note: String::new(),
        kind: MarkerKind::Bookmark,
    }
}

/// The item a create op puts.
fn put(op: &eventfull_core::OpOwned) -> UserItemOwned {
    match &op.kind {
        OpKindOwned::Apply { changes } => match changes.as_slice() {
            [ChangeOwned::PutItem(item)] => item.clone(),
            other => panic!("one put, got {other:?}"),
        },
        other => panic!("apply, got {other:?}"),
    }
}

#[test]
fn create_marker_and_label() {
    let op = EditIntent::CreateMarker { anchor: anchor(Place::At(Tick(100))), marker: marker() }
        .into_op(stamp(0), &fresh)
        .expect("makes an op");
    assert_eq!(op.id, op_id(0));
    assert_eq!(op.inverse, [ChangeOwned::DeleteItem { id: op_id(0) }]);
    let created = put(&op);
    assert_eq!(created.id, op_id(0));
    assert_eq!(created.payload.ty.path, "Marker");
    assert_eq!(MarkerOwned::from_ww_bytes_owned(&created.payload.value).expect("decodes"), marker());

    let label = LabelOwned { text: "ack".into(), colour: None };
    let op = EditIntent::Label { anchor: anchor(Place::Span(span(0, 5))), label: label.clone() }
        .into_op(stamp(1), &fresh)
        .expect("makes an op");
    let created = put(&op);
    assert_eq!(created.payload.ty.path, "Label");
    assert_eq!(LabelOwned::from_ww_bytes_owned(&created.payload.value).expect("decodes"), label);
    assert_eq!(op.to_ww_bytes_owned().map(|b| !b.is_empty()), Ok(true), "the op encodes");
}

#[test]
fn move_resize_and_delete_carry_their_inverse() {
    let span_item = put(&EditIntent::CreateMarker { anchor: anchor(Place::Span(span(0, 10))), marker: marker() }
        .into_op(stamp(0), &fresh)
        .expect("op"));

    let read_at = ItemVersion::first(&span_item);
    let moved = EditIntent::Move { item: span_item.clone(), read_at, to: Place::Span(span(20, 30)) }
        .into_op(stamp(1), &fresh)
        .expect("op");
    let after = put(&moved);
    assert_eq!(after.id, span_item.id, "a move keeps the item's id");
    assert_eq!(after.anchor.place, Place::Span(span(20, 30)));
    assert_eq!((after.anchor.item, after.anchor.field.as_str()), (None, ""), "no longer on the exact item");
    assert_eq!(after.anchor.track, Some(TrackId(3)));
    assert_eq!(moved.inverse, [ChangeOwned::PutItem(span_item.clone())]);

    let resized = EditIntent::Resize { item: span_item.clone(), read_at, span: span(0, 50) }
        .into_op(stamp(2), &fresh)
        .expect("op");
    assert_eq!(put(&resized).anchor.place, Place::Span(span(0, 50)));
    assert_eq!(resized.inverse, [ChangeOwned::PutItem(span_item.clone())]);

    let deleted = EditIntent::Delete { item: span_item.clone(), read_at }.into_op(stamp(3), &fresh).expect("op");
    assert_eq!(deleted.kind, OpKindOwned::Apply { changes: vec![ChangeOwned::DeleteItem { id: span_item.id }] });
    assert_eq!(deleted.inverse, [ChangeOwned::PutItem(span_item.clone())]);

    assert_eq!(
        EditIntent::Move { item: span_item.clone(), read_at, to: Place::At(Tick(1)) }.into_op(stamp(4), &fresh),
        Err(IntentError::PlaceKind)
    );
    assert_eq!(
        EditIntent::Move { item: span_item.clone(), read_at, to: Place::Span(span(20, 35)) }.into_op(stamp(6), &fresh),
        Err(IntentError::LengthChanged)
    );
    assert_eq!(
        EditIntent::Resize { item: span_item.clone(), read_at, span: span(7, 7) }.into_op(stamp(7), &fresh),
        Err(IntentError::Instant)
    );
    let mut at_item = span_item;
    at_item.anchor.place = Place::At(Tick(1));
    assert_eq!(
        EditIntent::Resize { item: at_item, read_at, span: span(0, 1) }.into_op(stamp(5), &fresh),
        Err(IntentError::NotASpan)
    );
}

#[test]
fn a_stale_or_gone_edit_is_refused() {
    let item = put(&EditIntent::CreateMarker { anchor: anchor(Place::Span(span(0, 10))), marker: marker() }
        .into_op(stamp(0), &fresh)
        .expect("op"));
    let read_at = ItemVersion::first(&item);
    let moved_since = |id: OpId| (id == item.id).then_some(ItemVersion(op_id(9)));
    let gone = |_: OpId| None;
    let delete = EditIntent::Delete { item: item.clone(), read_at };
    let mv = EditIntent::Move { item: item.clone(), read_at, to: Place::Span(span(20, 30)) };
    let resize = EditIntent::Resize { item: item.clone(), read_at, span: span(0, 50) };
    for intent in [&delete, &mv, &resize] {
        assert_eq!(
            intent.into_op(stamp(1), &moved_since),
            Err(IntentError::Stale { item: item.id, read_at, now: ItemVersion(op_id(9)) })
        );
        assert_eq!(intent.into_op(stamp(1), &gone), Err(IntentError::Gone { item: item.id }));
        assert!(intent.into_op(stamp(1), &fresh).is_ok(), "at the version it was read at");
    }
    // After the edit lands, an edit made at the new version goes through.
    let now = |_: OpId| Some(ItemVersion(op_id(1)));
    let again = EditIntent::Delete { item, read_at: ItemVersion(op_id(1)) };
    assert!(again.into_op(stamp(2), &now).is_ok());
}
