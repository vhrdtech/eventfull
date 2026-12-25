//! Comments as a host drives them: a thread made on a selection, replied to, resolved, edited and deleted, each one
//! entry the actor's undo takes back; filters; a focused thread's anchors lit on their lanes; jumps between threads and
//! anchors; the commentary lane's rows; the composer's anchors from items, ranges, hover and cursor.

use std::collections::BTreeMap;
use std::num::NonZeroUsize;

use eventfull_core::{
    ANCHORS_MAX, Actor, ActorDefOwned, ActorId, ActorKind, AnchorOwned, CallOwned, ClockKey, EntryRef, ItemRef, OnOwned, Place,
    TEXT_BYTES_MAX, ThreadState, TrackId,
};
use eventfull_store::{Openness, Scope, Store, StoreOptions, ThreadFilter};
use eventfull_time::{Tick, TickSpan};
use eventfull_view::comments::{
    AnchorEnv, COMMENT_COMMANDS, CommentCommand, CommentError, CommentFilter, CommentLimit, CommentView, CommentWrite, CommentWriter,
    DraftOf, LaneMark, Lit, MARK_GAP_PX, OffScreen, Written, tags_of,
};
use eventfull_view::edit::{EditError, Editor};
use eventfull_view::{Selection, ViewState};

use crate::events::axis;
use crate::{item, ns, span, view};

const HOST: ClockKey = ClockKey(1);
const DEV: ClockKey = ClockKey(2);
const LOST: ClockKey = ClockKey(3);
/// A tick of [DEV] is this tick of [HOST] minus [DEV_OFFSET].
const DEV_OFFSET: i64 = 1_000;
const T_HOST: TrackId = TrackId(1);
const T_DEV: TrackId = TrackId(2);
const T_LOST: TrackId = TrackId(4);
const ANA: Actor = Actor { id: ActorId(1), session: 1 };
const BO: Actor = Actor { id: ActorId(2), session: 2 };
const S: i64 = 1_000_000_000;

/// The host's clock maps: [T_HOST] counts [HOST], [T_DEV] counts [DEV] at an offset, [T_LOST] a clock with no map.
struct Env {
    items: BTreeMap<ItemRef, TickSpan>,
}

impl Env {
    fn new() -> Self {
        Self { items: BTreeMap::new() }
    }

    /// Items `ordinals` of `track`, each 10 ticks long from 100 ticks per ordinal.
    fn with_items(track: u64, ordinals: impl IntoIterator<Item = u64>) -> Self {
        let items = ordinals.into_iter().map(|o| (item(track, o), span(tick_of(o), tick_of(o) + 10))).collect();
        Self { items }
    }
}

impl AnchorEnv for Env {
    fn track_clock(&self, track: TrackId) -> Option<ClockKey> {
        match track {
            T_HOST => Some(HOST),
            T_DEV => Some(DEV),
            T_LOST => Some(LOST),
            _ => None,
        }
    }

    fn map(&self, s: TickSpan, from: ClockKey, to: ClockKey) -> Option<TickSpan> {
        let by = match (from, to) {
            (DEV, HOST) => DEV_OFFSET,
            (HOST, DEV) => -DEV_OFFSET,
            _ => return None,
        };
        Some(span(s.start().0 + by, s.end().0 + by))
    }

    fn item_span(&self, item: &ItemRef) -> Option<TickSpan> {
        self.items.get(item).copied()
    }
}

/// Where item `ordinal` starts in [Env::with_items].
fn tick_of(ordinal: u64) -> i64 {
    i64::try_from(ordinal).expect("a small ordinal") * 100
}

fn store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().expect("a folder");
    let store = Store::open(&dir.path().join("p.wwt"), StoreOptions::deterministic()).expect("a store");
    for (actor, name) in [(ANA, "Ana"), (BO, "Bo")] {
        let def = ActorDefOwned { id: actor.id, name: name.into(), kind: ActorKind::Person };
        store.call_as(actor, CallOwned::DefineActor(def)).expect("defined");
    }
    (dir, store)
}

/// A host's comment view and editor of one actor.
struct Host {
    comments: CommentView,
    editor: Editor,
}

impl Host {
    fn new(actor: Actor) -> Self {
        Self {
            comments: CommentView::new(HOST),
            editor: Editor::new(actor, HOST),
        }
    }

    fn refresh(&mut self, store: &Store, env: &Env) -> bool {
        self.comments.refresh(store, None, env).expect("read")
    }

    /// Posts a new thread with `text` on what `view` selects.
    fn thread(&mut self, store: &Store, env: &Env, view: &ViewState, text: &str) -> EntryRef {
        self.comments.compose(view, env).expect("a draft").text = text.to_owned();
        self.comments.post(&mut self.editor, store).expect("posted").made().expect("made")
    }

    fn reply(&mut self, store: &Store, root: EntryRef, text: &str) -> EntryRef {
        self.comments.compose_reply(root).expect("a draft").text = text.to_owned();
        self.comments.post(&mut self.editor, store).expect("posted").made().expect("made")
    }

