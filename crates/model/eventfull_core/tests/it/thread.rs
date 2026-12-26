//! Comment threads (MRK-5) and items on many anchors (MRK-7): the new types round-trip, a thread is deleted with its
//! replies in one entry and undone whole, and every rule of user items has its refusal.

use eventfull_core::*;
use shrink_wrap::prelude::*;

use crate::entries::{ACTOR, PROJECT};
use crate::round_trip::{anchor, item, rt, run, typed};

const OTHER: Actor = Actor { id: ActorId(2), session: 9 };

pub(crate) fn id(n: u64) -> EntryRef {
    EntryRef::Project(ProjectRef { project: PROJECT, ordinal: 1000 + n })
}

fn comment_of(text: &str, tags: &[&str], state: Option<ThreadState>) -> CommentOwned {
    CommentOwned {
        text: text.into(),
        tags: tags.iter().map(|t| (*t).to_owned()).collect(),
        state,
    }
}

/// Comment `n` with `text`, a reply to `parent` when one is named, on a span of time.
pub(crate) fn comment(n: u64, parent: Option<u64>, text: &str) -> UserItemOwned {
    with_comment(n, parent, &comment_of(text, &[], None))
}

fn with_comment(n: u64, parent: Option<u64>, c: &CommentOwned) -> UserItemOwned {
    let anchors = if parent.is_some() {
        Vec::new()
    } else {
        vec![AnchorOwned { on: OnOwned::Time, ..anchor() }]
    };
    UserItemOwned {
        id: id(n),
        anchors,
        parent: parent.map(id),
        payload: typed("Comment", c.to_ww_bytes_owned().expect("encodes")),
        based_on: None,
        attachments: Vec::new(),
    }
}

#[expect(clippy::needless_pass_by_value, reason = "each call is built where it is applied")]
fn apply(m: &mut ProjectModel, actor: Actor, call: CallOwned) -> EntryRef {
    m.apply(Tick(0), actor, &call).unwrap_or_else(|r| panic!("{call:?} refused: {r:?}")).0
}

fn put(m: &mut ProjectModel, actor: Actor, item: UserItemOwned) -> Result<EntryRef, Refusal> {
    m.apply(Tick(0), actor, &CallOwned::PutItem(item)).map(|(at, _)| at)
}

fn refused(m: &mut ProjectModel, item: UserItemOwned, want: UserRefusal) {
    let before = m.state.clone();
    assert_eq!(put(m, ACTOR, item), Err(Refusal::User(want)));
    assert_eq!(m.state, before, "a refused put changes nothing");
}

/// A project with two actors defined.
fn two_actors() -> ProjectModel {
    let mut m = ProjectModel::new(PROJECT);
    for (actor, name) in [(ACTOR, "Ana"), (OTHER, "Bo")] {
        let def = ActorDefOwned { id: actor.id, name: name.into(), kind: ActorKind::Person };
        apply(&mut m, actor, CallOwned::DefineActor(def));
    }
    m
}

#[test]
fn new_types_round_trip() {
    let first = ItemRef { run: run(1), track: TrackId(5), ordinal: 7 };
    for on in [
        OnOwned::Time,
        OnOwned::Track(TrackId(5)),
        OnOwned::Items { first, count: u64::MAX, field: "payload.crc".into() },
        OnOwned::User(id(1)),
    ] {
        rt(&AnchorOwned { on: on.clone(), ..anchor() });
        rt(&on);
    }
    let anchors = vec![
        anchor(),
        AnchorOwned {
            place: Place::At(Tick(-3)),
            on: OnOwned::Track(TrackId(9)),
            ..anchor()
        },
    ];
    rt(&UserItemOwned { anchors, parent: Some(id(1)), ..item() });
    rt(&UserItemOwned { anchors: Vec::new(), ..item() });
    for state in [None, Some(ThreadState::Resolved), Some(ThreadState::Reopened)] {
        rt(&comment_of("see [1] @Bo #rf", &["rf", "todo"], state));
    }
    rt(&ThreadState::Resolved);
    rt(&ActorDefOwned { id: ActorId(4), name: "Dana".into(), kind: ActorKind::Agent });
    for r in [
        UserRefusal::ParentGone { parent: id(1) },
        UserRefusal::Nested { parent: id(2) },
        UserRefusal::OverLimit(Limit::Anchors),
        UserRefusal::OverLimit(Limit::TextBytes),
        UserRefusal::OverLimit(Limit::Tags),
        UserRefusal::OverLimit(Limit::TagBytes),
        UserRefusal::OverLimit(Limit::ActorNameBytes),
        UserRefusal::OverLimit(Limit::Items),
        UserRefusal::Malformed,
        UserRefusal::ForeignId { id: id(3) },
    ] {
        rt(&Refusal::User(r));
    }
}

