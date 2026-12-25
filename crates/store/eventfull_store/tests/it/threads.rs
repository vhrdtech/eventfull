//! Comment threads through the store as a host drives them: two actors post, reply, resolve and edit; a root's
//! delete takes its replies in one entry that one undo takes back, over a reopen; each anchor resolves on the timeline,
//! a rerun, a deleted run and a clock without a map included; a project of 1000 threads cut at any byte reopens with a
//! prefix of its threads.

use std::convert::Infallible;

use eventfull_core::{
    Actor, ActorDefOwned, ActorId, ActorKind, AnchorOwned, CallOwned, CommentOwned, DeleteItem, EntryRef, EventsDef, ItemRef, OnOwned,
    Place, Refusal, RunId, RunOnly, ThreadState, TrackId, TypedItemOwned, UserItemOwned,
};
use eventfull_store::{
    AnchorState, Catalogue, CloseAs, GoneWhy, Openness, ProjectOptions, Resolution, Scope, Store, StoreError, StoreOptions, Thread,
    ThreadFilter, ViewClock,
};
use eventfull_time::{ClockKey, Tick, TickSpan};
use shrink_wrap::prelude::*;

use crate::common::{self, DEV, HOST};
use crate::live::{options, track_id};

const ANA: Actor = Actor { id: ActorId(1), session: 1 };
const BO: Actor = Actor { id: ActorId(2), session: 2 };

fn open(path: &std::path::Path) -> Store {
    let project = ProjectOptions { actor: ANA, ..ProjectOptions::deterministic() };
    Store::open(path, StoreOptions::new(project)).expect("open")
}

fn typed(path: &str, value: Vec<u8>) -> TypedItemOwned {
    TypedItemOwned { ty: eventfull_core::type_ref_owned(path), value }
}

fn comment(text: &str, tags: &[&str], state: Option<ThreadState>) -> CommentOwned {
    CommentOwned {
        text: text.into(),
        tags: tags.iter().map(|t| (*t).to_owned()).collect(),
        state,
    }
}

fn time_at(t: i64) -> AnchorOwned {
    AnchorOwned {
        clock: HOST,
        place: Place::At(Tick(t)),
        on: OnOwned::Time,
        run: None,
    }
}

/// A put of a user item made by `actor`, its id the entry that puts it.
fn post(store: &Store, actor: Actor, anchors: Vec<AnchorOwned>, parent: Option<EntryRef>, payload: TypedItemOwned) -> EntryRef {
    store
        .call_made_as(actor, |_, id| {
            Ok::<_, Infallible>(CallOwned::PutItem(UserItemOwned {
                id,
                anchors,
                parent,
                payload,
                based_on: None,
                attachments: Vec::new(),
            }))
        })
        .expect("put")
}

fn root(store: &Store, actor: Actor, anchors: Vec<AnchorOwned>, c: &CommentOwned) -> EntryRef {
    post(store, actor, anchors, None, typed("Comment", c.to_ww_bytes_owned().expect("encodes")))
}

fn reply(store: &Store, actor: Actor, to: EntryRef, c: &CommentOwned) -> EntryRef {
    post(store, actor, Vec::new(), Some(to), typed("Comment", c.to_ww_bytes_owned().expect("encodes")))
}

fn define(store: &Store, actor: Actor, name: &str) {
    let def = ActorDefOwned { id: actor.id, name: name.into(), kind: ActorKind::Person };
    store.call_as(actor, CallOwned::DefineActor(def)).expect("defined");
}

fn thread(store: &Store, root: EntryRef) -> Thread {
    store.project().thread(root).expect("a thread")
}

fn roots(store: &Store, filter: &ThreadFilter) -> Vec<EntryRef> {
    store.project().threads(filter).into_iter().map(|t| t.root.id).collect()
}

