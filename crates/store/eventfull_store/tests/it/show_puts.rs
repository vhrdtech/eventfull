//! An import that shows itself by one entry (CORE-259): undone and redone over opens, cut off by a kill at each of its
//! steps, made over what somebody else changed meanwhile, and what of it an older build and a check read.
//!
//! The project holds two recordings, each on its part of a lane, and an item that names them. The import adds a third and
//! widens the first two: it writes a copy of each beside, prepares a put of all three and shows them with one call.

use std::collections::BTreeSet;
use std::convert::Infallible;
use std::io::Write;
use std::path::{Path, PathBuf};

use eventfull_core::{
    Actor, ActorId, AnchorOwned, CallOwned, ClockSpan, DeleteItem, EntryOwned, EntryRef, FactRef, HeadSlot, ItemEditOwned, OnOwned, Place,
    ProjectState, PutsRefusal, Redo, Refusal, RunId, RunOnly, ShowPutsOwned, SlotKey, SlotOwned, TrackId, TypedItemOwned, Undo,
    UserItemOwned, UserRefusal, WIRE_OF_PATHS, WIRE_OF_WITHHELD_PUTS, WIRE_WITHOUT_BLOBS, reads_wire,
};
use eventfull_store::check::{ObjectKind, Undecided, Verdict, check};
use eventfull_store::{
    Aborted, CallMadeError, CloseAs, PreparedPut, ProjectLayout, ProjectOptions, Refused, RunOptions, RunRefused, Store, StoreError,
    StoreOptions,
};
use eventfull_time::{Tick, TickSpan};
use shrink_wrap::prelude::*;
use ww_tape::{FileBlocks, RecordTrack};

use crate::common::{self, HOST, project_path};
use crate::common_paths::{open, put as put_path, value};
use crate::procs::spawn_child;

const ROLE: &str = "EVENTFULL_TEST_IMPORT";
/// Who imports: the person whose list the one entry is on.
const PERSON: Actor = Actor { id: ActorId(1), session: 0 };
/// Who prepares.
const MACHINE: Actor = Actor { id: ActorId(70), session: 0 };
/// The track an import's runs carry their mark on. No run defines it.
const MARK: TrackId = TrackId(u64::from_be_bytes(*b"evfimprt"));
const TABLE: &str = "data/imported";
const LEN: i64 = 100;

fn lane() -> TrackId {
    common::state_id()
}

/// The part of the lane that recording `n` is on.
fn part(n: i64) -> ClockSpan {
    ClockSpan {
        clock: HOST,
        span: TickSpan { start: Tick(n * LEN), end: Tick((n + 1) * LEN) },
    }
}

/// A run with one item in part `n` of the lane, being written; an import's with its mark.
fn writing(store: &Store, seed: u64, n: i64, imported: bool) -> common::W<eventfull_store::StoreWriter> {
    let options = RunOptions { kept_back: imported, ..RunOptions::deterministic() };
    let mut w = common::W::new(store.begin_run(&common::run_record(seed), options).expect("begin"));
    if imported {
        w.origin(MARK, &[("import".to_owned(), "one".to_owned())]).expect("marked");
    }
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&common::state_track()).expect("track");
    w.push(2, Tick(n * LEN), Tick(n * LEN), 0, &seed.to_le_bytes()).expect("push");
    w
}

fn written(store: &Store, seed: u64, n: i64, imported: bool) -> RunId {
    let w = writing(store, seed, n, imported);
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    run
}

fn item(id: EntryRef, text: &str) -> UserItemOwned {
    UserItemOwned {
        id,
        anchors: vec![AnchorOwned {
            clock: HOST,
            place: Place::At(Tick(1)),
            on: OnOwned::Time,
            run: None,
        }],
        parent: None,
        payload: TypedItemOwned {
            ty: eventfull_core::type_ref_owned("Marker"),
            value: text.as_bytes().to_vec(),
        },
        based_on: None,
        attachments: Vec::new(),
    }
}

fn text(state: &ProjectState, id: EntryRef) -> Option<String> {
    state.items.get(&id).map(|i| String::from_utf8(i.payload.value.clone()).expect("a text"))
}

/// What the project holds before the import.
struct Before {
    old: [FactRef; 2],
    item: EntryRef,
}

fn before(store: &Store) -> Before {
    let old = [0, 1].map(|n| {
        let run = written(store, n as u64, n, false);
        store.put(run, &[lane()], Some(part(n)), Aborted::Refuse).expect("put")
    });
    let made = store.call_made_as(MACHINE, |_, id| Ok::<_, Infallible>(CallOwned::PutItem(item(id, "a b"))));
    Before { old, item: made.expect("an item") }
}

