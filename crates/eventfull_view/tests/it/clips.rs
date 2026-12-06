//! Clips of edit tracks (TL-163): a host places, moves and removes linked clips on two tracks through the editor,
//! each step undone and redone by its actor, a reopened store shows the same clips, a clip never lies over another of
//! its track, and each source is drawn through the map of its range onto its span.

use eventfull_core::{Actor, ActorId, AnchorOwned, ClipOwned, ClipSource, ClockKey, EntryRef, OnOwned, Place, Tick, Ticks, TrackId};
use eventfull_store::{Store, StoreOptions};
use eventfull_view::clips::{ClipOn, clips_on, source_map};
use eventfull_view::edit::{EditAction, EditError, Editor, Gesture, Handle};
use eventfull_view::{EditIntent, IntentError};

use crate::span;

const EDIT: ClockKey = ClockKey(3);
const MEDIA: ClockKey = ClockKey(4);
const HOST: Actor = Actor { id: ActorId(11), session: 1 };
const V1: TrackId = TrackId(101);
const V2: TrackId = TrackId(103);
const A1: TrackId = TrackId(102);
const FRAMES: TrackId = TrackId(201);
const SOUND: TrackId = TrackId(202);

fn on(track: TrackId, a: i64, b: i64) -> AnchorOwned {
    AnchorOwned {
        clock: EDIT,
        place: Place::Span(span(a, b)),
        on: OnOwned::Track(track),
    }
}

/// A picture and its sound, `range` of the media, linked: anchor 0 on V1, anchor 1 on A1.
fn take(name: &str, (a, b): (i64, i64)) -> ClipOwned {
    let source = |anchor, track| ClipSource { anchor, track, clock: MEDIA, range: span(a, b) };
    ClipOwned {
        name: name.into(),
        colour: None,
        sources: vec![source(0, FRAMES), source(1, SOUND)],
        effects: Vec::new(),
    }
}

/// The spans of `track`'s clips as the editor last read them, in time order.
fn spans(e: &Editor, track: TrackId) -> Vec<(i64, i64)> {
    clips_on(e.items(), track, EDIT).iter().map(|c| (c.span.start().0, c.span.end().0)).collect()
}

/// Every track's clips, to compare a state with another.
fn tracks(e: &Editor) -> [Vec<(i64, i64)>; 3] {
    [spans(e, V1), spans(e, V2), spans(e, A1)]
}

#[test]
fn a_host_places_moves_and_removes_linked_clips_and_undoes_each_step() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("edit.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("a store");
    let mut e = Editor::new(HOST, EDIT);
    let first = e
        .place_clip(&store, vec![on(V1, 0, 2_000), on(A1, 0, 2_000)], take("one", (5_000, 7_000)))
        .expect("placed");
    let second = e
        .place_clip(&store, vec![on(V1, 3_000, 4_000), on(A1, 3_000, 4_000)], take("two", (9_000, 10_000)))
        .expect("placed");
    let placed = tracks(&e);
    assert_eq!(placed, [vec![(0, 2_000), (3_000, 4_000)], vec![], vec![(0, 2_000), (3_000, 4_000)]]);
    let lane: Vec<ClipOn> = clips_on(e.items(), A1, EDIT);
    assert!(lane.iter().all(|c| c.linked && c.anchor == 1), "the sound half of each pair");
    assert_eq!(
        lane.first().expect("a clip").sources.iter().map(|s| s.track).collect::<Vec<_>>(),
        vec![SOUND],
        "only its own anchor's source"
    );

    e.move_clip(&store, second, Ticks(500), None).expect("moved");
    let moved = tracks(&e);
    assert_eq!(
        moved,
        [vec![(0, 2_000), (3_500, 4_500)], vec![], vec![(0, 2_000), (3_500, 4_500)]],
        "both halves move"
    );
    e.move_clip(&store, first, Ticks(0), Some((0, V2))).expect("onto V2");
    let retracked = tracks(&e);
    assert_eq!(
        retracked,
        [vec![(3_500, 4_500)], vec![(0, 2_000)], vec![(0, 2_000), (3_500, 4_500)]],
        "its picture on V2"
    );
    e.delete(&store, second).expect("removed");
    let removed = tracks(&e);
    assert_eq!(removed, [vec![], vec![(0, 2_000)], vec![(0, 2_000)]], "a remove takes both halves");

    for (step, want) in [("remove", &retracked), ("track", &moved), ("move", &placed)] {
        e.run(&store, EditAction::Undo).unwrap_or_else(|err| panic!("{step} undone: {err}"));
        assert_eq!(&tracks(&e), want, "{step} undone in one step");
    }
    for (step, want) in [("move", &moved), ("track", &retracked), ("remove", &removed)] {
        e.run(&store, EditAction::Redo).unwrap_or_else(|err| panic!("{step} redone: {err}"));
        assert_eq!(&tracks(&e), want, "{step} redone in one step");
    }
    e.run(&store, EditAction::Undo).expect("remove undone again");
    let items = e.items().to_vec();
    drop(store);

    let reopened = Store::open(&path, StoreOptions::deterministic()).expect("reopened");
    let mut again = Editor::new(HOST, EDIT);
    again.refresh(&reopened);
    assert_eq!(tracks(&again), retracked, "the reopened store shows the same clips");
    assert_eq!(
        again.items().iter().map(|s| &s.item).collect::<Vec<_>>(),
        items.iter().map(|s| &s.item).collect::<Vec<_>>()
    );
    again.run(&reopened, EditAction::Undo).expect("the host's undo reaches across the reopen");
    assert_eq!(tracks(&again), moved);
}