/// Ana posts, Bo replies and resolves, Ana edits her root and draws under it: the thread reads with its replies in
/// order, both names, the edit and the state; each filter narrows it.
#[test]
fn a_thread_reads_with_replies_names_edits_and_its_state() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = open(&common::project_path(dir.path()));
    define(&store, ANA, "Ana");
    define(&store, BO, "Bo");
    let a = root(&store, ANA, vec![time_at(40)], &comment("clipped here?", &["rf"], None));
    let b = root(&store, BO, vec![time_at(90)], &comment("late frame", &["can"], None));
    let r1 = reply(&store, BO, a, &comment("yes, at 40", &[], None));
    let r2 = reply(&store, BO, a, &comment("", &[], Some(ThreadState::Resolved)));
    let drawing = post(&store, ANA, vec![time_at(40)], Some(a), typed("Drawing", Vec::new()));
    let mut edited = store.project().user_items().into_iter().find(|(i, _)| i.id == a).expect("the root").0;
    edited.payload = typed("Comment", comment("clipped here", &["rf"], None).to_ww_bytes_owned().expect("encodes"));
    let edit = store.call_as(ANA, CallOwned::PutItem(edited)).expect("edited");

    let t = thread(&store, a);
    assert_eq!(t.root.author.name.as_deref(), Some("Ana"));
    assert_eq!(t.root.comment.text, "clipped here");
    let e = t.root.edited.as_ref().expect("edited");
    assert_eq!((e.by.id, e.version), (ANA.id, edit));
    assert_eq!(t.replies.iter().map(|p| p.id).collect::<Vec<_>>(), [r1, r2]);
    assert!(t.replies.iter().all(|p| p.author.name.as_deref() == Some("Bo") && p.edited.is_none()));
    assert_eq!(t.drawings.iter().map(|d| d.id).collect::<Vec<_>>(), [drawing]);
    assert!(t.is_resolved());
    assert_eq!(t.anchors, [time_at(40)]);
    assert_eq!(store.actor_name(BO.id).as_deref(), Some("Bo"));
    assert_eq!(store.actor_name(ActorId(9)), None, "never defined");

    reply(&store, ANA, a, &comment("not quite", &[], Some(ThreadState::Reopened)));
    assert_eq!(thread(&store, a).state, Some(ThreadState::Reopened), "the newest state change counts");
    assert_eq!(store.project().thread(r1), None, "a reply starts no thread");

    filters_narrow(&store, a, b);
}

/// Thread `a` open with tag `rf` and a reply "yes, at 40", `b` by Bo: each filter keeps only its threads.
fn filters_narrow(store: &Store, a: EntryRef, b: EntryRef) {
    let all = ThreadFilter::default();
    assert_eq!(roots(store, &all), [a, b]);
    reply(store, ANA, b, &comment("", &[], Some(ThreadState::Resolved)));
    let filtered = [
        (ThreadFilter { state: Some(Openness::Open), ..all.clone() }, vec![a]),
        (ThreadFilter { state: Some(Openness::Resolved), ..all.clone() }, vec![b]),
        (ThreadFilter { author: Some(BO.id), ..all.clone() }, vec![b]),
        (ThreadFilter { tag: Some("rf".into()), ..all.clone() }, vec![a]),
        (ThreadFilter { text: Some("AT 40".into()), ..all.clone() }, vec![a]),
        (ThreadFilter { text: Some("nowhere".into()), ..all.clone() }, vec![]),
        (ThreadFilter { on: Some(Scope::Track(TrackId(3))), ..all.clone() }, vec![]),
    ];
    for (f, want) in filtered {
        assert_eq!(roots(store, &f), want, "{f:?}");
    }
}

fn refusal(r: Result<EntryRef, StoreError>) -> Refusal {
    match r {
        Err(StoreError::Project(r)) => r,
        other => panic!("not a refusal of the project: {other:?}"),
    }
}