fn prepare(store: &Store, run: RunId, n: i64, over: Vec<FactRef>) -> FactRef {
    let put = PreparedPut { run, tracks: vec![lane()], range: Some(part(n)), over };
    store.prepare_put(MACHINE, put, Aborted::Allow).expect("prepared")
}

/// An import's puts, each a copy of the old put beside it or none.
struct Prepared {
    copies: [FactRef; 2],
    new: FactRef,
}

/// Every run of the import written and prepared.
fn prepared(store: &Store) -> Prepared {
    let runs = [2, 0, 1].map(|n| written(store, 10 + n as u64, n, true));
    let copies = [prepare(store, runs[1], 0, vec![]), prepare(store, runs[2], 1, vec![])];
    Prepared { copies, new: prepare(store, runs[0], 2, copies.to_vec()) }
}

/// Why an import's maker writes nothing.
#[derive(Debug, PartialEq, Eq)]
enum Meanwhile {
    /// Run `run` came onto the lane and has no copy
    NoCopy { put: FactRef },
    /// Nothing is left of what the import goes onto
    Gone,
}

/// The one call of an import, made from the project as it is: `copies` stand for old puts, `new` is the third recording's.
fn import(store: &Store, b: &Before, copies: &[(FactRef, FactRef)], new: FactRef) -> Result<EntryRef, CallMadeError<Meanwhile>> {
    store.call_made_as(PERSON, |m, next| {
        let state = &m.state;
        let on_lane: Vec<FactRef> = state.puts.iter().filter(|(_, p)| p.tracks.contains(&lane())).map(|(f, _)| *f).collect();
        if on_lane.is_empty() && !state.items.contains_key(&b.item) {
            return Err(Meanwhile::Gone);
        }
        let copy_of = |put: &FactRef| copies.iter().find(|(old, _)| old == put).map(|(_, copy)| *copy);
        let mut show = vec![new];
        for put in &on_lane {
            show.push(copy_of(put).ok_or(Meanwhile::NoCopy { put: *put })?);
        }
        let new_item = next.item_id(0).expect("a short entry");
        let edited = match state.items.get(&b.item) {
            Some(now) => {
                let mut now = now.clone();
                now.payload.value.extend(b" c");
                now
            }
            None => item(new_item, "c"),
        };
        Ok(CallOwned::ShowPuts(ShowPutsOwned {
            show,
            hide: on_lane,
            items: vec![ItemEditOwned::Put(edited)],
            paths: vec![put_path(TABLE, value(1))],
        }))
    })
}

fn pairs(b: &Before, p: &Prepared) -> [(FactRef, FactRef); 2] {
    [(b.old[0], p.copies[0]), (b.old[1], p.copies[1])]
}

/// The person's undo of entry `of`.
fn undo(store: &Store, of: EntryRef) -> Result<EntryRef, StoreError> {
    store.call_as(PERSON, CallOwned::Undo(Undo { of }))
}

fn redo(store: &Store, of: EntryRef) -> Result<EntryRef, StoreError> {
    store.call_as(PERSON, CallOwned::Redo(Redo { of }))
}

/// The runs the lane shows.
fn shown(store: &Store) -> BTreeSet<RunId> {
    store.layers(lane()).iter().map(|l| l.run).collect()
}

fn runs_of(puts: &[FactRef]) -> BTreeSet<RunId> {
    puts.iter().map(|p| p.run).collect()
}

/// The runs an import that was cut off left.
fn left_over(store: &Store) -> Vec<RunId> {
    store.never_shown(|d| d.track_origins.contains_key(&MARK)).expect("answered")
}

fn state(store: &Store) -> ProjectState {
    store.project().state()
}

fn assert_whole(path: &Path, what: &str) {
    let c = check(path, &StoreOptions::deterministic()).expect("checked");
    assert_eq!(c.verdict(), Verdict::Whole, "{what}: {c:?}");
}

/// The store closed, its state held against its entries, and opened again; `cut` starts the next piece before, so that the
/// open starts from the slots.
fn reopened(store: Store, path: &Path, cut: bool) -> Store {
    let was = state(&store);
    if cut {
        store.cut().expect("cut");
    }
    store.close().expect("close");
    drop(store);
    assert_whole(path, "closed");
    let store = open(path);
    assert_eq!(state(&store), was, "as it was closed");
    store
}

