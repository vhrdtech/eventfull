//! Edit intents turned into project calls with their inverses.

use eventfull_core::{
    Actor, ActorId, AnchorOwned, CallOwned, DeleteItem, EntryOwned, EntryRef, LabelOwned, MarkerKind, MarkerOwned, OnOwned, OpenId, Place,
    ProjectId, ProjectRef, Tick, TrackId, UserItemOwned,
};
use eventfull_view::{EditIntent, EntryStamp, IntentError, ItemVersion};
use shrink_wrap::prelude::*;

use crate::{item, span};

fn op_id(ordinal: u64) -> EntryRef {
    EntryRef::Project(ProjectRef { project: ProjectId([7; 16]), ordinal })
}

/// The log's answer when every item is still at the version it was created at.
#[expect(clippy::unnecessary_wraps, reason = "the shape of the log's answer: none when gone")]
fn fresh(id: EntryRef) -> Option<ItemVersion> {
    Some(ItemVersion(id))
}

fn stamp(ordinal: u64) -> EntryStamp {
    EntryStamp {
        id: op_id(ordinal),
        wall: Tick(1_700_000_000_000_000_000),
        actor: Actor { id: ActorId(5), session: 77 },
        open: OpenId(3),
    }
}

fn anchor(place: Place) -> AnchorOwned {
    AnchorOwned {
        clock: eventfull_time::ClockKey(1),
        place,
        on: OnOwned::Items { first: item(3, 9), count: 1, field: "header.len".into() },
        run: None,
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

/// The item an entry puts.
fn put(entry: &EntryOwned) -> UserItemOwned {
    match &entry.call {
        CallOwned::PutItem(item) => item.clone(),
        other => panic!("a put, got {other:?}"),
    }
}

#[test]
fn create_marker_and_label() {
    let op = EditIntent::CreateMarker { anchor: anchor(Place::At(Tick(100))), marker: marker() }
        .into_entry(stamp(0), &fresh)
        .expect("makes an op");
    assert_eq!((op.actor.id, op.open), (ActorId(5), OpenId(3)));
    assert_eq!(op.inverse, [CallOwned::DeleteItem(DeleteItem { id: op_id(0) })]);
    let created = put(&op);
    assert_eq!(created.id, op_id(0));
    assert_eq!(created.payload.ty.path, "Marker");
    assert_eq!(MarkerOwned::from_ww_bytes_owned(&created.payload.value).expect("decodes"), marker());

    let label = LabelOwned { text: "ack".into(), colour: None };
    let op = EditIntent::Label { anchor: anchor(Place::Span(span(0, 5))), label: label.clone() }
        .into_entry(stamp(1), &fresh)
        .expect("makes an op");
    let created = put(&op);
    assert_eq!(created.payload.ty.path, "Label");
    assert_eq!(LabelOwned::from_ww_bytes_owned(&created.payload.value).expect("decodes"), label);
    assert_eq!(op.to_ww_bytes_owned().map(|b| !b.is_empty()), Ok(true), "the entry encodes");
}

#[test]
fn move_resize_and_delete_carry_their_inverse() {
    let span_item = put(&EditIntent::CreateMarker { anchor: anchor(Place::Span(span(0, 10))), marker: marker() }
        .into_entry(stamp(0), &fresh)
        .expect("op"));

    let read_at = ItemVersion::first(&span_item);
    let moved = EditIntent::Move { item: span_item.clone(), read_at, to: Place::Span(span(20, 30)) }
        .into_entry(stamp(1), &fresh)
        .expect("op");
    let after = put(&moved);
    assert_eq!(after.id, span_item.id, "a move keeps the item's id");
    let moved_to = after.anchor().expect("anchored");
    assert_eq!(moved_to.place, Place::Span(span(20, 30)));
    assert_eq!(moved_to.on, OnOwned::Track(TrackId(3)), "no longer on the exact item, still on its track");
    assert_eq!(moved.inverse, [CallOwned::PutItem(span_item.clone())]);

    let resized = EditIntent::Resize { item: span_item.clone(), read_at, span: span(0, 50) }
        .into_entry(stamp(2), &fresh)
        .expect("op");
    assert_eq!(put(&resized).anchor().map(|a| a.place), Some(Place::Span(span(0, 50))));
    assert_eq!(resized.inverse, [CallOwned::PutItem(span_item.clone())]);

    let deleted = EditIntent::Delete { item: span_item.clone(), read_at }.into_entry(stamp(3), &fresh).expect("op");
    assert_eq!(deleted.call, CallOwned::DeleteItem(DeleteItem { id: span_item.id }));
    assert_eq!(deleted.inverse, [CallOwned::PutItem(span_item.clone())]);

    assert_eq!(
        EditIntent::Move { item: span_item.clone(), read_at, to: Place::At(Tick(1)) }.into_entry(stamp(4), &fresh),
        Err(IntentError::PlaceKind)
    );
    assert_eq!(
        EditIntent::Move { item: span_item.clone(), read_at, to: Place::Span(span(20, 35)) }.into_entry(stamp(6), &fresh),
        Err(IntentError::LengthChanged)
    );
    assert_eq!(
        EditIntent::Resize { item: span_item.clone(), read_at, span: span(7, 7) }.into_entry(stamp(7), &fresh),
        Err(IntentError::Instant)
    );
    let mut at_item = span_item;
    at_item.anchors.first_mut().expect("one anchor").place = Place::At(Tick(1));
    assert_eq!(
        EditIntent::Resize { item: at_item.clone(), read_at, span: span(0, 1) }.into_entry(stamp(5), &fresh),
        Err(IntentError::NotASpan)
    );
    at_item.anchors.clear();
    for intent in [
        EditIntent::Move { item: at_item.clone(), read_at, to: Place::At(Tick(2)) },
        EditIntent::Resize { item: at_item, read_at, span: span(0, 1) },
    ] {
        assert_eq!(
            intent.into_entry(stamp(8), &fresh),
            Err(IntentError::NoAnchor),
            "an item on no anchor stays where it is"
        );
    }
}

#[test]
fn a_stale_or_gone_edit_is_refused() {
    let item = put(&EditIntent::CreateMarker { anchor: anchor(Place::Span(span(0, 10))), marker: marker() }
        .into_entry(stamp(0), &fresh)
        .expect("op"));
    let read_at = ItemVersion::first(&item);
    let moved_since = |id: EntryRef| (id == item.id).then_some(ItemVersion(op_id(9)));
    let gone = |_: EntryRef| None;
    let delete = EditIntent::Delete { item: item.clone(), read_at };
    let mv = EditIntent::Move { item: item.clone(), read_at, to: Place::Span(span(20, 30)) };
    let resize = EditIntent::Resize { item: item.clone(), read_at, span: span(0, 50) };
    for intent in [&delete, &mv, &resize] {
        assert_eq!(
            intent.into_entry(stamp(1), &moved_since),
            Err(IntentError::Stale { item: item.id, read_at, now: ItemVersion(op_id(9)) })
        );
        assert_eq!(intent.into_entry(stamp(1), &gone), Err(IntentError::Gone { item: item.id }));
        assert!(intent.into_entry(stamp(1), &fresh).is_ok(), "at the version it was read at");
    }
    // After the edit lands, an edit made at the new version goes through.
    let now = |_: EntryRef| Some(ItemVersion(op_id(1)));
    let again = EditIntent::Delete { item, read_at: ItemVersion(op_id(1)) };
    assert!(again.into_entry(stamp(2), &now).is_ok());
}