    fn roots(&self) -> Vec<EntryRef> {
        self.comments.threads().iter().map(|t| t.root()).collect()
    }
}

/// A view on [ns] selecting `selection`, its cursor at `cursor`.
fn selecting(selection: Selection, cursor: Option<i64>) -> ViewState {
    let mut v = view(0.0, 1.0);
    v.select(selection);
    v.set_cursor(cursor.map(Tick));
    v
}

fn at(t: i64) -> ViewState {
    selecting(Selection::default(), Some(t))
}

/// A thread on a range of two tracks: an anchor per track on its clock, one entry, focused, placed on the view's clock
/// through the device track's map.
#[test]
fn create_on_a_selection() {
    let (_dir, store) = store();
    let env = Env::new();
    let mut ana = Host::new(ANA);
    let v = selecting(Selection::range_on(span(5_000, 6_000), [T_HOST, T_DEV]), None);

    let draft = ana.comments.compose(&v, &env).expect("a draft");
    let DraftOf::Thread { anchors, merged, .. } = &draft.of else {
        panic!("a new thread")
    };
    assert!(!merged);
    let want = [
        AnchorOwned {
            clock: HOST,
            place: Place::Span(span(5_000, 6_000)),
            on: OnOwned::Track(T_HOST),
            run: None,
        },
        AnchorOwned {
            clock: DEV,
            place: Place::Span(span(4_000, 5_000)),
            on: OnOwned::Track(T_DEV),
            run: None,
        },
    ];
    assert_eq!(anchors, &want, "one anchor per track, on the track's clock");
    "Spike on both #glitch #glitch".clone_into(&mut draft.text);
    let before = store.project().version();
    let root = ana.comments.post(&mut ana.editor, &store).expect("posted").made().expect("made");
    assert_eq!(store.project().version(), before + 1, "one entry");
    assert_eq!(ana.comments.focused(), Some(root), "a new thread is focused");
    assert!(ana.comments.draft().is_none(), "the composer closed");

    assert!(ana.refresh(&store, &env));
    assert!(!ana.refresh(&store, &env), "nothing changed: no read");
    let t = ana.comments.thread(root).expect("shown");
    assert_eq!(t.thread().root.comment.tags, ["glitch"], "the text's tags, once");
    assert_eq!(t.thread().root.author.name.as_deref(), Some("Ana"));
    assert_eq!(t.on_view, [Some(span(5_000, 6_000)); 2], "the device anchor mapped onto the view's clock");
    assert_eq!(t.hull, Some(span(5_000, 6_000)));
}

/// A thread on a rectangle over two lanes (TL-207): its anchors as for the range, and the rectangle's outline kept as
/// two drawings, the root's children, in the same entry; the thread focused shows them.
#[test]
fn a_comment_on_a_shape_keeps_its_outline() {
    use eventfull_view::shape::{Band, ShapeKind, ShapePath};
    let (_dir, store) = store();
    let env = Env::new();
    let mut ana = Host::new(ANA);
    let mut path = ShapePath::new(ShapeKind::Rect, Tick(5_000), 10.0);
    path.to(Tick(6_000), 70.0);
    let bands = [
        Band { track: T_HOST, across: (0.0, 40.0) },
        Band { track: T_DEV, across: (40.0, 80.0) },
    ];
    let shape = path.shape(bands).expect("a rectangle over both lanes");
    let v = selecting(Selection::shaped(shape, Vec::new()), None);

    let draft = ana.comments.compose(&v, &env).expect("a draft");
    let DraftOf::Thread { anchors, drawings, .. } = &draft.of else {
        panic!("a new thread")
    };
    assert_eq!(anchors.len(), 2, "an anchor per track, as for the range");
    assert_eq!(drawings.len(), 2, "a drawing per lane");
    "Look here".clone_into(&mut draft.text);
    let before = store.project().version();
    ana.comments.post(&mut ana.editor, &store).expect("posted");
    assert_eq!(store.project().version(), before + 1, "one entry");
    let root = ana.comments.focused().expect("the new thread is focused");
    ana.refresh(&store, &env);
    let t = ana.comments.thread(root).expect("shown").thread();
    assert_eq!(t.root.comment.text, "Look here");
    let on: Vec<_> = t.drawings.iter().map(|d| d.anchors.first().map(|a| a.on.clone())).collect();
    assert_eq!(on, [Some(OnOwned::Track(T_HOST)), Some(OnOwned::Track(T_DEV))], "the outline, a drawing per lane");
}