#[test]
fn an_import_is_one_step_of_the_person_across_opens() {
    for cut in [false, true] {
        let root = tempfile::tempdir().expect("scratch");
        let path = project_path(root.path());
        let store = open(&path);
        let b = before(&store);
        let p = prepared(&store);
        assert_eq!(shown(&store), runs_of(&b.old), "what is prepared shows nothing");
        assert_eq!(store.project().undo_next_of(PERSON), None, "nor is it on a person's list");
        let was = state(&store);
        let mut store = reopened(store, &path, cut);
        let mut last = import(&store, &b, &pairs(&b, &p), p.new).expect("shown");
        let is = state(&store);
        assert_eq!(shown(&store), runs_of(&[p.copies[0], p.copies[1], p.new]));
        assert_eq!((text(&is, b.item).as_deref(), store.path_value(TABLE)), (Some("a b c"), Some(value(1))));
        for turn in 0..4 {
            store = reopened(store, &path, cut);
            if turn % 2 == 0 {
                last = undo(&store, last).expect("undone");
                assert_eq!(state(&store).puts, was.puts, "turn {turn}");
                assert_eq!((state(&store).items, state(&store).paths), (was.items.clone(), was.paths.clone()));
                assert_eq!(store.project().undo_next_of(PERSON), None, "one step, turn {turn}");
            } else {
                last = redo(&store, last).expect("redone");
                let now = state(&store);
                assert_eq!((&now.puts, &now.withheld), (&is.puts, &is.withheld), "turn {turn}");
                assert_eq!((now.items, now.paths), (is.items.clone(), is.paths.clone()), "turn {turn}");
            }
            assert_eq!(left_over(&store), [], "an import once shown is kept, turn {turn}");
        }
    }
}

/// The old runs stay until they are deleted; the undo is refused from then on, with its reason, and changes nothing.
#[test]
fn an_undo_that_needs_a_deleted_run_is_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let b = before(&store);
    let p = prepared(&store);
    let refused = |r: Result<(), StoreError>, run: RunId| {
        assert!(matches!(&r, Err(StoreError::Project(Refusal::Shown { run: r })) if *r == run), "{r:?}");
    };
    refused(store.delete_run(b.old[0].run), b.old[0].run);
    let at = import(&store, &b, &pairs(&b, &p), p.new).expect("shown");
    refused(store.delete_run(p.new.run), p.new.run);
    store.delete_run(b.old[0].run).expect("nothing shows it");
    let assert_refused = |store: &Store| {
        let was = state(store);
        let undone = undo(store, at);
        assert!(
            matches!(&undone, Err(StoreError::Project(Refusal::Hidden { run })) if *run == b.old[0].run),
            "{undone:?}"
        );
        assert_eq!(state(store), was);
    };
    assert_refused(&store);
    store.compact().expect("compacted");
    assert!(state(&store).runs[&b.old[0].run].removed, "its bytes are gone");
    assert_refused(&store);
    assert_eq!(shown(&store), runs_of(&[p.copies[0], p.copies[1], p.new]));
    let store = reopened(store, &path, false);
    assert_refused(&store);
}

/// A refused call writes no entry: the file reopened holds the state from before.
#[test]
fn a_refused_call_leaves_puts_items_and_paths() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let b = before(&store);
    let p = prepared(&store);
    let was = state(&store);
    let edits = ShowPutsOwned {
        show: vec![p.new],
        hide: vec![b.old[0]],
        items: vec![ItemEditOwned::Put(item(b.item, "changed"))],
        paths: vec![put_path(TABLE, value(1))],
    };
    let of_puts = |why| Refusal::User(UserRefusal::Puts(why));
    let calls = [
        (
            ShowPutsOwned { show: vec![b.old[1]], ..edits.clone() },
            of_puts(PutsRefusal::NotWithheld { put: b.old[1] }),
        ),
        (
            ShowPutsOwned { hide: vec![p.copies[0]], ..edits.clone() },
            of_puts(PutsRefusal::NotShown { put: p.copies[0] }),
        ),
        (
            ShowPutsOwned { show: vec![p.new, p.new], ..edits.clone() },
            of_puts(PutsRefusal::Twice { put: p.new }),
        ),
    ];
    for (call, why) in calls {
        let refused = store.call_as(PERSON, CallOwned::ShowPuts(call));
        assert!(matches!(&refused, Err(StoreError::Project(r)) if *r == why), "{refused:?}");
        assert_eq!(state(&store), was);
    }
    let mut gone = edits.clone();
    gone.paths.push(crate::common_paths::remove("data/none"));
    let refused = store.call_as(PERSON, CallOwned::ShowPuts(gone));
    assert!(matches!(&refused, Err(StoreError::Project(Refusal::User(UserRefusal::Path(_))))), "{refused:?}");
    assert_eq!(state(&store), was, "a path refused last");
    let store = reopened(store, &path, false);
    store.call_as(PERSON, CallOwned::ShowPuts(edits)).expect("each part of it was good");
}

