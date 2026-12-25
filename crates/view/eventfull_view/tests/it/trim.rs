//! Trims and the clipboard of clips (TL-166, TL-167): an edge moves either way within what its source holds, the
//! linked anchor following unless unlinked; a copied pair pastes at the playhead, a cut takes it away, a duplicate
//! follows it and an Alt-drag leaves a copy; each step is one entry, undone in one.

use std::sync::Arc;

use eventfull_core::{
    Actor, ActorId, AnchorOwned, ClipOwned, ClipSource, ClockKey, EntryRef, MarkerKind, MarkerOwned, OnOwned, Place, Tick,
};
use eventfull_samples::store::{MEDIA_CLOCK, SampleStore};
use eventfull_store::Store;
use eventfull_view::clips::{Edge, Trim, clips_on, source_reach, trim_clip};
use eventfull_view::edit::{EditAction, EditCommand, EditError, Editor, Gesture, Handle, Target};
use eventfull_view::{EditIntent, IntentError};

use crate::span;

const HOST: Actor = Actor { id: ActorId(12), session: 1 };
/// The media's frames hold 1.6 s of their clock.
const HELD_NS: i64 = 1_600_000_000;
/// The level's samples, 1 ms apart, reach one tick past the last one's, at 1.599 s.
const LEVEL_NS: i64 = 1_599_000_001;

/// A clip's span and what its first source plays, ticks.
type ClipSpans = ((i64, i64), (i64, i64));

struct Edit {
    sample: SampleStore,
    clock: ClockKey,
    editor: Editor,
}

impl Edit {
    fn new() -> Self {
        let sample = SampleStore::with_clips(5).expect("a sample store");
        let clock = eventfull_samples::ns_clock().expect("the host clock").key();
        Self { sample, clock, editor: Editor::new(HOST, clock) }
    }

    fn store(&self) -> Arc<Store> {
        Arc::clone(&self.sample.store)
    }

    /// The camera's frames and level, `plays` of the media ns, at `at` host ns on both edit tracks.
    fn place(&mut self, at: (i64, i64), plays: (i64, i64)) -> EntryRef {
        let [v1, a1] = self.sample.edit.expect("edit tracks");
        let [frames, level] = self.sample.media.expect("the camera");
        let on = |track| AnchorOwned {
            clock: self.clock,
            place: Place::Span(span(at.0, at.1)),
            on: OnOwned::Track(track),
            run: None,
        };
        let source = |anchor, track| ClipSource {
            anchor,
            track,
            clock: MEDIA_CLOCK,
            range: span(plays.0, plays.1),
            run: None,
        };
        let clip = ClipOwned {
            name: "take".into(),
            colour: None,
            sources: vec![source(0, frames), source(1, level)],
            effects: Vec::new(),
        };
        let anchors = vec![on(v1), on(a1)];
        let store = self.store();
        self.editor.place_clip(&store, anchors, clip).expect("placed")
    }

    /// Each edit track's clips: their spans and what their sources play, in time order.
    fn clips(&self) -> [Vec<ClipSpans>; 2] {
        self.sample.edit.expect("edit tracks").map(|t| {
            clips_on(self.editor.items(), t, self.clock)
                .iter()
                .map(|c| {
                    let r = c.sources.first().expect("a source").range;
                    ((c.span.start().0, c.span.end().0), (r.start().0, r.end().0))
                })
                .collect()
        })
    }

    fn undo(&mut self) {
        let store = self.store();
        self.editor.run(&store, EditAction::Undo).expect("undone");
    }
}

fn trim(anchor: usize, edge: Edge, to: i64, linked: bool) -> Trim {
    Trim { anchor, edge, to: Tick(to), linked }
}

/// A source holds the ticks its track's samples or items reach, on its own clock only.
#[test]
fn a_source_reaches_what_its_track_holds() {
    let e = Edit::new();
    let [frames, level] = e.sample.media.expect("the camera");
    let store = e.store();
    assert_eq!(source_reach(&store, level, MEDIA_CLOCK), Some(span(0, LEVEL_NS)), "1600 samples of 1 ms");
    assert_eq!(source_reach(&store, frames, MEDIA_CLOCK), Some(span(0, HELD_NS)), "40 frames of 40 ms");
    assert_eq!(source_reach(&store, level, e.clock), None, "not on another clock");
}