/// Bo replies, Ana resolves, each one entry; Ana's undo takes back her resolve, then her thread with Bo's reply.
#[test]
fn reply_resolve_and_undo() {
    let (_dir, store) = store();
    let env = Env::new();
    let (mut ana, mut bo) = (Host::new(ANA), Host::new(BO));
    let root = ana.thread(&store, &env, &at(5_000), "Spike");
    bo.refresh(&store, &env);
    let answer = bo.reply(&store, root, "seen it");
    ana.refresh(&store, &env);
    ana.comments.set_state(root, ThreadState::Resolved, &mut ana.editor, &store).expect("resolved");
    ana.refresh(&store, &env);
    let t = ana.comments.thread(root).expect("shown").thread();
    assert_eq!(t.state, Some(ThreadState::Resolved));
    assert_eq!(t.replies.iter().map(|r| r.id).next(), Some(answer));
    let names: Vec<_> = t.replies.iter().map(|r| r.author.name.as_deref()).collect();
    assert_eq!(names, [Some("Bo"), Some("Ana")], "Bo's reply, then the resolve");

    ana.comments.undo(&mut ana.editor, &store).expect("resolve undone");
    ana.refresh(&store, &env);
    let t = ana.comments.thread(root).expect("shown").thread();
    assert_eq!((t.state, t.replies.len()), (None, 1), "Bo's reply stays");
    ana.comments.undo(&mut ana.editor, &store).expect("thread undone");
    ana.refresh(&store, &env);
    assert_eq!(ana.roots(), Vec::<EntryRef>::new(), "the thread went, its reply with it");
    assert_eq!(ana.comments.focused(), None, "the focus went with it");
    ana.comments.redo(&mut ana.editor, &store).expect("thread redone");
    ana.refresh(&store, &env);
    assert_eq!(ana.roots(), [root]);
}

/// Selected items become one anchor per run of consecutive ordinals at their hull; with nothing selected the hovered
/// item, else the cursor; a range over every track a time anchor; a track without a map refuses.
#[test]
fn the_composer_anchors_items_ranges_hover_and_cursor() {
    let env = Env::with_items(1, [3, 4, 5, 9]);
    let mut c = CommentView::new(HOST);
    let anchors = |c: &CommentView| match &c.draft().expect("a draft").of {
        DraftOf::Thread { anchors, .. } => anchors.clone(),
        _ => panic!("a new thread"),
    };

    let items = Selection::new([item(1, 3), item(1, 4), item(1, 5), item(1, 9)], None);
    c.compose(&selecting(items, Some(7)), &env).expect("a draft");
    let want = [
        AnchorOwned {
            clock: HOST,
            place: Place::Span(span(300, 510)),
            on: OnOwned::Items { first: item(1, 3), count: 3, field: String::new() },
            run: None,
        },
        AnchorOwned {
            clock: HOST,
            place: Place::Span(span(900, 910)),
            on: OnOwned::Items { first: item(1, 9), count: 1, field: String::new() },
            run: None,
        },
    ];
    assert_eq!(anchors(&c), want);
    c.discard();

    let mut hovered = at(7);
    hovered.set_hover(Some(item(1, 4)));
    c.compose(&hovered, &env).expect("a draft");
    let first = anchors(&c).first().map(|a| a.on.item());
    assert_eq!(first, Some(Some(item(1, 4))), "the hovered item over the cursor");
    c.discard();

    c.compose(&at(7), &env).expect("a draft");
    assert_eq!(
        anchors(&c),
        [AnchorOwned {
            clock: HOST,
            place: Place::At(Tick(7)),
            on: OnOwned::Time,
            run: None
        }]
    );
    c.discard();

    c.compose(&selecting(Selection::range_only(span(10, 20)), None), &env).expect("a draft");
    assert_eq!(
        anchors(&c),
        [AnchorOwned {
            clock: HOST,
            place: Place::Span(span(10, 20)),
            on: OnOwned::Time,
            run: None
        }]
    );
    c.discard();

    let none = c.compose(&selecting(Selection::default(), None), &env);
    assert!(matches!(none, Err(CommentError::NothingToAnchor)));
    let lost = c.compose(&selecting(Selection::range_on(span(10, 20), [T_LOST]), None), &env);
    assert!(matches!(lost, Err(CommentError::NoMap(T_LOST))));
    let unread = c.compose(&selecting(Selection::item(item(1, 6)), None), &env);
    assert!(matches!(unread, Err(CommentError::Unknown(i)) if i == item(1, 6)));
}

