//! Clips (TL-163): the type round-trips, a linked pair is one item put, moved and undone in one entry each, and every
//! rule of a clip has its refusal.

use eventfull_core::*;
use shrink_wrap::prelude::*;

use crate::entries::{ACTOR, PROJECT};
use crate::round_trip::{rt, span, typed};

const EDIT: ClockKey = ClockKey(9);
const MEDIA: ClockKey = ClockKey(4);
const V1: TrackId = TrackId(101);
const A1: TrackId = TrackId(102);
const FRAMES: TrackId = TrackId(201);
const SOUND: TrackId = TrackId(202);

fn id(n: u64) -> EntryRef {
    EntryRef::Project(ProjectRef { project: PROJECT, ordinal: 2000 + n })
}

fn on(track: TrackId, a: i64, b: i64) -> AnchorOwned {
    AnchorOwned {
        clock: EDIT,
        place: Place::Span(span(a, b)),
        on: OnOwned::Track(track),
    }
}

fn source(anchor: u16, track: TrackId, a: i64, b: i64) -> ClipSource {
    ClipSource { anchor, track, clock: MEDIA, range: span(a, b) }
}

/// A picture and its sound from 5 s of the media, placed at 1 s of the edit for 2 s.
fn linked() -> ClipOwned {
    ClipOwned {
        name: "take 1".into(),
        colour: Some(Colour { r: 200, g: 120, b: 40, a: 255 }),
        sources: vec![source(0, FRAMES, 5_000, 7_000), source(1, SOUND, 5_000, 7_000)],
        effects: Vec::new(),
    }
}

fn item_of(n: u64, anchors: Vec<AnchorOwned>, clip: &ClipOwned) -> UserItemOwned {
    UserItemOwned {
        id: id(n),
        anchors,
        parent: None,
        payload: typed(CLIP_PATH, clip.to_ww_bytes_owned().expect("encodes")),
        based_on: None,
    }
}

fn pair(n: u64, at: i64) -> UserItemOwned {
    item_of(n, vec![on(V1, at, at + 2_000), on(A1, at, at + 2_000)], &linked())
}

fn put(m: &mut ProjectModel, item: UserItemOwned) -> Result<EntryRef, Refusal> {
    m.apply(Tick(0), ACTOR, &CallOwned::PutItem(item)).map(|(at, _)| at)
}

fn refused(item: UserItemOwned, want: Refusal) {
    let mut m = ProjectModel::new(PROJECT);
    assert_eq!(put(&mut m, item), Err(want));
    assert!(m.state.items.is_empty(), "a refused clip is not put");
}

#[test]
fn a_clip_round_trips_and_says_it_is_one() {
    let mut clip = linked();
    clip.effects.push(typed("Gain", vec![3, 1]));
    rt(&clip);
    let item = item_of(1, vec![on(V1, 1_000, 3_000), on(A1, 1_000, 3_000)], &clip);
    rt(&item);
    assert_eq!(item.clip().expect("a clip").expect("decodes"), clip);
    assert!(is_clip(&item.payload.ty));
    assert!(item.comment().is_none(), "a clip is no comment");
}

#[test]
fn a_linked_pair_is_put_moved_and_deleted_in_one_entry_each() {
    let mut m = ProjectModel::new(PROJECT);
    put(&mut m, pair(1, 1_000)).expect("put");
    assert_eq!(m.state.items.len(), 1, "picture and sound are one item");
    let moved = pair(1, 4_000);
    let (_, undo) = m.apply(Tick(0), ACTOR, &CallOwned::PutItem(moved.clone())).expect("moved");
    assert_eq!(undo, vec![CallOwned::PutItem(pair(1, 1_000))], "the move's inverse puts both anchors back");
    assert_eq!(m.state.items.get(&id(1)), Some(&moved));
    let undo = m.undo_next(ACTOR.id).expect("an edit to undo");
    m.apply(Tick(0), ACTOR, &undo).expect("undone");
    assert_eq!(m.state.items.get(&id(1)), Some(&pair(1, 1_000)), "an undo moves both back");
    m.apply(Tick(0), ACTOR, &CallOwned::DeleteItem(DeleteItem { id: id(1) })).expect("deleted");
    assert!(m.state.items.is_empty(), "a delete takes both");
}

#[test]
fn every_rule_of_a_clip_is_refused() {
    let bad = Refusal::User(UserRefusal::BadClip);
    let anchors = || vec![on(V1, 1_000, 3_000), on(A1, 1_000, 3_000)];
    let mut none = linked();
    none.sources.clear();
    refused(item_of(1, anchors(), &none), bad);
    let mut far = linked();
    far.sources.push(source(2, FRAMES, 0, 10));
    refused(item_of(1, anchors(), &far), bad);
    let mut instant = linked();
    instant.sources.first_mut().expect("a source").range = span(7, 7);
    refused(item_of(1, anchors(), &instant), bad);
    let at_tick = AnchorOwned { place: Place::At(Tick(1_000)), ..on(V1, 0, 1) };
    refused(item_of(1, vec![at_tick, on(A1, 1_000, 3_000)], &linked()), bad);
    let on_time = AnchorOwned { on: OnOwned::Time, ..on(V1, 1_000, 3_000) };
    refused(item_of(1, vec![on_time, on(A1, 1_000, 3_000)], &linked()), bad);
    let mut garbled = pair(1, 1_000);
    garbled.payload.value = vec![0xff; 3];
    refused(garbled, bad);
    let over = |l| Refusal::User(UserRefusal::OverLimit(l));
    let mut many = linked();
    many.sources = vec![source(0, FRAMES, 0, 10); CLIP_SOURCES_MAX + 1];
    refused(item_of(1, anchors(), &many), over(Limit::ClipSources));
    let mut effects = linked();
    effects.effects = vec![typed("Gain", vec![1]); CLIP_EFFECTS_MAX + 1];
    refused(item_of(1, anchors(), &effects), over(Limit::ClipEffects));
    let mut long = linked();
    long.name = "x".repeat(CLIP_NAME_BYTES_MAX + 1);
    refused(item_of(1, anchors(), &long), over(Limit::ClipNameBytes));
}