/// Of a put of two tracks, one withdrawn before: hidden and shown again it has exactly the other.
#[test]
fn a_put_partly_withdrawn_comes_back_with_the_rest() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let b = before(&store);
    let mut w = writing(&store, 7, 3, false);
    let second = common::track(3, 1, "second", "a", eventfull_core::EventsDef::INSTANTS);
    w.add_events_track(&second).expect("track");
    let (run, other) = (w.id(), eventfull_store::describe::track_def_id(&second));
    w.close(CloseAs::Closed).expect("close");
    let put = store.put(run, &[lane(), other], Some(part(3)), Aborted::Refuse).expect("put");
    store.withdraw(put, &[lane()]).expect("withdrawn");
    let was = state(&store);
    let hide = ShowPutsOwned {
        show: vec![],
        hide: vec![put, b.old[0]],
        items: vec![],
        paths: vec![],
    };
    let at = store.call_as(PERSON, CallOwned::ShowPuts(hide)).expect("hidden");
    assert_eq!((store.layers(other).len(), shown(&store)), (0, runs_of(&b.old[1..])));
    let store = reopened(store, &path, true);
    undo(&store, at).expect("undone");
    assert_eq!(state(&store).puts, was.puts);
    assert_eq!((store.layers(other).len(), shown(&store)), (1, runs_of(&b.old)));
}

/// A step an import is killed after.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// A run closed, one cut short
    WhileWriting,
    BetweenRecordings,
    /// Every new run closed, a copy cut short
    WhileCopying,
    Prepared,
    Shown,
    Undone,
}

const STEPS: [Step; 6] = [
    Step::WhileWriting,
    Step::BetweenRecordings,
    Step::WhileCopying,
    Step::Prepared,
    Step::Shown,
    Step::Undone,
];

/// Import into the project at `path` up to `step`; what is still being written.
fn import_until(store: &Store, b: &Before, step: Step) -> Option<common::W<eventfull_store::StoreWriter>> {
    match step {
        Step::WhileWriting => {
            written(store, 20, 3, true);
            Some(writing(store, 12, 2, true))
        }
        Step::BetweenRecordings => {
            written(store, 20, 3, true);
            None
        }
        Step::WhileCopying => {
            written(store, 12, 2, true);
            written(store, 10, 0, true);
            Some(writing(store, 11, 1, true))
        }
        Step::Prepared | Step::Shown | Step::Undone => {
            let p = prepared(store);
            if step != Step::Prepared {
                let at = import(store, b, &pairs(b, &p), p.new).expect("shown");
                if step == Step::Undone {
                    undo(store, at).expect("undone");
                }
            }
            None
        }
    }
}

/// The child: imports until the step the file beside the project names, says `ready` and waits to be killed.
#[test]
#[ignore = "the child of the import's kill test; does nothing when run alone"]
fn import_child() {
    let Some(path) = std::env::var_os(ROLE).map(PathBuf::from) else {
        return;
    };
    let step: usize = std::fs::read_to_string(path.with_extension("step")).expect("the step").parse().expect("a number");
    let store = open(&path);
    let b = before(&store);
    let _writing = import_until(&store, &b, STEPS[step]);
    store.project().flush().expect("flush");
    writeln!(std::io::stdout().lock(), "ready").expect("stdout");
    let mut line = String::new();
    // until killed: the parent never writes
    std::io::stdin().read_line(&mut line).expect("stdin");
    panic!("the child is killed before its stdin ends");
}

#[test]
fn an_import_killed_at_any_step_is_taken_back_or_whole() {
    std::thread::scope(|s| {
        for (n, step) in STEPS.into_iter().enumerate() {
            s.spawn(move || {
                let root = tempfile::tempdir().expect("scratch");
                let path = project_path(root.path());
                std::fs::write(path.with_extension("step"), n.to_string()).expect("written");
                let (mut child, stdin, _lines) = spawn_child("show_puts::import_child", (ROLE, &path));
                // SIGKILL, which leaves no core
                child.kill().expect("kill");
                child.wait().expect("killed");
                drop(stdin);
                assert_after_kill(&path, step);
            });
        }
    });
}