/// More item anchors than a thread holds merge into one anchor on their track over their hull, and the draft says so;
/// a draft past a limit of the project does not post and stays open.
#[test]
fn past_a_limit_anchors_merge_and_drafts_stay() {
    let (_dir, store) = store();
    let ordinals: Vec<u64> = (0..ANCHORS_MAX as u64 + 6).map(|i| i * 2).collect();
    let env = Env::with_items(1, ordinals.iter().copied());
    let mut ana = Host::new(ANA);
    let sel = Selection::new(ordinals.iter().map(|o| item(1, *o)), Some(span(0, 5)));
    let draft = ana.comments.compose(&selecting(sel, None), &env).expect("a draft");
    let last = tick_of(*ordinals.last().expect("items")) + 10;
    let DraftOf::Thread { anchors, merged, .. } = &draft.of else {
        panic!("a new thread")
    };
    assert!(*merged, "merged to fit");
    assert_eq!(
        anchors,
        &[
            AnchorOwned {
                clock: HOST,
                place: Place::Span(span(0, last)),
                on: OnOwned::Track(T_HOST),
                run: None,
            },
            AnchorOwned {
                clock: HOST,
                place: Place::Span(span(0, 5)),
                on: OnOwned::Time,
                run: None
            },
        ]
    );

    let r = ana.comments.post(&mut ana.editor, &store);
    assert!(matches!(r, Err(CommentError::Limit(CommentLimit::Empty))), "{r:?}");
    ana.comments.draft_mut().expect("still open").text = "x".repeat(TEXT_BYTES_MAX + 1);
    let r = ana.comments.post(&mut ana.editor, &store);
    assert!(matches!(r, Err(CommentError::Limit(CommentLimit::TextBytes))), "{r:?}");
    assert!(ana.comments.remove_anchor(1), "a chip closed");
    "fine".clone_into(&mut ana.comments.draft_mut().expect("still open").text);
    ana.comments.post(&mut ana.editor, &store).expect("posted");
    ana.refresh(&store, &env);
    let kept: Vec<usize> = ana.comments.threads().iter().map(|t| t.thread().anchors.len()).collect();
    assert_eq!(kept, [1]);
}

/// A draft closed unposted opens again for the same thing; another thing opens a fresh draft.
#[test]
fn a_cancelled_draft_is_kept() {
    let env = Env::new();
    let mut c = CommentView::new(HOST);
    c.compose(&at(7), &env).expect("a draft").text = "half written".to_owned();
    c.cancel();
    assert!(c.draft().is_none());
    assert_eq!(c.compose(&at(7), &env).expect("a draft").text, "half written");
    c.cancel();
    assert_eq!(c.compose(&at(8), &env).expect("a draft").text, "", "other anchors: a fresh draft");
}

/// Edits of a root and of a reply, a delete of a root that takes its replies, and their undo; an edit of a post
/// another actor changed meanwhile is the editor's conflict.
#[test]
fn edit_delete_and_a_conflict() {
    let (_dir, store) = store();
    let env = Env::new();
    let (mut ana, mut bo) = (Host::new(ANA), Host::new(BO));
    let root = ana.thread(&store, &env, &at(10), "first #a");
    ana.refresh(&store, &env);
    let answer = ana.reply(&store, root, "answer");
    ana.refresh(&store, &env);

    let d = ana.comments.compose_edit(root).expect("a draft");
    assert_eq!((d.text.as_str(), d.tags.as_slice()), ("first #a", ["a".to_owned()].as_slice()));
    "first, edited #b".clone_into(&mut d.text);
    ana.comments.post(&mut ana.editor, &store).expect("edited");
    ana.comments.compose_edit(answer).expect("a draft").text = "answer, edited".to_owned();
    ana.comments.post(&mut ana.editor, &store).expect("edited");
    ana.refresh(&store, &env);
    let t = ana.comments.thread(root).expect("shown").thread();
    assert_eq!(t.root.comment.tags, ["a", "b"], "the tags kept, the text's added");
    assert!(t.root.edited.is_some());
    assert_eq!(
        t.anchors,
        [AnchorOwned {
            clock: HOST,
            place: Place::At(Tick(10)),
            on: OnOwned::Time,
            run: None
        }],
        "anchors kept"
    );
    let replies: Vec<_> = t.replies.iter().map(|r| (r.comment.text.as_str(), r.comment.tags.len())).collect();
    assert_eq!(replies, [("answer, edited", 0)], "a reply has no tags");

    ana.comments.compose_edit(root).expect("a draft").text = "Ana's take".to_owned();
    bo.refresh(&store, &env);
    bo.comments.compose_edit(root).expect("a draft").text = "Bo's take".to_owned();
    bo.comments.post(&mut bo.editor, &store).expect("Bo edited first");
    let r = ana.comments.post(&mut ana.editor, &store);
    assert!(matches!(r, Err(CommentError::Edit(EditError::Conflict))), "{r:?}");
    assert_eq!(ana.editor.conflicts().len(), 1);
    assert!(ana.comments.draft().is_some(), "the draft stays");
    ana.comments.discard();

    ana.refresh(&store, &env);
    let before = store.project().version();
    ana.comments.delete(root, &mut ana.editor, &store).expect("deleted");
    assert_eq!(store.project().version(), before + 1, "one entry");
    ana.refresh(&store, &env);
    assert_eq!(ana.roots(), Vec::<EntryRef>::new());
    ana.comments.undo(&mut ana.editor, &store).expect("delete undone");
    ana.refresh(&store, &env);
    let t = ana.comments.thread(root).expect("back").thread();
    assert_eq!((t.root.comment.text.as_str(), t.replies.len()), ("Bo's take", 1), "with its reply");
}

/// A host's comment writer that keeps what it is sent and makes nothing, as one over another process's commands.
#[derive(Default)]
struct Sender(Vec<CommentWrite>);

impl CommentWriter for Sender {
    fn actor(&self) -> ActorId {
        BO.id
    }

    fn write(&mut self, _store: &Store, write: CommentWrite) -> Result<Written, CommentError> {
        self.0.push(write);
        Ok(Written::Sent)
    }
}