/// The sound's end trims later and earlier, its picture following; past what the level holds it is refused, and its
/// start trims earlier within the media's start. Each is one entry, undone in one.
#[test]
fn an_edge_trims_either_way_within_its_source() {
    let mut e = Edit::new();
    let [frames, level] = e.sample.media.expect("the camera");
    let store = e.store();

    let id = e.place((100, 200), (1_000, 1_100));
    let placed = e.clips();
    e.editor.trim(&store, id, &trim(1, Edge::End, 250, true)).expect("trimmed").expect("an entry");
    let longer = e.clips();
    assert_eq!(
        longer,
        [vec![((100, 250), (1_000, 1_150))], vec![((100, 250), (1_000, 1_150))]],
        "both halves longer"
    );
    e.editor.trim(&store, id, &trim(1, Edge::End, 150, true)).expect("trimmed").expect("an entry");
    let shorter = e.clips();
    assert_eq!(shorter[1], vec![((100, 150), (1_000, 1_050))], "shorter");
    assert_eq!(shorter[0], shorter[1], "the picture follows");
    assert_eq!(e.editor.trim(&store, id, &trim(1, Edge::End, 150, true)).expect("no change"), None);

    let past = e.editor.trim(&store, id, &trim(1, Edge::End, HELD_NS, true));
    assert!(
        matches!(past, Err(EditError::Intent(IntentError::PastSource { track })) if track == level || track == frames),
        "{past:?}"
    );
    let turned = e.editor.trim(&store, id, &trim(1, Edge::End, 100, true));
    assert!(matches!(turned, Err(EditError::Intent(IntentError::Instant))), "{turned:?}");
    assert_eq!(e.clips(), shorter, "a refused trim changes nothing");

    e.editor.trim(&store, id, &trim(0, Edge::Start, 0, true)).expect("trimmed").expect("an entry");
    assert_eq!(e.clips()[0], vec![((0, 150), (900, 1_050))], "the start earlier");
    for want in [&shorter, &longer, &placed] {
        e.undo();
        assert_eq!(&e.clips(), want, "each trim undone in one step");
    }
}

/// An unlinked trim moves one anchor's edge: the item stays linked, its sound now longer than its picture; a linked trim
/// of the picture's end then moves only the picture, whose edge no longer lies with the sound's.
#[test]
fn an_unlinked_trim_moves_one_half() {
    let mut e = Edit::new();
    let store = e.store();
    let id = e.place((100, 200), (1_000, 1_100));
    e.editor.trim(&store, id, &trim(1, Edge::End, 300, false)).expect("trimmed");
    assert_eq!(e.clips(), [vec![((100, 200), (1_000, 1_100))], vec![((100, 300), (1_000, 1_200))]], "an L cut");
    assert_eq!(e.editor.items().len(), 1, "still one item");
    e.editor.trim(&store, id, &trim(0, Edge::End, 180, true)).expect("trimmed");
    assert_eq!(e.clips()[1], vec![((100, 300), (1_000, 1_200))], "the sound's end lies elsewhere");
    assert_eq!(e.clips()[0], vec![((100, 180), (1_000, 1_080))]);
}

