//! The editor over a store: each edit made under its actor and undone through the store's stack; drags as intents;
//! snapping; keys; conflicts picked in place and a delete reverted.

use eventfull_core::{
    Actor, ActorId, AnchorOwned, CallOwned, ClockKey, DeleteItem, EntryRef, GradeOwned, OnOwned, Place, ShapeOwned, Tick, TrackId,
    UserItemOwned,
};
use eventfull_store::{CallHook, HookVerdict, Refused, Store, StoreError, StoreOptions};
use eventfull_view::EditIntent;
use eventfull_view::edit::{
    Conflict, EditAction, EditCommand, EditError, EditKeys, Editor, Gesture, Handle, KeyChord, Pick, Snap, Target, Tool, UserPayload,
};

use crate::{item, span};

const CLOCK: ClockKey = ClockKey(1);
const WIDGET: Actor = Actor { id: ActorId(7), session: 1 };
const AGENT: Actor = Actor { id: ActorId(8), session: 2 };

fn store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().expect("a folder");
    let store = Store::open(&dir.path().join("p.wwt"), StoreOptions::deterministic()).expect("a store");
    (dir, store)
}

fn at(t: i64) -> Target {
    Target { cursor: Some(Tick(t)), ..Target::default() }
}

fn place(e: &Editor, id: EntryRef) -> Place {
    e.item(id).expect("the item").item.anchor().expect("anchored").place
}

/// A marker made by its key is named in place, moved, resized, deleted, and each step undone and redone by the
/// store's stack of the editor's actor.
#[test]
fn each_edit_and_its_undo() {
    let (_dir, store) = store();
    let mut e = Editor::new(WIDGET, CLOCK);
    let range = Target { range: Some(span(10, 20)), ..at(5) };
    let id = e.command(&store, EditCommand::Marker, &range).expect("made").expect("an entry");
    assert_eq!(place(&e, id), Place::Span(span(10, 20)), "on the selected range");
    assert_eq!(e.renaming(), Some((id, "")), "its name opens in place");
    "clap".clone_into(e.renaming_text().expect("renaming"));
    e.commit_rename(&store).expect("renamed");
    let named = &e.item(id).expect("there").payload;
    assert_eq!((named.text(), named.is_flag()), (Some("clap"), false));

    drag(&mut e, &store, id, Handle::Body, (12, 32));
    assert_eq!(place(&e, id), Place::Span(span(30, 40)), "moved by the grab");
    drag(&mut e, &store, id, Handle::End, (40, 55));
    assert_eq!(place(&e, id), Place::Span(span(30, 55)));

    e.select(Some(id));
    e.command(&store, EditCommand::Delete, &at(0)).expect("deleted");
    assert!(e.item(id).is_none());

    for (undone, want) in [("delete", span(30, 55)), ("resize", span(30, 40)), ("move", span(10, 20))] {
        e.run(&store, EditAction::Undo).expect(undone);
        assert_eq!(place(&e, id), Place::Span(want), "{undone} undone");
    }
    e.run(&store, EditAction::Undo).expect("rename undone");
    assert_eq!(e.item(id).expect("there").payload.text(), Some(""));
    e.run(&store, EditAction::Undo).expect("marker undone");
    assert!(e.item(id).is_none());
    e.run(&store, EditAction::Redo).expect("marker redone");
    assert!(e.item(id).is_some());
    assert_eq!(store.project().actor_of(id), Some(WIDGET.id), "made by the editor's actor");
    assert_eq!(store.project().undo_next(), None, "the open's own actor made no edit");
}

/// Flags, notes, labels and grades land on the hovered item when there is no range, else at the cursor; a grade key
/// on a selected grade steps its score.
#[test]
fn flags_notes_labels_and_grades_land_on_the_target() {
    let (_dir, store) = store();
    let mut e = Editor::new(WIDGET, CLOCK);
    let flag = e.command(&store, EditCommand::Flag, &at(7)).expect("made").expect("an entry");
    assert!(e.item(flag).expect("there").payload.is_flag());
    assert_eq!(place(&e, flag), Place::At(Tick(7)));
    e.command(&store, EditCommand::Cancel, &at(0)).expect("cancelled");
    assert_eq!(e.renaming(), None);

    let item = item(3, 9);
    let on_item = Target { item: Some((item, span(100, 110))), ..at(7) };
    let note = e.command(&store, EditCommand::Note, &on_item).expect("made").expect("an entry");
    let anchor = e.item(note).expect("there").item.anchor().expect("anchored");
    assert_eq!(
        (anchor.place, anchor.on.track(), anchor.on.item()),
        (Place::Span(span(100, 110)), Some(TrackId(3)), Some(item))
    );
    let label = e.command(&store, EditCommand::Label, &on_item).expect("made").expect("an entry");
    assert!(matches!(e.item(label).expect("there").payload, UserPayload::Label(_)));

    let grade = e.command(&store, EditCommand::GradeDown, &on_item).expect("made").expect("an entry");
    assert!(matches!(&e.item(grade).expect("there").payload, UserPayload::Grade(GradeOwned { score: -1, .. })));
    e.command(&store, EditCommand::GradeUp, &on_item).expect("stepped");
    e.command(&store, EditCommand::GradeUp, &on_item).expect("stepped");
    assert!(
        matches!(&e.item(grade).expect("there").payload, UserPayload::Grade(GradeOwned { score: 1, .. })),
        "the same grade"
    );
    assert_eq!(e.items().len(), 4);
}