/// The writes [a_writer_is_sent_each_action] sends, in order: a post, a reply, an edit, a resolve, an attach, a detach,
/// a delete and an undo.
fn sent_each(writes: &[CommentWrite], root: EntryRef) {
    let at = |t: i64| AnchorOwned {
        clock: HOST,
        place: Place::At(Tick(t)),
        on: OnOwned::Time,
        run: None,
    };
    let [post, reply, edit, state, attach, detach, delete, undo] = writes else {
        panic!("eight writes, got {writes:?}")
    };
    assert_eq!(
        *post,
        CommentWrite::Post {
            anchors: vec![at(20)],
            comment: text("second"),
            drawings: Vec::new()
        }
    );
    assert_eq!(*reply, CommentWrite::Reply { root, comment: text("a reply") });
    let CommentWrite::Edit { post, comment } = edit else {
        panic!("an edit, got {edit:?}")
    };
    assert_eq!((post.item.id, comment), (root, &text("first, edited")));
    assert_eq!(*state, CommentWrite::SetState { root, state: ThreadState::Resolved });
    let CommentWrite::Attach { root: r, more } = attach else {
        panic!("an attach, got {attach:?}")
    };
    assert_eq!((r.item.id, more.as_slice()), (root, [at(30)].as_slice()));
    let CommentWrite::Detach { root: r, index } = detach else {
        panic!("a detach, got {detach:?}")
    };
    assert_eq!((r.item.id, *index), (root, 0));
    let CommentWrite::Delete { post } = delete else {
        panic!("a delete, got {delete:?}")
    };
    assert_eq!(post.item.id, root);
    assert_eq!(*undo, CommentWrite::Undo);
}

/// A comment of `text` with no tags or state.
fn text(text: &str) -> eventfull_core::CommentOwned {
    eventfull_core::CommentOwned { text: text.to_owned(), tags: Vec::new(), state: None }
}

/// Every action of the view goes to the host's writer as one write naming the post as read; a thread sent is not
/// focused, nothing is made, and the editor makes the same writes once they arrive.
#[test]
fn a_writer_is_sent_each_action() {
    let (_dir, store) = store();
    let env = Env::new();
    let mut ana = Host::new(ANA);
    let root = ana.thread(&store, &env, &at(10), "first");
    ana.refresh(&store, &env);
    let mut sender = Sender::default();
    let before = store.project().version();

    ana.comments.compose(&at(20), &env).expect("a draft").text = "second".to_owned();
    ana.comments.unfocus();
    assert_eq!(ana.comments.post(&mut sender, &store).expect("sent"), Written::Sent);
    assert_eq!(ana.comments.focused(), None, "a thread sent is not focused");
    assert!(ana.comments.draft().is_none(), "the composer closed");
    ana.comments.compose_reply(root).expect("a draft").text = "a reply".to_owned();
    ana.comments.post(&mut sender, &store).expect("sent");
    ana.comments.compose_edit(root).expect("a draft").text = "first, edited".to_owned();
    ana.comments.post(&mut sender, &store).expect("sent");
    ana.comments.set_state(root, ThreadState::Resolved, &mut sender, &store).expect("sent");
    ana.comments.attach(root, &at(30), &env, &mut sender, &store).expect("sent");
    ana.comments.detach(root, 0, &mut sender, &store).expect("sent");
    ana.comments.delete(root, &mut sender, &store).expect("sent");
    ana.comments.undo(&mut sender, &store).expect("sent");
    assert_eq!(store.project().version(), before, "the writer made nothing");

    sent_each(&sender.0, root);

    // the writing process makes them through its own editor, in order
    for write in sender.0.drain(..3) {
        ana.editor.write(&store, write).expect("made");
    }
    ana.refresh(&store, &env);
    let t = ana.comments.thread(root).expect("shown").thread();
    assert_eq!((t.root.comment.text.as_str(), t.replies.len()), ("first, edited", 1));
    assert_eq!(ana.comments.threads().len(), 2, "the thread sent is made");
}