/// What the next open finds of an import killed after `step`, and does with it.
fn assert_after_kill(path: &Path, step: Step) {
    let store = open(path);
    assert_whole(path, &format!("{step:?}"));
    let now = state(&store);
    let old: BTreeSet<RunId> = [0, 1].map(|n| common_run(&store, n)).into();
    let imported: BTreeSet<RunId> = now.runs.keys().filter(|r| !old.contains(r)).copied().collect();
    let the_item = *now.items.keys().next().expect("the item");
    let count = match step {
        Step::BetweenRecordings => 1,
        Step::WhileWriting => 2,
        _ => 3,
    };
    assert_eq!((imported.len(), now.items.len()), (count, 1), "{step:?}");
    if step == Step::Shown {
        assert_eq!((shown(&store), left_over(&store)), (imported, vec![]), "the whole import");
        assert_eq!((text(&now, the_item).as_deref(), store.path_value(TABLE)), (Some("a b c"), Some(value(1))));
        store.undo_as(PERSON).expect("undone");
        assert_eq!((shown(&store), left_over(&store)), (old, vec![]));
        return;
    }
    assert_eq!(shown(&store), old, "{step:?}: the old runs as before");
    assert_eq!((text(&now, the_item).as_deref(), store.path_value(TABLE)), (Some("a b"), None), "{step:?}");
    let found = left_over(&store);
    if step == Step::Undone {
        assert_eq!(found, [], "a redo needs them");
        store.redo_as(PERSON).expect("redone");
        assert_eq!(shown(&store), imported);
        return;
    }
    assert_eq!(found.iter().copied().collect::<BTreeSet<_>>(), imported, "{step:?}");
    for run in found {
        store.call_as(MACHINE, CallOwned::DeleteRun(RunOnly { run })).expect("closed, and nothing shows it");
    }
    assert_eq!((shown(&store), left_over(&store)), (old, vec![]), "{step:?}: taken back");
    store.compact().expect("compacted");
    store.close().expect("close");
    drop(store);
    assert_whole(path, &format!("{step:?}, taken back"));
    let store = open(path);
    assert_eq!((left_over(&store), store.project().undo_next_of(PERSON)), (vec![], None), "{step:?}");
}

/// The run of recording `n` before the import: the one whose record says so.
fn common_run(store: &Store, n: u64) -> RunId {
    let said = |run: &RunId| store.run_record(*run).is_ok_and(|r| r.producer.git_sha == format!("{n:x}"));
    state(store).runs.keys().copied().find(said).expect("an old run")
}