/// A stroke and a rectangle drawn on a row are drawings anchored to the span they cover, x across it.
#[test]
fn a_drawing_on_a_row() {
    let (_dir, store) = store();
    let mut e = Editor::new(WIDGET, CLOCK);
    e.command(&store, EditCommand::DrawStroke, &at(0)).expect("tool");
    assert_eq!(e.tool(), Some(Tool::Stroke));
    let row = AnchorOwned {
        clock: CLOCK,
        place: Place::At(Tick(0)),
        on: OnOwned::Track(TrackId(3)),
        run: None,
    };
    e.begin(Gesture::draw(row.clone(), Tool::Stroke, Tick(100), 0.0));
    for (t, y) in [(150, 1.0), (200, 0.5)] {
        e.gesture_mut().expect("drawing").drag(Tick(t), y);
    }
    let id = e.finish(&store).expect("drawn").expect("an entry");
    assert_eq!(e.tool(), None, "a tool draws once");
    let shown = e.item(id).expect("there");
    let drawn = shown.item.anchor().expect("anchored");
    assert_eq!((drawn.place, drawn.on.track()), (Place::Span(span(100, 200)), Some(TrackId(3))));
    let UserPayload::Drawing(d) = &shown.payload else {
        panic!("a drawing")
    };
    let ShapeOwned::Stroke(points) = &d.shape else { panic!("a stroke") };
    let want = [(0.0, 0.0), (0.5, 1.0), (1.0, 0.5)];
    assert_eq!(points.len(), want.len());
    for (p, w) in points.iter().zip(want) {
        let (x, y) = p.fractions();
        assert!((x - w.0).abs() < 1e-4 && (y - w.1).abs() < 1e-4, "{x} {y} against {w:?}");
    }

    e.begin(Gesture::draw(row, Tool::Rect, Tick(10), 0.2));
    e.gesture_mut().expect("drawing").drag(Tick(30), 0.6);
    e.gesture_mut().expect("drawing").drag(Tick(20), 0.8);
    let id = e.finish(&store).expect("drawn").expect("an entry");
    assert_eq!(place(&e, id), Place::Span(span(10, 20)), "the last corner sets the span");
    assert!(e.finish(&store).expect("nothing").is_none(), "no drag, no edit");
}

/// Edges near a drag win by distance, then by the earlier tick; none past the snap distance.
#[test]
fn snapping_to_item_edges() {
    let mut s = Snap::default();
    s.add(100.0, Tick(1000));
    s.add(104.0, Tick(1040));
    s.add(96.0, Tick(960));
    assert_eq!(s.nearest(101.0, 6.0), Some((100.0, Tick(1000))));
    assert_eq!(s.nearest(98.0, 6.0), Some((96.0, Tick(960))), "a tie goes to the earlier tick");
    assert_eq!(s.nearest(120.0, 6.0), None);
}

/// Default keys parse and map to their commands; a host binds its own command in place of one.
#[test]
fn keys_bind_to_edit_commands() {
    let mut keys = EditKeys::default();
    let chord = |t| KeyChord::parse(t).expect("parses");
    assert_eq!(keys.command(&chord("M")), Some(EditCommand::Marker));
    assert_eq!(keys.command(&chord("Ctrl+Shift+Z")), Some(EditCommand::Redo));
    assert_eq!(KeyChord::parse("Hyper+Z"), None);
    keys.bind(chord("A"), EditCommand::Host("review.accept"));
    keys.bind(chord("G"), EditCommand::Host("review.good"));
    assert_eq!(keys.command(&chord("G")), Some(EditCommand::Host("review.good")));
    assert_eq!(keys.command(&chord("A")), Some(EditCommand::Host("review.accept")));
}

/// No two edit commands share a default key, and none takes a view command's key except the layout's undo and redo,
/// which an editing host binds elsewhere, and Escape, which cancels both; the clip keys among them (TL-164, TL-165).
#[test]
fn default_edit_keys_do_not_collide() {
    let keys = EditKeys::default();
    let chord = |t| KeyChord::parse(t).expect("parses");
    assert_eq!(keys.command(&chord("B")), Some(EditCommand::Blade));
    assert_eq!(keys.command(&chord("Ctrl+B")), Some(EditCommand::Split));
    assert_eq!(keys.command(&chord("Shift+Delete")), Some(EditCommand::RippleDelete));
    let mut seen = std::collections::BTreeSet::new();
    for spec in eventfull_view::edit::EDIT_COMMANDS {
        let Some(key) = spec.key else { continue };
        assert!(seen.insert(key), "{key} bound twice");
        let shared: Vec<&str> = eventfull_view::COMMANDS.iter().filter(|c| c.key == Some(key)).map(|c| c.id).collect();
        let allowed = matches!(spec.command, EditCommand::Undo | EditCommand::Redo | EditCommand::Cancel);
        assert!(shared.is_empty() || allowed, "{} takes {key} of {shared:?}", spec.id);
    }
}