/// Each filter narrows the threads: state, author, tag, text, track and a selection.
#[test]
fn filters_narrow_the_threads() {
    let (_dir, store) = store();
    let env = Env::new();
    let (mut ana, mut bo) = (Host::new(ANA), Host::new(BO));
    let on_host = ana.thread(&store, &env, &selecting(Selection::range_on(span(100, 200), [T_HOST]), None), "spike #glitch");
    let on_dev = bo.thread(&store, &env, &selecting(Selection::range_on(span(5_000, 6_000), [T_DEV]), None), "noise");
    let on_time = bo.thread(&store, &env, &at(9_000), "later #glitch");
    bo.refresh(&store, &env);
    bo.comments.set_state(on_dev, ThreadState::Resolved, &mut bo.editor, &store).expect("resolved");

    let mut c = Host::new(ANA);
    let mut shown = |threads: ThreadFilter, selection: Option<Selection>| {
        c.comments.set_filter(CommentFilter { threads, selection });
        c.refresh(&store, &env);
        c.roots()
    };
    assert_eq!(shown(ThreadFilter::default(), None), [on_host, on_dev, on_time], "by their starts");
    let open = ThreadFilter { state: Some(Openness::Open), ..ThreadFilter::default() };
    assert_eq!(shown(open, None), [on_host, on_time]);
    let resolved = ThreadFilter { state: Some(Openness::Resolved), ..ThreadFilter::default() };
    assert_eq!(shown(resolved, None), [on_dev]);
    let by_bo = ThreadFilter { author: Some(BO.id), ..ThreadFilter::default() };
    assert_eq!(shown(by_bo, None), [on_dev, on_time]);
    let tagged = ThreadFilter { tag: Some("glitch".into()), ..ThreadFilter::default() };
    assert_eq!(shown(tagged, None), [on_host, on_time]);
    let text = ThreadFilter { text: Some("NOISE".into()), ..ThreadFilter::default() };
    assert_eq!(shown(text, None), [on_dev]);
    let track = ThreadFilter { on: Some(Scope::Track(T_DEV)), ..ThreadFilter::default() };
    assert_eq!(shown(track, None), [on_dev]);

    let sel = Selection::range_on(span(150, 5_500), [T_DEV]);
    assert_eq!(shown(ThreadFilter::default(), Some(sel)), [on_dev], "the host track is not covered");
    let sel = Selection::range_only(span(150, 9_000));
    assert_eq!(shown(ThreadFilter::default(), Some(sel)), [on_host, on_dev, on_time], "every track covered");

    c.comments.set_filter(CommentFilter {
        threads: ThreadFilter { tag: Some("glitch".into()), ..ThreadFilter::default() },
        selection: None,
    });
    let tags = &c.comments.compose(&at(1), &env).expect("a draft").tags;
    assert_eq!(tags, &["glitch".to_owned()], "a new thread takes the filter's tag");
}

/// A focused thread lights each anchor on its own lane, a time anchor on every lane; those outside the window are
/// counted; a hovered link lights one alone.
#[test]
fn focus_lights_anchors_and_counts_those_off_screen() {
    let (_dir, store) = store();
    let env = Env::new();
    let mut ana = Host::new(ANA);
    let sel = Selection::range_on(span(S / 2, S / 2 + 100), [T_HOST, T_DEV]);
    let root = ana.thread(&store, &env, &selecting(sel, None), "here");
    ana.refresh(&store, &env);
    let root2 = ana.thread(&store, &env, &at(5 * S), "far");
    ana.refresh(&store, &env);
    ana.comments.attach(root, &at(3 * S), &env, &mut ana.editor, &store).expect("attached");
    ana.refresh(&store, &env);

    ana.comments.focus(root).expect("focused");
    let lit = ana.comments.lit();
    assert_eq!(lit.len(), 3, "two tracks and a time");
    assert_eq!(ana.comments.lit_on(T_HOST).len(), 2, "its track's and the time's");
    assert_eq!(ana.comments.lit_on(TrackId(9)).len(), 1, "the time lights every lane");
    assert_eq!(lit.last().map(|l| l.span), Some(Some(span(3 * S, 3 * S))));
    assert_eq!(ana.comments.off_screen(span(0, S)), OffScreen { before: 0, after: 1 });
    assert_eq!(ana.comments.off_screen(span(4 * S, 6 * S)), OffScreen { before: 3, after: 0 });

    ana.comments.set_hot(Some(1));
    assert_eq!(ana.comments.lit().iter().map(|l| l.hot).collect::<Vec<_>>(), [false, true, false]);
    let edit = ana.comments.detach(root, 2, &mut ana.editor, &store).expect("detached").made().expect("made");
    ana.refresh(&store, &env);
    assert_eq!(ana.comments.lit().len(), 2, "the focus kept over the edit");

    assert!(
        matches!(ana.comments.focus(edit), Err(CommentError::NoThread(e)) if e == edit),
        "an edit's entry is no thread"
    );
    ana.comments.focus(root2).expect("focused");
    let mut v = view(0.0, 1.0);
    ana.comments.command(CommentCommand::Unfocus, &mut v).expect("unfocused");
    assert_eq!(ana.comments.lit(), Vec::<Lit>::new());
}