/// Somebody else's edit between the preparation and the call, and the undo after it, which leaves that edit.
#[test]
fn an_import_takes_the_project_as_it_is_by_then() {
    let with = |edit: &dyn Fn(&Store, &Before)| {
        let root = tempfile::tempdir().expect("scratch");
        let store = open(&project_path(root.path()));
        let b = before(&store);
        let p = prepared(&store);
        edit(&store, &b);
        (root, store, b, p)
    };
    let undone = |store: &Store, at: EntryRef, was: &ProjectState| {
        undo(store, at).expect("undone");
        let now = state(store);
        assert_eq!((&now.puts, &now.items, &now.paths), (&was.puts, &was.items, &was.paths));
    };

    // the item was renamed: the import adds to what it is now
    let (_root, store, b, p) = with(&|s, b| _ = s.call_as(MACHINE, CallOwned::PutItem(item(b.item, "renamed"))).expect("renamed"));
    let was = state(&store);
    let at = import(&store, &b, &pairs(&b, &p), p.new).expect("shown");
    assert_eq!(text(&state(&store), b.item).as_deref(), Some("renamed c"));
    undone(&store, at, &was);

    // the item was deleted: a new one, and the old one stays away
    let delete = |id| CallOwned::DeleteItem(DeleteItem { id });
    let (_root, store, b, p) = with(&|s, b| _ = s.call_as(MACHINE, delete(b.item)).expect("deleted"));
    let was = state(&store);
    let at = import(&store, &b, &pairs(&b, &p), p.new).expect("shown");
    let items = state(&store).items;
    assert_eq!(items.keys().copied().collect::<Vec<_>>(), [at.item_id(0).expect("a short entry")]);
    undone(&store, at, &was);

    // a put to hide was withdrawn, or its run deleted too: neither it nor its copy
    for deleted in [false, true] {
        let (_root, store, b, p) = with(&|s, b| {
            s.withdraw(b.old[0], &[lane()]).expect("withdrawn");
            if deleted {
                s.delete_run(b.old[0].run).expect("deleted");
            }
        });
        let was = state(&store);
        let at = import(&store, &b, &pairs(&b, &p), p.new).expect("shown");
        assert_eq!(shown(&store), runs_of(&[p.copies[1], p.new]));
        assert_eq!(left_over(&store), [p.copies[0].run], "the copy not needed is to be taken back");
        undone(&store, at, &was);
    }

    // another run came onto the lane: nothing is written, its copy is made, then it goes
    let late = std::cell::Cell::new(None);
    let (_root, store, b, p) = with(&|s, _| {
        let run = written(s, 5, 4, false);
        late.set(Some(s.put(run, &[lane()], Some(part(4)), Aborted::Refuse).expect("put")));
    });
    let late = late.get().expect("the put");
    let was = state(&store);
    let refused = import(&store, &b, &pairs(&b, &p), p.new);
    assert!(
        matches!(&refused, Err(CallMadeError::Maker(Meanwhile::NoCopy { put })) if *put == late),
        "{refused:?}"
    );
    assert_eq!(state(&store), was);
    let copy = prepare(&store, written(&store, 15, 4, true), 4, vec![]);
    let was = state(&store);
    let at = import(&store, &b, &[pairs(&b, &p)[0], pairs(&b, &p)[1], (late, copy)], p.new).expect("shown");
    assert_eq!(shown(&store), runs_of(&[p.copies[0], p.copies[1], p.new, copy]));
    undone(&store, at, &was);

    // the lane and its item are gone: nothing is written, and the import's runs are taken back
    let (_root, store, b, p) = with(&|s, b| {
        for old in b.old {
            s.withdraw(old, &[lane()]).expect("withdrawn");
        }
        s.call_as(MACHINE, delete(b.item)).expect("deleted");
    });
    let was = state(&store);
    let refused = import(&store, &b, &pairs(&b, &p), p.new);
    assert!(matches!(refused, Err(CallMadeError::Maker(Meanwhile::Gone))), "{refused:?}");
    assert_eq!(state(&store), was);
    assert_eq!(left_over(&store).len(), 3);
}

/// A later edit of the item refuses the undo by the name of that edit, and nothing goes.
#[test]
fn an_undo_after_a_later_edit_of_the_item_is_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    let b = before(&store);
    let p = prepared(&store);
    let of = import(&store, &b, &pairs(&b, &p), p.new).expect("shown");
    let by = store.call_as(MACHINE, CallOwned::PutItem(item(b.item, "later"))).expect("edited");
    let was = state(&store);
    let refused = store.undo_as(PERSON);
    let why = Refusal::ChangedSince { of, by };
    assert!(matches!(&refused, Err(StoreError::Project(r)) if *r == why), "{refused:?}");
    assert_eq!(state(&store), was);
}

/// What is left over: marked runs no put ever showed, whoever holds them now left out.
#[test]
fn only_runs_nobody_was_ever_shown_are_left_over() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    before(&store);
    let bare = written(&store, 30, 5, true);
    let withheld = written(&store, 31, 5, true);
    prepare(&store, withheld, 5, vec![]);
    let plain = written(&store, 32, 5, true);
    let put = store.put(plain, &[lane()], Some(part(5)), Aborted::Refuse).expect("put");
    store.withdraw(put, &[lane()]).expect("withdrawn");
    let pinned = written(&store, 33, 6, true);
    let pin = eventfull_core::Pin { track: lane(), run: pinned, range: Some(part(6)) };
    store.call(CallOwned::Pin(pin)).expect("pinned");
    let of_path = written(&store, 34, 6, true);
    let mut named = value(1);
    named.runs.push(of_path);
    store.edit_paths(vec![put_path(TABLE, named)]).expect("named");
    let open_run = writing(&store, 35, 6, true);
    let running = open_run.id();
    assert_eq!(left_over(&store), [bare, withheld]);
    assert_eq!(
        store.never_shown(|d| d.track_origins.contains_key(&TrackId(1))).expect("answered"),
        [],
        "of another mark"
    );
    open_run.close(CloseAs::Closed).expect("close");
    assert_eq!(left_over(&store), [bare, withheld, running]);
    store.delete_run(bare).expect("deleted");
    let store = reopened(store, &path, true);
    assert_eq!(left_over(&store), [withheld, running]);
}