/// Ana deletes her thread with Bo's replies in one entry. Bo's undo of his reply is refused while it is gone; Ana's
/// one undo brings the whole thread back, the same after each reopen.
#[test]
fn a_root_delete_takes_its_replies_and_one_undo_brings_them_back_over_a_reopen() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = common::project_path(dir.path());
    let store = open(&path);
    define(&store, ANA, "Ana");
    define(&store, BO, "Bo");
    let a = root(&store, ANA, vec![time_at(40)], &comment("look", &["rf"], None));
    reply(&store, BO, a, &comment("seen", &[], None));
    reply(&store, BO, a, &comment("", &[], Some(ThreadState::Resolved)));
    let before = thread(&store, a);
    let items = store.project().user_items().len();
    let delete = store.call_as(ANA, CallOwned::DeleteItem(DeleteItem { id: a })).expect("deleted");
    assert_eq!(store.project().user_items().len(), 0, "the replies went with their root");
    assert_eq!(roots(&store, &ThreadFilter::default()), []);
    store.close().expect("closed");

    let store = open(&path);
    assert_eq!(store.project().user_items().len(), 0, "still gone after a reopen");
    assert!(
        matches!(refusal(store.undo_as(BO)), Refusal::ChangedSince { .. }),
        "Bo's reply came back only with its root"
    );
    let undo = store.undo_as(ANA).expect("undone");
    assert_eq!(
        store.project().call_of(undo),
        Some(CallOwned::Undo(eventfull_core::Undo { of: delete })),
        "one entry"
    );
    assert_eq!(store.project().user_items().len(), items);
    assert_eq!(thread(&store, a), before, "the thread as it was, replies, authors and state");
    store.close().expect("closed");

    let store = open(&path);
    assert_eq!(thread(&store, a), before, "and after another reopen");
    store.redo_as(ANA).expect("redone");
    assert_eq!(roots(&store, &ThreadFilter::default()), []);
}

/// A closed run of `seed` with items at `starts` on track `rx` (clock 1, host), made current.
fn write(store: &Store, seed: u64, starts: &[i64]) -> RunId {
    let mut w = common::W::new(store.begin_run(&common::run_record(seed), options(4, 0)).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_clock(&common::clock(DEV, "dev")).expect("clock");
    w.add_events_track(&common::track(1, 1, "rx", "a", EventsDef::INSTANTS)).expect("track");
    for s in starts {
        w.push(1, Tick(*s), Tick(*s), 0, b"x").expect("pushed");
    }
    let id = w.id();
    w.close(CloseAs::Closed).expect("closed");
    store.set_current(id).expect("current");
    id
}

fn span(a: i64, b: i64) -> TickSpan {
    TickSpan::new(Tick(a), Tick(b)).expect("ordered")
}

fn items_of(run: RunId, ordinal: u64, count: u64, place: Place) -> AnchorOwned {
    let first = ItemRef { run, track: track_id(), ordinal };
    AnchorOwned {
        clock: HOST,
        place,
        on: OnOwned::Items { first, count, field: String::new() },
        run: None,
    }
}

fn states(r: &[Resolution]) -> Vec<AnchorState> {
    r.iter().map(|r| r.state.clone()).collect()
}

/// One thread on items of a run, the run's track, a time, a marker and items of a run never written resolves exact
/// where it can; a rerun shows its items as an older result, a deleted run and a deleted marker as gone, and a view
/// on a clock without a map from the anchors' clock gets no map. A restore brings the items back.
#[test]
fn anchors_resolve_exact_then_older_result_gone_and_without_a_map() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = open(&common::project_path(dir.path()));
    let first = write(&store, 1, &[0, 10, 20, 30]);
    let marker = post(&store, ANA, vec![time_at(5)], None, typed("Marker", Vec::new()));
    let nowhere = RunId { record: [7; 16], nonce: 0 };
    let anchors = vec![
        items_of(first, 1, 2, Place::Span(span(10, 20))),
        AnchorOwned {
            clock: HOST,
            place: Place::Span(span(0, 30)),
            on: OnOwned::Track(track_id()),
            run: None,
        },
        time_at(15),
        AnchorOwned { on: OnOwned::User(marker), ..time_at(5) },
        items_of(nowhere, 0, 1, Place::At(Tick(10))),
        AnchorOwned { on: OnOwned::Track(TrackId(0xbad)), ..time_at(5) },
    ];
    let a = root(&store, ANA, anchors, &comment("these two", &[], None));
    let resolved = |view: Option<ViewClock<'_>>| store.thread(a, view).expect("read").expect("a thread").resolved;

    let r = resolved(None);
    let exact = AnchorState::Exact;
    let older = |shown: Vec<RunId>| AnchorState::OlderResult { shown };
    assert_eq!(
        states(&r),
        [
            exact.clone(),
            exact.clone(),
            exact.clone(),
            exact.clone(),
            AnchorState::Gone(GoneWhy::UnknownRun),
            AnchorState::Gone(GoneWhy::NoTrack)
        ],
        "a run never written is no older result: it was never in the project"
    );
    assert_eq!(r[0].items, Some((ItemRef { run: first, track: track_id(), ordinal: 1 }, 2)));
    assert_eq!((r[0].span, r[0].track), (Some(span(10, 20)), Some(track_id())));
    assert_eq!((r[2].span, r[2].track, r[2].items), (Some(span(15, 15)), None, None));

    let rerun = write(&store, 2, &[0, 10, 20, 30]);
    let r = resolved(None);
    assert_eq!(
        states(&r)[..4],
        [older(vec![rerun]), exact.clone(), exact.clone(), exact.clone()],
        "the rerun shows now"
    );
    assert_eq!(r[0].items, None, "items not shown are not named");

    store.call_as(ANA, CallOwned::DeleteItem(DeleteItem { id: marker })).expect("deleted");
    common::withdraw_run(&store, first);
    store.delete_run(first).expect("deleted");
    let r = resolved(None);
    assert_eq!(states(&r)[0], AnchorState::Gone(GoneWhy::Deleted));
    assert_eq!(states(&r)[3], AnchorState::Gone(GoneWhy::ItemGone));
    store.call(CallOwned::RestoreRun(RunOnly { run: first })).expect("restored");
    store.set_current(first).expect("current");
    assert_eq!(states(&resolved(None))[0], exact, "shown again");
    on_view_clocks(&store, a);
    scopes_narrow(&store, a, first, rerun, nowhere);
}