/// Next and previous step through the placed threads from the cursor, by start and then by root, bringing each into
/// view; a thread without a map is listed, not stepped to.
#[test]
fn jumps_between_threads() {
    let (_dir, store) = store();
    let env = Env::new();
    let mut ana = Host::new(ANA);
    let a = ana.thread(&store, &env, &at(S), "one");
    let b = ana.thread(&store, &env, &at(3 * S), "two");
    let c = ana.thread(&store, &env, &at(3 * S), "three");
    let unplaced = {
        let anchors = vec![AnchorOwned {
            clock: LOST,
            place: Place::Span(span(0, 10)),
            on: OnOwned::Track(T_LOST),
            run: None,
        }];
        let intent = eventfull_view::EditIntent::Post {
            anchors,
            parent: None,
            comment: eventfull_core::CommentOwned { text: "lost".into(), tags: Vec::new(), state: None },
        };
        ana.editor.run(&store, eventfull_view::edit::EditAction::Intent(intent)).expect("posted")
    };
    let d = ana.thread(&store, &env, &at(8 * S), "four");
    ana.refresh(&store, &env);
    assert_eq!(
        ana.comments.unplaced().map(|t| t.root()).collect::<Vec<_>>(),
        [unplaced],
        "no map: listed, not placed"
    );
    ana.comments.unfocus();

    let mut v = view(0.0, 2.0);
    let mut step = |cmd, v: &mut ViewState| {
        ana.comments
            .command(cmd, v)
            .map(|()| (ana.comments.focused().expect("focused"), v.cursor().expect("a cursor")))
    };
    assert_eq!(step(CommentCommand::NextThread, &mut v).expect("a"), (a, Tick(S)));
    for want in [b, c] {
        assert_eq!(step(CommentCommand::NextThread, &mut v).expect("next"), (want, Tick(3 * S)), "same start: by root");
    }
    assert_eq!(step(CommentCommand::NextThread, &mut v).expect("d"), (d, Tick(8 * S)));
    let visible = v.visible().expect("a window");
    assert!(visible.start() <= Tick(8 * S) && Tick(8 * S) <= visible.end(), "brought into view: {visible:?}");
    assert!(matches!(step(CommentCommand::NextThread, &mut v), Err(CommentError::NoMark)));
    assert_eq!(step(CommentCommand::PreviousThread, &mut v).expect("c"), (c, Tick(3 * S)));
    assert_eq!(step(CommentCommand::PreviousThread, &mut v).expect("b"), (b, Tick(3 * S)));
}

/// Next and previous anchor step through the focused thread's anchors by their starts; show all fits them.
#[test]
fn jumps_between_anchors() {
    let (_dir, store) = store();
    let env = Env::new();
    let mut ana = Host::new(ANA);
    let on_host = Selection::range_on(span(9 * S, 9 * S + 10), [T_HOST]);
    let d = ana.thread(&store, &env, &selecting(on_host, None), "four");
    ana.refresh(&store, &env);
    ana.comments.attach(d, &at(8 * S), &env, &mut ana.editor, &store).expect("attached");
    ana.refresh(&store, &env);
    let mut v = view(0.0, 2.0);
    assert_eq!(ana.comments.focused(), Some(d), "the new thread");
    ana.comments.unfocus();
    assert!(matches!(ana.comments.command(CommentCommand::NextAnchor, &mut v), Err(CommentError::NoFocus)));
    ana.comments.focus(d).expect("focused");
    let mut hot = |cmd, v: &mut ViewState| {
        ana.comments.command(cmd, v)?;
        let hot = ana.comments.lit().iter().position(|l| l.hot).expect("one hot");
        Ok::<_, CommentError>((hot, v.cursor().expect("a cursor")))
    };
    // anchor 0 the track at 9 s, anchor 1 the time at 8 s: stepped by their starts
    assert_eq!(hot(CommentCommand::NextAnchor, &mut v).expect("first"), (1, Tick(8 * S)));
    assert_eq!(hot(CommentCommand::NextAnchor, &mut v).expect("second"), (0, Tick(9 * S)));
    assert!(matches!(hot(CommentCommand::NextAnchor, &mut v), Err(CommentError::NoMark)));
    assert_eq!(hot(CommentCommand::PreviousAnchor, &mut v).expect("back"), (1, Tick(8 * S)));

    ana.comments.command(CommentCommand::ShowAllAnchors, &mut v).expect("fitted");
    let visible = v.visible().expect("a window");
    assert!(visible.start() <= Tick(8 * S) && Tick(9 * S + 10) <= visible.end(), "{visible:?}");
}

/// Each comment command reads back from its stable id.
#[test]
fn comment_commands_by_id() {
    for (cmd, spec) in COMMENT_COMMANDS {
        assert_eq!(CommentCommand::from_id(spec.id), Some(*cmd));
        assert_eq!(cmd.id(), spec.id);
    }
    assert_eq!(CommentCommand::from_id("nav.next_thread"), Some(CommentCommand::NextThread));
}