/// A comment's bytes read borrowed, as a lane reads them.
#[test]
fn a_comment_reads_borrowed() {
    let bytes = comment_of("looks clipped", &["rf"], Some(ThreadState::Resolved))
        .to_ww_bytes_owned()
        .expect("encodes");
    let read = Comment::from_ww_bytes(&bytes).expect("decodes borrowed");
    assert_eq!(read.text, "looks clipped");
    assert_eq!(read.tags.iter().map(|t| t.expect("decodes")).collect::<Vec<_>>(), ["rf"]);
    assert_eq!(read.state, Some(ThreadState::Resolved));
}

/// An actor's definition names it; a later one renames it; neither enters an undo stack.
#[test]
fn actors_are_named() {
    let mut m = two_actors();
    assert_eq!(m.actor_name(ACTOR.id), Some("Ana"));
    assert_eq!(m.actor_name(OTHER.id), Some("Bo"));
    assert_eq!(m.actor_name(ActorId(77)), None);
    apply(
        &mut m,
        ACTOR,
        CallOwned::DefineActor(ActorDefOwned { id: ACTOR.id, name: "Ana K".into(), kind: ActorKind::Person }),
    );
    assert_eq!(m.actor_name(ACTOR.id), Some("Ana K"));
    assert_eq!(m.undo_next(ACTOR.id), None, "a definition is not undone");
}

/// A thread with replies from two actors, its root deleted by one entry, undone: the same state and the same children.
/// A reply's own undo under that delete is refused.
#[test]
fn a_thread_deleted_and_undone_comes_back_whole() {
    let mut m = two_actors();
    apply(&mut m, ACTOR, CallOwned::PutItem(comment(1, None, "what is this spike?")));
    apply(&mut m, OTHER, CallOwned::PutItem(comment(2, Some(1), "the fan, @Ana")));
    let answer = apply(&mut m, ACTOR, CallOwned::PutItem(comment(3, Some(1), "thanks")));
    let resolve = with_comment(4, Some(1), &comment_of("", &[], Some(ThreadState::Resolved)));
    apply(&mut m, OTHER, CallOwned::PutItem(resolve));
    assert_eq!(m.children(id(1)).collect::<Vec<_>>(), [id(2), id(3), id(4)]);
    let before = m.state.clone();

    let delete = apply(&mut m, OTHER, CallOwned::DeleteItem(DeleteItem { id: id(1) }));
    assert!(m.state.items.is_empty(), "the root and its replies are gone");
    assert_eq!(m.children(id(1)).count(), 0);
    assert_eq!(
        m.apply(Tick(0), ACTOR, &CallOwned::Undo(Undo { of: answer })),
        Err(Refusal::ChangedSince { of: answer, by: delete }),
        "the delete took the reply"
    );

    apply(&mut m, OTHER, CallOwned::Undo(Undo { of: delete }));
    assert_eq!(m.state, before);
    assert_eq!(m.children(id(1)).collect::<Vec<_>>(), [id(2), id(3), id(4)]);
    for n in 2..=4 {
        assert_eq!(m.state.items.get(&id(n)).and_then(|i| i.parent), Some(id(1)));
    }
}

/// A reply deleted alone leaves its thread; its root no longer lists it.
#[test]
fn a_reply_deleted_alone() {
    let mut m = two_actors();
    apply(&mut m, ACTOR, CallOwned::PutItem(comment(1, None, "root")));
    apply(&mut m, OTHER, CallOwned::PutItem(comment(2, Some(1), "reply")));
    apply(&mut m, OTHER, CallOwned::DeleteItem(DeleteItem { id: id(2) }));
    assert!(m.state.items.contains_key(&id(1)));
    assert_eq!(m.children(id(1)).count(), 0);
}