/// Thread `a`'s anchors on clock HOST resolve on a view on HOST, and find no map on a view on DEV.
fn on_view_clocks(store: &Store, a: EntryRef) {
    let mut catalogue = Catalogue::new();
    catalogue.refresh(store, &[]).expect("catalogue");
    let tracks = catalogue.tracks();
    let on = |clock: ClockKey| {
        let t = store.thread(a, Some(ViewClock { clock, tracks })).expect("read").expect("a thread");
        states(&t.resolved)
    };
    assert_eq!(on(HOST)[0], AnchorState::Exact, "the anchor's own clock");
    assert!(on(DEV).iter().all(|s| *s == AnchorState::NoMap), "no map from host to dev");
}

/// Thread `a` on items of run `first` and of `nowhere`: a scope keeps it for the runs and the track it names.
fn scopes_narrow(store: &Store, a: EntryRef, first: RunId, rerun: RunId, nowhere: RunId) {
    let f = |on| ThreadFilter { on: Some(on), ..ThreadFilter::default() };
    assert_eq!(roots(store, &f(Scope::Run(first))), [a]);
    assert_eq!(roots(store, &f(Scope::Run(rerun))), []);
    assert_eq!(roots(store, &f(Scope::Track(track_id()))), [a]);
    assert_eq!(store.threads(&f(Scope::Run(nowhere)), None).expect("read").len(), 1);
}

/// `thread` with only the posts made before entry `cut` of the project track, its state taken again from them.
fn before(thread: &Thread, cut: u64) -> Option<Thread> {
    let ordinal = |id: EntryRef| match id {
        EntryRef::Project(p) => p.ordinal,
        EntryRef::Fact(_) => u64::MAX,
    };
    if ordinal(thread.root.id) >= cut {
        return None;
    }
    let mut t = thread.clone();
    t.replies.retain(|p| ordinal(p.id) < cut);
    t.state = t.posts().filter_map(|p| p.comment.state).last();
    Some(t)
}