#[test]
fn a_put_of_an_unsaved_run_is_not_prepared() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    before(&store);
    let options = RunOptions {
        storage: eventfull_store::Storage::Unsaved { bytes_max: eventfull_store::MEMORY_BYTES_MIN },
        ..RunOptions::deterministic()
    };
    let w = store.begin_run(&common::run_record(9), options).expect("begin");
    let run = w.id();
    let put = PreparedPut { run, tracks: vec![], range: None, over: vec![] };
    let refused = store.prepare_put(MACHINE, put, Aborted::Allow);
    assert!(
        matches!(&refused, Err(StoreError::Runs(RunRefused::Unsaved { run: r })) if *r == run),
        "{refused:?}"
    );
}

/// The file ended at each block written since the runs were prepared, and within it, as a kill leaves it: an open finds the
/// puts, the item and the path of one entry or of the one before, never of both, and each put under one key.
#[test]
fn a_move_between_shown_and_withheld_is_all_or_none() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let b = before(&store);
    let p = prepared(&store);
    // an undone import and a prepared one differ only in what a search for left-over runs finds
    let told = |store: &Store| (state(store), left_over(store));
    let mut states = vec![told(&store)];
    let len = || {
        store.project().flush().expect("flush");
        std::fs::metadata(&path).expect("the file").len() as usize
    };
    let from = len();
    let mut last = import(&store, &b, &pairs(&b, &p), p.new).expect("shown");
    states.push(told(&store));
    for again in [false, true, false] {
        last = if again { redo(&store, last) } else { undo(&store, last) }.expect("turned");
        states.push(told(&store));
    }
    store.cut().expect("cut");
    let to = len();
    let bytes = std::fs::read(&path).expect("the file");
    let mut seen = BTreeSet::new();
    let ends = crate::recover::boundaries(&bytes[..to]);
    let ends: Vec<usize> = ends.into_iter().filter(|e| *e >= from).collect();
    assert!(ends.len() > 8, "a block of each entry, and of its slots");
    for (n, end) in ends.iter().flat_map(|e| [*e, (*e + 7).min(to)]).enumerate() {
        let torn = root.path().join(format!("torn-{n}.wwt"));
        std::fs::write(&torn, &bytes[..end]).expect("written");
        let store = open(&torn);
        let (now, left) = told(&store);
        // the runs count the opens; what is shown, held back, named and at a path is of one entry
        let alike = |(s, l): &(ProjectState, Vec<RunId>)| {
            (&s.puts, &s.withheld, &s.items, &s.paths, l) == (&now.puts, &now.withheld, &now.items, &now.paths, &left)
        };
        seen.insert(states.iter().position(alike).unwrap_or_else(|| panic!("cut at {end}: of no entry")));
        assert!(now.puts.keys().all(|f| !now.withheld.contains_key(f)), "cut at {end}");
        store.call_as(MACHINE, CallOwned::PutItem(item(b.item, "after"))).expect("an edit goes on");
        store.close().expect("close");
        drop(store);
        assert_whole(&torn, &format!("cut at {end}"));
    }
    assert_eq!(seen.into_iter().collect::<Vec<_>>(), [0, 1, 2], "before it, shown, and taken back");
}

/// The entries of the project file at `path`.
fn entries(path: &Path) -> Vec<EntryOwned> {
    let bytes = std::fs::read(path).expect("read");
    let (mut found, mut buf) = (Vec::new(), Vec::new());
    let mut blocks = FileBlocks::new(&bytes[..]);
    while let Some(block) = blocks.next_block() {
        let block = block.expect("a good block");
        if !block.kind.holds_records() {
            continue;
        }
        for r in block.decode(&mut buf).expect("decodes").records() {
            let r = r.expect("a record");
            if let (RecordTrack::Data(_), Ok(e)) = (r.track, EntryOwned::from_ww_bytes_owned(r.item)) {
                found.push(e);
            }
        }
    }
    found
}

/// The slot of a withheld put in the closed file at `path` made one of another kind, and carried so into a next piece when
/// `cut`.
fn damage_slot(path: &Path, put: FactRef, cut: bool) {
    let last = entries(path).iter().filter_map(|e| e.place).max().expect("a place");
    let w = crate::foreign_slots::OtherWriter::of(path);
    w.slot(last, SlotKey::Withheld(put), &SlotOwned::Head(HeadSlot { applied: 0, next: 0, base: None }));
    if cut { w.cut(last) } else { w.close() }
}