/// A rename that meets another actor's rename keeps both texts to pick from; picking mine puts it over theirs, and
/// picking theirs keeps theirs.
#[test]
fn a_conflict_pick() {
    let (_dir, store) = store();
    let mut e = Editor::new(WIDGET, CLOCK);
    let id = e.command(&store, EditCommand::Marker, &at(5)).expect("made").expect("an entry");
    "mine".clone_into(e.renaming_text().expect("renaming"));
    let theirs = renamed(&e, id, "theirs");
    store.call_as(AGENT, CallOwned::PutItem(theirs.clone())).expect("the agent renames it");
    assert!(matches!(e.commit_rename(&store), Err(EditError::Conflict)));
    let [Conflict::Edited { mine: Some(mine), theirs: now, by, .. }] = e.conflicts() else {
        panic!("one conflict: {:?}", e.conflicts())
    };
    assert_eq!(text(mine), "mine");
    assert_eq!(now, &theirs);
    assert_eq!(*by, Some(AGENT.id));
    e.pick(&store, 0, Pick::Mine).expect("picked");
    assert_eq!(e.conflicts(), []);
    assert_eq!(e.item(id).expect("there").payload.text(), Some("mine"));

    e.rename(id);
    "mine again".clone_into(e.renaming_text().expect("renaming"));
    store.call_as(AGENT, CallOwned::PutItem(renamed(&e, id, "theirs again"))).expect("renamed again");
    assert!(matches!(e.commit_rename(&store), Err(EditError::Conflict)));
    e.pick(&store, 0, Pick::Theirs).expect("picked");
    assert_eq!(e.item(id).expect("there").payload.text(), Some("theirs again"));
}

/// A move of an item another actor deleted shows "deleted by" that actor; a revert brings it back with the move made.
#[test]
fn a_delete_reverted() {
    let (_dir, store) = store();
    let mut e = Editor::new(WIDGET, CLOCK);
    let id = e.command(&store, EditCommand::Flag, &at(5)).expect("made").expect("an entry");
    let s = e.item(id).expect("there").clone();
    let deleted = store.call_as(AGENT, CallOwned::DeleteItem(DeleteItem { id })).expect("the agent deletes it");
    let moved = EditIntent::Move { read_at: s.version, item: s.item, to: Place::At(Tick(50)) };
    assert!(matches!(e.run(&store, EditAction::Intent(moved)), Err(EditError::Conflict)));
    let [Conflict::Deleted { gone_by, by, item, .. }] = e.conflicts() else {
        panic!("one conflict")
    };
    assert_eq!((*gone_by, *by, *item), (deleted, Some(AGENT.id), id));
    e.pick(&store, 0, Pick::Mine).expect("reverted");
    assert_eq!(place(&e, id), Place::At(Tick(50)), "back, moved");
}

/// The project's hook vetoes an edit: nothing is made, and the editor says why.
#[test]
fn a_hook_vetoes_an_edit() {
    struct NoFlags;
    impl CallHook for NoFlags {
        fn check(&self, call: &CallOwned, actor: Actor, _: &eventfull_core::ProjectState) -> HookVerdict {
            match call {
                CallOwned::PutItem(i) if actor == WIDGET && UserPayload::of(&i.payload).is_flag() => HookVerdict::Veto("no flags here"),
                _ => HookVerdict::Accept,
            }
        }
    }
    let (_dir, store) = store();
    store.project().set_hook(Some(std::sync::Arc::new(NoFlags)));
    let mut e = Editor::new(WIDGET, CLOCK);
    let r = e.command(&store, EditCommand::Flag, &at(5));
    assert!(
        matches!(r, Err(EditError::Store(StoreError::Refused(Refused::Vetoed { why: "no flags here" })))),
        "{r:?}"
    );
    assert_eq!(e.items(), []);
}

/// A drag of item `id` by `handle` from the first tick to the second, let go.
fn drag(e: &mut Editor, store: &Store, id: EntryRef, handle: Handle, (from, to): (i64, i64)) {
    let s = e.item(id).expect("there").clone();
    e.begin(Gesture::grab(s.item, s.version, handle, Tick(from)).expect("anchored"));
    e.gesture_mut().expect("dragging").drag(Tick(to), 0.5);
    e.finish(store).expect("dragged").expect("an edit");
}

fn renamed(e: &Editor, id: EntryRef, name: &str) -> UserItemOwned {
    let s = e.item(id).expect("there");
    let payload = s.payload.with_text(name).expect("a marker").to_typed().expect("encodes").expect("typed");
    UserItemOwned { payload, ..s.item.clone() }
}

fn text(item: &UserItemOwned) -> String {
    UserPayload::of(&item.payload).text().expect("a text").to_owned()
}