/// 1000 threads with replies by two actors, the file copied as a kill would leave it and cut at seeded bytes: each
/// cut reopens with the threads of a prefix of the entries, never a post that was not written whole.
#[test]
fn a_thousand_threads_reopen_as_a_prefix_after_a_cut_at_any_byte() {
    const THREADS: u64 = 1000;
    let dir = tempfile::tempdir().expect("scratch");
    let path = common::project_path(dir.path());
    let store = open(&path);
    define(&store, ANA, "Ana");
    define(&store, BO, "Bo");
    for n in 0..THREADS {
        let a = root(
            &store,
            ANA,
            vec![time_at(i64::try_from(n).expect("small"))],
            &comment(&format!("thread {n}"), &["t"], None),
        );
        for k in 0..n % 3 {
            let state = (k == 1).then_some(ThreadState::Resolved);
            reply(&store, BO, a, &comment(&format!("reply {k} of {n}"), &[], state));
        }
    }
    store.project().flush().expect("flushed");
    let whole = store.project().threads(&ThreadFilter::default());
    assert_eq!(whole.len(), 1000);
    let bytes = std::fs::read(&path).expect("the file as a kill leaves it");
    drop(store);

    let mut seed = 0x5eed_u64;
    let mut cuts = vec![bytes.len()];
    for _ in 0..12 {
        // xorshift: seeded, the same cuts on every run
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        cuts.push(usize::try_from(seed % u64::try_from(bytes.len()).expect("fits")).expect("fits"));
    }
    let mut reopened = 0;
    let mut partial = 0;
    for (i, cut) in cuts.into_iter().enumerate() {
        let copy = dir.path().join(format!("cut-{i}.wwt"));
        std::fs::write(&copy, &bytes[..cut]).expect("copied");
        let Ok(store) = Store::open(&copy, StoreOptions::new(ProjectOptions { actor: ANA, ..ProjectOptions::deterministic() })) else {
            continue;
        };
        reopened += 1;
        let got = store.project().threads(&ThreadFilter::default());
        let next = got.iter().flat_map(Thread::posts).filter_map(|p| match p.id {
            EntryRef::Project(p) => Some(p.ordinal + 1),
            EntryRef::Fact(_) => None,
        });
        let next = next.max().unwrap_or(0);
        let want: Vec<Thread> = whole.iter().filter_map(|t| before(t, next)).collect();
        assert_eq!(got, want, "cut at {cut} of {} bytes", bytes.len());
        if !got.is_empty() && got != whole {
            partial += 1;
        }
        if cut == bytes.len() {
            assert_eq!(got, whole, "the whole file");
        }
    }
    assert!(reopened >= 2, "the whole file and some cuts reopen");
    assert!(partial >= 1, "some cut keeps part of the threads");
}

/// Ana posts and edits twice, Bo edits once: the history lists each version in force with its author, an undone edit
/// left out until its redo, and the newest version is the post as it reads.
#[test]
fn a_posts_history_lists_each_version_in_force() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = open(&common::project_path(dir.path()));
    define(&store, ANA, "Ana");
    define(&store, BO, "Bo");
    let a = root(&store, ANA, vec![time_at(40)], &comment("first", &[], None));
    let edit = |actor: Actor, text: &str| {
        let mut item = store.project().user_items().into_iter().find(|(i, _)| i.id == a).expect("the root").0;
        item.payload = typed("Comment", comment(text, &[], None).to_ww_bytes_owned().expect("encodes"));
        store.call_as(actor, CallOwned::PutItem(item)).expect("edited")
    };
    let second = edit(ANA, "second");
    let third = edit(BO, "third");
    let texts = |store: &Store| -> Vec<(EntryRef, String, Option<String>)> {
        let h = store.post_history(a);
        h.into_iter().map(|r| (r.version, r.comment.text, r.by.name)).collect()
    };
    let named = |v: EntryRef, t: &str, n: &str| (v, t.to_owned(), Some(n.to_owned()));
    assert_eq!(
        texts(&store),
        [
            named(a, "first", "Ana"),
            named(second, "second", "Ana"),
            named(third, "third", "Bo")
        ]
    );

    store.undo_as(BO).expect("Bo's edit undone");
    assert_eq!(texts(&store), [named(a, "first", "Ana"), named(second, "second", "Ana")]);
    assert_eq!(thread(&store, a).root.comment.text, "second");
    store.redo_as(BO).expect("redone");
    assert_eq!(texts(&store).last(), Some(&named(third, "third", "Bo")));
    assert!(store.post_history(second).is_empty(), "an edit's entry is no post");
}