/// The slot of a withheld put says something else: where the entries are there, they stand and the check tells of the slot;
/// where the slots are all there is, the put is missing and told as lost. It is shown in neither.
#[test]
fn a_damaged_slot_of_a_withheld_put_is_told_and_never_shows_it() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p");
    let project = ProjectOptions { layout: ProjectLayout::Pieces, ..ProjectOptions::deterministic() };
    let options = StoreOptions { project, ..StoreOptions::deterministic() };
    let store = Store::open(&path, options.clone()).expect("open");
    let b = before(&store);
    let p = prepared(&store);
    store.cut().expect("cut");
    store.call_as(MACHINE, CallOwned::PutItem(item(b.item, "after"))).expect("edited");
    store.close().expect("close");
    drop(store);
    let pieces = ww_tape_fs::chain::piece_files(&path).expect("the pieces");
    let bytes: Vec<Vec<u8>> = pieces.iter().map(|f| std::fs::read(&f.path).expect("read")).collect();

    let whole = root.path().join("whole.wwt");
    std::fs::write(&whole, bytes.concat()).expect("written");
    damage_slot(&whole, p.new, false);
    let c = check(&whole, &options).expect("checked");
    let key = SlotKey::Withheld(p.new);
    assert!(c.differs.iter().any(|d| d.object == key && d.in_file && !d.when_opened), "{c:?}");
    assert_eq!(c.differs.iter().find(|d| d.object == key).and_then(|d| d.kind()), Some(ObjectKind::Put));
    let store = open(&whole);
    assert_eq!(shown(&store), runs_of(&b.old));
    assert!(state(&store).withheld.contains_key(&p.new), "its entry is there");
    drop(store);

    let last = root.path().join("last.wwt");
    std::fs::write(&whole, bytes.concat()).expect("written");
    damage_slot(&whole, p.new, true);
    std::fs::write(&last, common::pieces_of(&whole).last().expect("a piece")).expect("written");
    let c = check(&last, &options).expect("checked");
    assert!(c.undecided.iter().any(|u| matches!(u, Undecided::SlotsLost { slots: 1 })), "{c:?}");
    let store = open(&last);
    assert_eq!((shown(&store), store.project().lost().slots), (runs_of(&b.old), 1));
    assert!(!state(&store).withheld.contains_key(&p.new));
    let refused = store.never_shown(|_| true);
    assert!(matches!(&refused, Err(StoreError::Refused(Refused::SlotsLeftOut { slots: 1, .. }))), "{refused:?}");
}

/// A project states the wire of withheld puts from the first of them on; an older build reads every other, and refuses this
/// one by name.
#[test]
fn an_older_build_reads_a_project_until_a_put_is_withheld() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let states = |path: &Path| crate::format::wire_of(&std::fs::read(path).expect("the file")).expect("a wire");
    let older = |path: &Path| reads_wire(WIRE_OF_PATHS, Some(states(path)));
    let store = open(&path);
    before(&store);
    store.edit_paths(vec![put_path(TABLE, value(3))]).expect("put");
    let gone = written(&store, 10, 2, false);
    store.put(gone, &[lane()], Some(part(2)), Aborted::Refuse).expect("put");
    let store = reopened(store, &path, true);
    store.project().flush().expect("flush");
    assert_eq!((states(&path), older(&path)), (WIRE_OF_PATHS, true), "puts, items and paths as before");
    let run = written(&store, 11, 3, true);
    store.project().flush().expect("flush");
    assert!(older(&path), "a run kept back is no withheld put");
    prepare(&store, run, 3, vec![]);
    store.cut().expect("cut");
    store.close().expect("close");
    drop(store);
    assert_eq!((states(&path), older(&path)), (WIRE_OF_WITHHELD_PUTS, false));
    let bytes = std::fs::read(&path).expect("the file");
    let last = crate::format::pieces(&bytes).pop().expect("a piece");
    assert_eq!(crate::format::wire_of(&last), Some(WIRE_OF_WITHHELD_PUTS), "each piece since");
    let refused = Refused::WireLine {
        krate: "eventfull_core",
        file: Some(states(&path)),
        reads: WIRE_OF_PATHS,
    };
    let said = StoreError::Refused(refused).to_string();
    assert!(said.contains("eventfull_core") && said.contains("w4.22") && said.contains("w4.21"), "{said}");
    assert!(reads_wire(WIRE_OF_PATHS, Some(WIRE_WITHOUT_BLOBS)));
}