#[test]
fn a_clip_never_lies_over_another_of_its_track() {
    let dir = tempfile::tempdir().expect("a folder");
    let store = Store::open(&dir.path().join("edit.wwt"), StoreOptions::deterministic()).expect("a store");
    let mut e = Editor::new(HOST, EDIT);
    let first = e
        .place_clip(&store, vec![on(V1, 0, 2_000), on(A1, 0, 2_000)], take("one", (0, 2_000)))
        .expect("placed");
    let over = e.place_clip(&store, vec![on(V2, 1_000, 3_000), on(A1, 1_000, 3_000)], take("two", (0, 2_000)));
    assert!(matches!(over, Err(EditError::Intent(IntentError::Overlap { with })) if with == first), "{over:?}");
    let next = e
        .place_clip(&store, vec![on(V1, 2_000, 3_000), on(A1, 2_000, 3_000)], take("two", (0, 1_000)))
        .expect("touching");
    let back = e.move_clip(&store, next, Ticks(-1), None);
    assert!(matches!(back, Err(EditError::Intent(IntentError::Overlap { with })) if with == first), "{back:?}");
    e.move_clip(&store, next, Ticks(0), Some((0, V2))).expect("its own place is clear");
    assert_eq!(e.items().len(), 2);
}

/// A drag of a clip by any handle moves it, every half alike: an end handle does not stretch it.
#[test]
fn a_drag_moves_a_clip_by_any_handle() {
    let dir = tempfile::tempdir().expect("a folder");
    let store = Store::open(&dir.path().join("edit.wwt"), StoreOptions::deterministic()).expect("a store");
    let mut e = Editor::new(HOST, EDIT);
    let id: EntryRef = e
        .place_clip(&store, vec![on(V1, 0, 2_000), on(A1, 0, 2_000)], take("one", (0, 2_000)))
        .expect("placed");
    let shown = e.item(id).expect("read").clone();
    let mut g = Gesture::grab(shown.item, shown.version, Handle::End, Tick(1_990)).expect("a gesture");
    g.drag(Tick(2_990), 0.5);
    assert!(matches!(g.clone().finish(), Some(EditIntent::MoveClip { by: Ticks(1_000), onto: None, .. })));
    e.begin(g);
    e.finish(&store).expect("moved").expect("an entry");
    assert_eq!(tracks(&e), [vec![(1_000, 3_000)], vec![], vec![(1_000, 3_000)]]);
}

/// A source plays its range over its span: at half speed, each media tick lands at two edit ticks from the span's
/// start, and nothing outside the range is mapped.
#[test]
fn a_source_is_drawn_through_its_range_onto_its_span() {
    let source = ClipSource {
        anchor: 0,
        track: FRAMES,
        clock: MEDIA,
        range: span(5_000, 6_000),
    };
    let map = source_map(&source, span(100, 2_100), EDIT).expect("a map");
    assert_eq!((map.from(), map.to()), (MEDIA, EDIT));
    for (media, edit) in [(5_000, 100), (5_500, 1_100), (5_999, 2_098)] {
        let seg = map.segment_at(Tick(media)).expect("in range");
        assert_eq!(seg.map_exact(Tick(media)), Some(Tick(edit)), "media {media}");
    }
    assert!(map.segment_at(Tick(4_999)).is_none() && map.segment_at(Tick(6_000)).is_none(), "only the range");
    assert!(source_map(&source, span(100, 100), EDIT).is_err(), "an instant has no map");
}