#[test]
fn a_parent_must_exist() {
    let mut m = two_actors();
    refused(&mut m, comment(2, Some(1), "to nobody"), UserRefusal::ParentGone { parent: id(1) });
    apply(&mut m, ACTOR, CallOwned::PutItem(comment(1, None, "root")));
    apply(&mut m, ACTOR, CallOwned::DeleteItem(DeleteItem { id: id(1) }));
    refused(&mut m, comment(2, Some(1), "too late"), UserRefusal::ParentGone { parent: id(1) });
}

/// Threads are one level deep: no reply to a reply, no item its own parent, no parent for an item with replies.
#[test]
fn threads_are_flat() {
    let mut m = two_actors();
    apply(&mut m, ACTOR, CallOwned::PutItem(comment(1, None, "root")));
    apply(&mut m, OTHER, CallOwned::PutItem(comment(2, Some(1), "reply")));
    apply(&mut m, ACTOR, CallOwned::PutItem(comment(5, None, "another root")));
    refused(&mut m, comment(3, Some(2), "a reply to a reply"), UserRefusal::Nested { parent: id(2) });
    refused(&mut m, comment(5, Some(5), "its own parent"), UserRefusal::Nested { parent: id(5) });
    refused(
        &mut m,
        comment(1, Some(5), "a root with replies under another"),
        UserRefusal::Nested { parent: id(5) },
    );
}

#[test]
fn limits_of_an_item() {
    let mut m = two_actors();
    let many = |n| UserItemOwned { anchors: vec![anchor(); n], ..item() };
    put(&mut m, ACTOR, many(ANCHORS_MAX)).expect("at the limit");
    refused(&mut m, many(ANCHORS_MAX + 1), UserRefusal::OverLimit(Limit::Anchors));

    let text = |n| comment(1, None, &"x".repeat(n));
    put(&mut m, ACTOR, text(TEXT_BYTES_MAX)).expect("at the limit");
    refused(&mut m, text(TEXT_BYTES_MAX + 1), UserRefusal::OverLimit(Limit::TextBytes));

    let tags = |n| with_comment(1, None, &comment_of("", &vec!["t"; n], None));
    put(&mut m, ACTOR, tags(TAGS_MAX)).expect("at the limit");
    refused(&mut m, tags(TAGS_MAX + 1), UserRefusal::OverLimit(Limit::Tags));

    let tag = |n| with_comment(1, None, &comment_of("", &[&"t".repeat(n)], None));
    put(&mut m, ACTOR, tag(TAG_BYTES_MAX)).expect("at the limit");
    refused(&mut m, tag(TAG_BYTES_MAX + 1), UserRefusal::OverLimit(Limit::TagBytes));

    let named = |n| CallOwned::DefineActor(ActorDefOwned { id: ActorId(9), name: "n".repeat(n), kind: ActorKind::Tool });
    m.apply(Tick(0), ACTOR, &named(ACTOR_NAME_BYTES_MAX)).expect("at the limit");
    assert_eq!(
        m.apply(Tick(0), ACTOR, &named(ACTOR_NAME_BYTES_MAX + 1)),
        Err(Refusal::User(UserRefusal::OverLimit(Limit::ActorNameBytes)))
    );
    assert_eq!(m.actor_name(ActorId(9)).map(str::len), Some(ACTOR_NAME_BYTES_MAX));
}

/// A payload of eventfull's Comment type that does not decode as one is refused; another crate's payload is not read.
#[test]
fn a_malformed_comment_is_refused() {
    let mut m = two_actors();
    let garbage = UserItemOwned { payload: typed("Comment", vec![0xff; 3]), ..comment(1, None, "") };
    refused(&mut m, garbage, UserRefusal::Malformed);
    let marker = UserItemOwned { payload: typed("Marker", vec![0xff; 3]), ..comment(1, None, "") };
    put(&mut m, ACTOR, marker).expect("not a comment: not read");
}

