//! Clips (TL-163): the type round-trips, a linked pair is one item put, moved and undone in one entry each, and every
//! rule of a clip has its refusal. Several clips change in one entry (TL-164, TL-165): all or none, one undo.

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
        run: None,
    }
}

fn source(anchor: u16, track: TrackId, a: i64, b: i64) -> ClipSource {
    ClipSource { anchor, track, clock: MEDIA, range: span(a, b), run: None }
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
        attachments: Vec::new(),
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

fn edit(m: &mut ProjectModel, edits: Vec<ItemEditOwned>) -> Result<(EntryRef, Vec<CallOwned>), Refusal> {
    m.apply(Tick(0), ACTOR, &CallOwned::EditItems(EditItemsOwned { edits }))
}

fn undo(m: &mut ProjectModel) {
    let undo = m.undo_next(ACTOR.id).expect("an edit to undo");
    m.apply(Tick(0), ACTOR, &undo).expect("undone");
}

#[test]
fn a_split_puts_both_pieces_in_one_entry_and_one_undo_joins_them() {
    let mut m = ProjectModel::new(PROJECT);
    put(&mut m, pair(1, 1_000)).expect("put");
    let before = m.state.items.clone();
    let next = m.next_ref(EntryTrack::Project);
    let mut left = pair(1, 1_000);
    for a in &mut left.anchors {
        a.place = Place::Span(span(1_000, 1_500));
    }
    let mut right = item_of(0, vec![on(V1, 1_500, 3_000), on(A1, 1_500, 3_000)], &linked());
    right.id = next.item_id(1).expect("room for an item id");
    let (at, _) = edit(&mut m, vec![ItemEditOwned::Put(left.clone()), ItemEditOwned::Put(right.clone())]).expect("split");
    assert_eq!(at, next);
    assert_eq!(m.state.items.get(&id(1)), Some(&left));
    assert_eq!(m.state.items.get(&right.id), Some(&right));
    assert_eq!(m.item_version(id(1)), Some(at), "the split is the left piece's version");
    assert_eq!(m.item_version(right.id), Some(at), "and the new piece's");
    undo(&mut m);
    assert_eq!(m.state.items, before, "one undo joins the pieces again");
    let redo = m.redo_next(ACTOR.id).expect("an undo to redo");
    m.apply(Tick(0), ACTOR, &redo).expect("redone");
    assert_eq!(m.state.items.len(), 2, "a redo splits again");
}

#[test]
fn a_ripple_deletes_and_moves_in_one_entry() {
    let mut m = ProjectModel::new(PROJECT);
    for (n, at) in [(1, 0), (2, 2_000), (3, 4_000)] {
        put(&mut m, pair(n, at)).expect("put");
    }
    let before = m.state.items.clone();
    let edits = vec![ItemEditOwned::Delete(DeleteItem { id: id(2) }), ItemEditOwned::Put(pair(3, 2_000))];
    edit(&mut m, edits).expect("rippled");
    assert_eq!(m.state.items.len(), 2);
    assert_eq!(m.state.items.get(&id(3)), Some(&pair(3, 2_000)), "the later clip closes the gap");
    undo(&mut m);
    assert_eq!(m.state.items, before, "one undo brings the clip back and the later one with it");
}

#[test]
fn a_refused_edit_changes_nothing() {
    let mut m = ProjectModel::new(PROJECT);
    put(&mut m, pair(1, 0)).expect("put");
    put(&mut m, pair(2, 2_000)).expect("put");
    let before = m.state.items.clone();
    let gone = Refusal::Missing(Missing::Entry(id(9)));
    let edits = vec![
        ItemEditOwned::Delete(DeleteItem { id: id(1) }),
        ItemEditOwned::Put(pair(2, 5_000)),
        ItemEditOwned::Delete(DeleteItem { id: id(9) }),
    ];
    assert_eq!(edit(&mut m, edits), Err(gone));
    assert_eq!(m.state.items, before, "the edits before the refused one are taken back");
    let foreign = item_of(7, vec![on(V1, 0, 10)], &ClipOwned { sources: vec![source(0, FRAMES, 0, 10)], ..linked() });
    assert_eq!(
        edit(&mut m, vec![ItemEditOwned::Put(foreign.clone())]),
        Err(Refusal::User(UserRefusal::ForeignId { id: foreign.id })),
        "a new item takes the id its edit's place gives"
    );
    let many = vec![ItemEditOwned::Delete(DeleteItem { id: id(1) }); EDIT_ITEMS_MAX + 1];
    assert_eq!(edit(&mut m, many), Err(Refusal::User(UserRefusal::OverLimit(Limit::EditItems))));
    assert_eq!(m.state.items, before);
}

#[test]
fn an_edit_puts_back_an_item_deleted_before() {
    let mut m = ProjectModel::new(PROJECT);
    put(&mut m, pair(1, 0)).expect("put");
    m.apply(Tick(0), ACTOR, &CallOwned::DeleteItem(DeleteItem { id: id(1) })).expect("deleted");
    edit(&mut m, vec![ItemEditOwned::Put(pair(1, 500))]).expect("an item the project held keeps its id");
    assert_eq!(m.state.items.get(&id(1)), Some(&pair(1, 500)));
}