/// Overlapping threads stack in rows; those the rows cannot hold join count marks on the last row: no two marks of a
/// row overlap, every thread in the window is in one mark, those outside in none.
#[test]
fn the_lane_stacks_overlaps_and_counts_the_rest() {
    let (_dir, store) = store();
    let env = Env::new();
    let mut ana = Host::new(ANA);
    let mut v = view(0.0, 1.0);
    let threads = 500;
    for i in 0..threads {
        // each a tenth of the window long, 1/500 of it apart
        let start = i * (S / threads);
        v.select(Selection::range_only(span(start, start + S / 10)));
        ana.thread(&store, &env, &v, "busy");
    }
    ana.thread(&store, &env, &at(3 * S), "outside");
    ana.refresh(&store, &env);

    let clock = ns();
    let lane = ana.comments.lane(&axis(&clock, 0.0, 1.0, 1000.0), &clock, NonZeroUsize::new(3).expect("rows"));
    assert_eq!(lane.rows, 3);
    let mut counted: Vec<usize> = lane.marks.iter().flat_map(|m| m.threads.iter().copied()).collect();
    counted.sort_unstable();
    assert_eq!(counted, (0..threads as usize).collect::<Vec<_>>(), "each thread in the window once");
    for row in 0..3 {
        let marks: Vec<&LaneMark> = lane.marks.iter().filter(|m| m.row == row).collect();
        assert!(!marks.is_empty(), "row {row} used");
        for pair in marks.windows(2) {
            if let [a, b] = pair {
                assert!(a.along1 + MARK_GAP_PX <= b.along0, "row {row}: {pair:?}");
            }
        }
    }
    assert!(lane.marks.iter().filter(|m| m.row < 2).all(|m| !m.is_count()), "only the last row counts");
    assert!(lane.marks.iter().any(LaneMark::is_count));
    let first = lane.mark_of(0).expect("placed");
    assert_eq!((first.row, first.along0, first.along1), (0, 0.0, 100.0), "a tenth of 1000 points");

    let one = ana.comments.lane(&axis(&clock, 0.0, 1.0, 1000.0), &clock, NonZeroUsize::new(1).expect("rows"));
    let counts: Vec<usize> = one.marks.iter().map(|m| m.threads.len()).collect();
    assert_eq!(counts, [threads as usize], "one row: one count of all");
}

/// The text's tags: words after a `#` at a word's start, each once.
#[test]
fn tags_of_a_text() {
    assert_eq!(tags_of("#a b#c (#d-e) #a #f_g! #"), ["a", "d-e", "f_g"]);
}

/// The comments panel's batch (MRK-4): a resolve over three threads changes the two open ones, one entry each, and
/// skips the resolved one; one undo reopens one thread alone; a delete over two takes each with its replies.
#[test]
fn batch_resolve_and_delete_one_entry_per_thread() {
    let (_dir, store) = store();
    let env = Env::new();
    let mut ana = Host::new(ANA);
    let roots = [100, 200, 300].map(|t| ana.thread(&store, &env, &at(t), "look"));
    let [first, second, third] = roots;
    ana.refresh(&store, &env);
    ana.comments.set_state(third, ThreadState::Resolved, &mut ana.editor, &store).expect("resolved");
    ana.reply(&store, first, "a reply");
    ana.refresh(&store, &env);

    let before = store.project().version();
    let batch = ana.comments.set_state_all(&roots, ThreadState::Resolved, &mut ana.editor, &store);
    assert_eq!(batch.done.iter().map(|d| d.0).collect::<Vec<_>>(), [first, second]);
    assert_eq!(batch.skipped, [third], "already resolved");
    assert!(batch.failed.is_empty());
    assert_eq!(batch.summary("resolved"), "2 resolved · 1 already so");
    assert_eq!(store.project().version(), before + 2, "one entry per thread");
    ana.refresh(&store, &env);
    assert!(ana.comments.threads().iter().all(|t| t.thread().is_resolved()));

    ana.comments.undo(&mut ana.editor, &store).expect("undone");
    ana.refresh(&store, &env);
    let open: Vec<EntryRef> = ana.comments.threads().iter().filter(|t| !t.thread().is_resolved()).map(|t| t.root()).collect();
    assert_eq!(open, [second], "one undo takes back the newest thread's resolve alone");

    let batch = ana.comments.delete_all(&[first, second], &mut ana.editor, &store);
    assert_eq!(batch.done.len(), 2);
    ana.refresh(&store, &env);
    assert_eq!(ana.roots(), [third]);
    assert!(store.project().thread(first).is_none(), "gone with its reply");
}

/// Opening a thread from the panel focuses it and puts the cursor at its start, the window moved to show it only
/// when it was out of view; a thread about the whole project is focused alone.
#[test]
fn opening_a_thread_focuses_it_and_brings_the_view_to_it() {
    let (_dir, store) = store();
    let env = Env::new();
    let mut ana = Host::new(ANA);
    let near = ana.thread(&store, &env, &at(5_000), "near");
    let far = ana.thread(&store, &env, &at(3 * S), "far");
    ana.refresh(&store, &env);
    let mut v = view(0.0, 1.0);

    ana.comments.open_thread(near, &mut v).expect("opened");
    assert_eq!((ana.comments.focused(), v.cursor()), (Some(near), Some(Tick(5_000))));
    assert_eq!(v.visible().expect("visible").start(), Tick(0), "in view: the window stays");

    ana.comments.open_thread(far, &mut v).expect("opened");
    assert_eq!((ana.comments.focused(), v.cursor()), (Some(far), Some(Tick(3 * S))));
    assert!(v.visible().expect("visible").contains(Tick(3 * S)), "brought into view");

    let missing = ana.reply(&store, near, "a reply is no thread");
    assert!(matches!(ana.comments.open_thread(missing, &mut v), Err(CommentError::NoThread(_))));
}