/// A post's history: the entries that changed it in file order, its parent's delete among them, each with its wall
/// time; an undo is not listed.
#[test]
fn an_items_entries_and_their_wall_times() {
    let mut m = two_actors();
    let wall = |m: &mut ProjectModel, t: i64, actor, call: CallOwned| m.apply(Tick(t), actor, &call).expect("applied").0;
    let root = wall(&mut m, 10, ACTOR, CallOwned::PutItem(comment(1, None, "root")));
    let made = wall(&mut m, 20, OTHER, CallOwned::PutItem(comment(2, Some(1), "reply")));
    let edit = wall(&mut m, 30, OTHER, CallOwned::PutItem(comment(2, Some(1), "reply, edited")));
    let delete = wall(&mut m, 40, ACTOR, CallOwned::DeleteItem(DeleteItem { id: id(1) }));
    wall(&mut m, 50, ACTOR, CallOwned::Undo(Undo { of: delete }));
    assert_eq!(m.item_entries(id(2)), [made, edit, delete]);
    assert_eq!(m.item_entries(id(1)), [root, delete]);
    assert_eq!(m.item_entries(id(9)), [], "never put");
    assert_eq!(m.item_version(id(2)), Some(edit), "the delete is undone");
    assert_eq!([made, edit, delete].map(|at| m.wall_of(at)), [Some(Tick(20)), Some(Tick(30)), Some(Tick(40))]);
    assert_eq!(m.actor_of(edit), Some(OTHER.id));
    assert_eq!(m.wall_of(id(9)), None);
}

/// Item `k` of the batch the next project entry of `m` puts: comment `text`, a reply to item `parent` of it.
fn batched(m: &ProjectModel, k: usize, parent: Option<usize>, text: &str) -> NewItemOwned {
    let at = m.next_ref(EntryTrack::Project);
    let mut item = comment(0, None, text);
    item.id = at.item_id(k).expect("fits");
    item.parent = parent.map(|p| at.item_id(p).expect("fits"));
    if parent.is_some() {
        item.anchors.clear();
    }
    NewItemOwned { item, credit: Some("Cy".into()) }
}

fn put_items(m: &mut ProjectModel, items: Vec<NewItemOwned>) -> Result<EntryRef, Refusal> {
    m.apply(Tick(0), ACTOR, &CallOwned::PutItems(PutItemsOwned { items })).map(|(at, _)| at)
}

/// A batch puts its items by one entry; one undo takes them all back and one redo puts them again.
#[test]
fn a_batch_is_one_undo_step() {
    let mut m = two_actors();
    let empty = m.state.clone();
    let items = vec![
        batched(&m, 0, None, "first"),
        batched(&m, 1, Some(0), "reply"),
        batched(&m, 2, None, "second"),
    ];
    let ids: Vec<_> = items.iter().map(|n| n.item.id).collect();
    let at = put_items(&mut m, items).expect("put");
    let full = m.state.clone();
    for id in &ids {
        assert_eq!(m.item_entries(*id), [at]);
        assert_eq!(m.item_version(*id), Some(at));
        assert_eq!(m.credit_of(*id), Some("Cy"));
        assert!(*id != at && m.call_of(*id).is_none(), "an item's id names no entry");
    }
    let undo = m.undo_next(ACTOR.id).expect("an edit to undo");
    apply(&mut m, ACTOR, undo);
    assert_eq!(m.state, empty);
    let redo = m.redo_next(ACTOR.id).expect("an undo to redo");
    apply(&mut m, ACTOR, redo);
    assert_eq!(m.state, full);
}

#[test]
fn a_refused_batch_puts_nothing() {
    let mut m = two_actors();
    let before = m.state.clone();
    let good = batched(&m, 0, None, "good");
    let mut foreign = batched(&m, 1, None, "foreign");
    foreign.item.id = id(9);
    let mut long = batched(&m, 1, None, "long");
    long.credit = Some("n".repeat(ACTOR_NAME_BYTES_MAX + 1));
    let early = batched(&m, 1, Some(2), "before its parent");
    let parent = early.item.parent.expect("a reply");
    for (bad, want) in [
        (foreign, UserRefusal::ForeignId { id: id(9) }),
        (long, UserRefusal::OverLimit(Limit::ActorNameBytes)),
        (early, UserRefusal::ParentGone { parent }),
    ] {
        assert_eq!(put_items(&mut m, vec![good.clone(), bad]), Err(Refusal::User(want)));
        assert_eq!(m.state, before);
    }
    let many = vec![good; PUT_ITEMS_MAX + 1];
    assert_eq!(put_items(&mut m, many), Err(Refusal::User(UserRefusal::OverLimit(Limit::Items))));
    assert_eq!(m.state, before);
}