/// A trim that grows into another clip of its track is refused; one at another speed lands on a source tick, rounded
/// down; a source with nothing held refuses every growth but allows a shrink.
#[test]
fn a_trim_keeps_clear_of_other_clips_and_rounds_down() {
    let mut e = Edit::new();
    let store = e.store();
    let first = e.place((100, 200), (1_000, 1_100));
    let next = e.place((300, 400), (1_000, 1_100));
    let over = e.editor.trim(&store, first, &trim(0, Edge::End, 350, true));
    assert!(matches!(over, Err(EditError::Intent(IntentError::Overlap { with })) if with == next), "{over:?}");

    let item = e.editor.item(first).expect("read").item.clone();
    let none = |_: &ClipSource| None;
    let shrunk = trim_clip(&item, &trim(0, Edge::End, 150, true), &none).expect("a shrink needs nothing held");
    assert_eq!(shrunk.anchors.first().map(|a| a.place), Some(Place::Span(span(100, 150))));
    let grown = trim_clip(&item, &trim(0, Edge::End, 250, true), &none);
    assert!(matches!(grown, Err(IntentError::PastSource { .. })), "{grown:?}");

    // three source ticks over two edit ticks: 1.5 a tick
    let fast = e.place((500, 600), (0, 150));
    let item = e.editor.item(fast).expect("read").item.clone();
    let held = |_: &ClipSource| Some(span(0, HELD_NS));
    let t = trim_clip(&item, &trim(0, Edge::End, 601, true), &held).expect("trimmed");
    let clip = t.clip().expect("a clip").expect("decodes");
    assert_eq!(clip.sources.first().map(|s| s.range), Some(span(0, 151)), "1.5 ticks rounded down");
}

/// A copied pair pastes at the playhead, on both its tracks, and is selected; a cut takes the original away; each is
/// one entry, undone in one. Paste with nothing copied does nothing.
#[test]
fn a_copied_pair_pastes_at_the_playhead() {
    let mut e = Edit::new();
    let store = e.store();
    let empty = e
        .editor
        .command(&store, EditCommand::Paste, &Target { cursor: Some(Tick(1_000)), ..Target::default() });
    assert!(matches!(empty, Ok(None)), "{empty:?}");
    let id = e.place((100, 200), (1_000, 1_100));
    e.editor.select(Some(id));
    e.editor.command(&store, EditCommand::Copy, &Target::default()).expect("copied");
    assert_eq!(e.editor.clipboard().items().len(), 1);
    let placed = e.clips();
    let at = Target { cursor: Some(Tick(500)), ..Target::default() };
    e.editor.command(&store, EditCommand::Paste, &at).expect("pasted").expect("an entry");
    let pasted = e.clips();
    let want = vec![((100, 200), (1_000, 1_100)), ((500, 600), (1_000, 1_100))];
    assert_eq!(pasted, [want.clone(), want], "a copy at the playhead on both tracks");
    let copy = e.editor.selected().expect("the copy selected");
    assert_ne!(copy, id);

    let over = e
        .editor
        .command(&store, EditCommand::Paste, &Target { cursor: Some(Tick(550)), ..Target::default() });
    assert!(matches!(over, Err(EditError::Intent(IntentError::Overlap { .. }))), "{over:?}");

    e.editor.select(Some(id));
    e.editor.command(&store, EditCommand::Cut, &Target::default()).expect("cut").expect("an entry");
    assert_eq!(e.clips()[0], vec![((500, 600), (1_000, 1_100))], "the original cut");
    e.editor
        .command(&store, EditCommand::Paste, &Target { cursor: Some(Tick(0)), ..Target::default() })
        .expect("pasted");
    assert_eq!(e.clips()[1], vec![((0, 100), (1_000, 1_100)), ((500, 600), (1_000, 1_100))], "the cut pasted");
    let after_cut = vec![((500, 600), (1_000, 1_100))];
    e.undo();
    assert_eq!(e.clips(), [after_cut.clone(), after_cut], "the paste undone in one step");
    e.undo();
    assert_eq!(e.clips(), pasted, "the cut undone in one step");
    e.undo();
    assert_eq!(e.clips(), placed, "the first paste undone in one step");
}

/// A duplicate follows its clip on its tracks; a marker's duplicate lies on it; a copied marker keeps its children's
/// tie to their parent's copy.
#[test]
fn a_duplicate_follows_its_clip_and_children_follow_their_parent() {
    let mut e = Edit::new();
    let store = e.store();
    let id = e.place((100, 200), (1_000, 1_100));
    e.editor.select(Some(id));
    e.editor
        .command(&store, EditCommand::Duplicate, &Target::default())
        .expect("duplicated")
        .expect("an entry");
    let want = vec![((100, 200), (1_000, 1_100)), ((200, 300), (1_000, 1_100))];
    assert_eq!(e.clips(), [want.clone(), want], "right after it");

    let marker = |name: &str| MarkerOwned {
        name: name.into(),
        colour: None,
        note: String::new(),
        kind: MarkerKind::Bookmark,
    };
    let anchor = AnchorOwned {
        clock: e.clock,
        place: Place::At(Tick(50)),
        on: OnOwned::Time,
        run: None,
    };
    let parent = e
        .editor
        .run(
            &store,
            EditAction::Intent(EditIntent::CreateMarker { anchor: anchor.clone(), marker: marker("parent") }),
        )
        .expect("a marker");
    let child = eventfull_view::ItemChange::New(eventfull_core::UserItemOwned {
        id: eventfull_view::ItemChange::placeholder(0),
        anchors: vec![anchor],
        parent: Some(parent),
        payload: eventfull_view::typed("Marker", &marker("child")).expect("encodes"),
        based_on: None,
        attachments: Vec::new(),
    });
    e.editor.edit_items(&store, vec![child]).expect("a child");
    assert!(e.editor.copy(&[parent]));
    assert_eq!(e.editor.clipboard().items().len(), 2, "the parent and its child");
    let before = e.editor.items().len();
    e.editor.paste(&store, Tick(70)).expect("pasted");
    assert_eq!(e.editor.items().len(), before + 2);
    let copy = e.editor.selected().expect("the parent's copy selected");
    let children: Vec<Place> = e
        .editor
        .items()
        .iter()
        .filter(|s| s.item.parent == Some(copy))
        .filter_map(|s| s.item.anchor())
        .map(|a| a.place)
        .collect();
    assert_eq!(children, vec![Place::At(Tick(70))], "the child's copy belongs to the parent's copy, at the paste");
}

/// A drag of a clip marked as a copy puts a copy where it is let go and leaves the clip; one entry.
#[test]
fn a_copying_drag_leaves_the_original() {
    let mut e = Edit::new();
    let store = e.store();
    let id = e.place((100, 200), (1_000, 1_100));
    let shown = e.editor.item(id).expect("read").clone();
    let mut g = Gesture::grab(shown.item, shown.version, Handle::Body, Tick(150)).expect("a gesture").copying();
    g.drag(Tick(450), 0.5);
    e.editor.begin(g);
    e.editor.finish(&store).expect("copied").expect("an entry");
    let want = vec![((100, 200), (1_000, 1_100)), ((400, 500), (1_000, 1_100))];
    assert_eq!(e.clips(), [want.clone(), want]);
    assert_ne!(e.editor.selected(), Some(id), "the copy selected");
    e.undo();
    assert_eq!(e.clips()[0], vec![((100, 200), (1_000, 1_100))], "undone in one step");
}

/// A trim drag follows the pointer and is refused when let go past what its source holds; the gesture shows the span
/// it would make.
#[test]
fn a_trim_drag_is_refused_past_its_source() {
    let mut e = Edit::new();
    let store = e.store();
    let id = e.place((100, 200), (LEVEL_NS - 100, LEVEL_NS));
    assert!(e.editor.begin_trim(&store, id, (1, Edge::End), true));
    e.editor.gesture_mut().expect("a trim").drag(Tick(260), 0.5);
    assert_eq!(e.editor.gesture().and_then(Gesture::place), Some(Place::Span(span(100, 260))));
    let past = e.editor.finish(&store);
    assert!(matches!(past, Err(EditError::Intent(IntentError::PastSource { .. }))), "{past:?}");
    assert!(e.editor.begin_trim(&store, id, (1, Edge::Start), true));
    e.editor.gesture_mut().expect("a trim").drag(Tick(150), 0.5);
    e.editor.finish(&store).expect("trimmed").expect("an entry");
    assert_eq!(e.clips()[1], vec![((150, 200), (LEVEL_NS - 50, LEVEL_NS))]);
    assert!(e.editor.begin_trim(&store, id, (1, Edge::End), true));
    e.editor.gesture_mut().expect("a trim").drag(Tick(201), 0.5);
    let past = e.editor.finish(&store);
    assert!(matches!(past, Err(EditError::Intent(IntentError::PastSource { .. }))), "a tick past: {past:?}");
}
