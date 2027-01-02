//! The user layer on the project file: markers, pins and map segments as calls, undo and redo as one stack across the
//! project track and every facts track, kept over a reopen; the host's hook that adjusts or vetoes a call.

use std::sync::{Arc, Mutex};

use eventfull_core::{
    Actor, ActorId, AnchorOwned, CLIP_EFFECTS_MAX, CLIP_PATH, CallOwned, ClipOwned, ClipSource, EntryRef, EventsDef, OnOwned, Place,
    ProjectRef, ProjectState, PutOwned, Refusal, RunId, RunOnly, TrackId, TypedItemOwned, UserItemOwned,
};
use eventfull_store::{
    CallHook, CloseAs, HookVerdict, ProjectFile, ProjectOptions, Refused, RunOptions, RunWriter, StoreError, WallClock, WallSource,
    describe::track_def_id,
};
use eventfull_time::{Tick, TickSpan};
use shrink_wrap::prelude::*;

use crate::common::{HOST, clock, run_record, track};

/// A closed run of `run_record(seed)` in `project` with one events track; its id and the track's.
fn run(project: &ProjectFile, seed: u64) -> (RunId, TrackId) {
    let options = RunOptions { lineage: None, live_log: None, ..RunOptions::deterministic() };
    let mut w = RunWriter::begin_in(project, &run_record(seed), options).expect("begun");
    w.add_clock(&clock(HOST, "host")).expect("clock");
    let def = track(1, 1, "rx", "a", EventsDef::INSTANTS);
    let mut h = w.add_events_track(&def).expect("track");
    h.push(Tick(1), Tick(1), 0, b"x").expect("push");
    drop(h);
    let id = w.id();
    w.close(CloseAs::Closed).expect("closed");
    (id, track_def_id(&def))
}

fn options(actor: u64) -> ProjectOptions {
    ProjectOptions {
        actor: Actor { id: ActorId(actor), session: actor },
        ..ProjectOptions::deterministic()
    }
}

/// A marker at tick `at` on the host clock, its id `n`.
fn marker(project: &ProjectFile, n: u64, at: i64) -> UserItemOwned {
    UserItemOwned {
        id: EntryRef::Project(ProjectRef { project: project.id(), ordinal: 1000 + n }),
        anchors: vec![AnchorOwned {
            clock: HOST,
            place: Place::At(Tick(at)),
            on: OnOwned::Time,
            run: None,
        }],
        parent: None,
        payload: TypedItemOwned { ty: eventfull_core::type_ref_owned("Marker"), value: Vec::new() },
        based_on: None,
        attachments: Vec::new(),
    }
}

fn reopen(project: ProjectFile, path: &std::path::Path, actor: u64) -> ProjectFile {
    project.close().expect("closed");
    drop(project);
    ProjectFile::open(path, options(actor)).expect("reopened")
}

fn refusal(r: Result<EntryRef, StoreError>) -> Refusal {
    match r {
        Err(StoreError::Project(r)) => r,
        other => panic!("not a refusal of the project: {other:?}"),
    }
}

/// A put on a run's facts track, a delete on another's and a marker on the project track, undone and redone by the
/// stack with the project closed and opened between steps: each step gives the state the edits in force make.
#[test]
fn undo_and_redo_of_a_put_a_delete_and_a_marker_survive_reopens() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let project = ProjectFile::create(&path, options(1)).expect("created");
    let (a, t) = run(&project, 1);
    let (b, _) = run(&project, 2);
    let mut states: Vec<ProjectState> = vec![project.state()];
    let m = marker(&project, 1, 40);
    let edits = [
        CallOwned::Put(PutOwned {
            run: a,
            tracks: vec![t],
            range: None,
            over: Vec::new(),
            from: None,
            withheld: false,
        }),
        CallOwned::DeleteRun(RunOnly { run: b }),
        CallOwned::PutItem(m.clone()),
    ];
    for e in edits {
        project.call(e).expect("an edit");
        states.push(project.state());
    }
    assert!(project.state().items.contains_key(&m.id));
    let mut project = reopen(project, &path, 1);
    assert_eq!(project.state(), states[3], "read back");
    for (redo, at) in [
        (false, 2),
        (false, 1),
        (true, 2),
        (false, 1),
        (false, 0),
        (true, 1),
        (true, 2),
        (true, 3),
    ] {
        if redo {
            project.redo().expect("a redo");
        } else {
            project.undo().expect("an undo");
        }
        assert_eq!(project.state(), states[at], "after {} to {at}", if redo { "redo" } else { "undo" });
        project = reopen(project, &path, 1);
        assert_eq!(project.state(), states[at], "{at} read back");
    }
    assert!(matches!(project.redo(), Err(StoreError::Refused(Refused::NothingToRedo))));
    project.close().expect("closed");
}

/// An undo of an item another actor moved since is refused until that move is reverted; another actor's edit is
/// reverted, not undone.
#[test]
fn an_undo_under_another_actors_change_waits_for_a_revert() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let project = ProjectFile::create(&path, options(1)).expect("created");
    let m = marker(&project, 1, 40);
    let made = project.call(CallOwned::PutItem(m.clone())).expect("made");
    let project = reopen(project, &path, 2);
    let moved = project.call(CallOwned::PutItem(marker(&project, 1, 70))).expect("moved");
    assert_eq!(project.item_version(m.id), Some(moved));
    let project = reopen(project, &path, 1);
    assert_eq!(project.undo_next(), Some(CallOwned::Undo(eventfull_core::Undo { of: made })));
    assert_eq!(refusal(project.undo()), Refusal::ChangedSince { of: made, by: moved });
    assert_eq!(
        refusal(project.call(CallOwned::Undo(eventfull_core::Undo { of: moved }))),
        Refusal::OtherActor { of: moved }
    );
    project.call(CallOwned::Revert(eventfull_core::Revert { of: moved })).expect("reverted");
    assert_eq!(project.state().items.get(&m.id), Some(&m));
    project.undo().expect("the revert undone");
    assert_eq!(project.state().items.get(&m.id), Some(&marker(&project, 1, 70)), "the move back");
    project.close().expect("closed");
}

/// Snaps markers to tens, vetoes those before 0 and every undo; notes every call it sees.
struct Snap {
    seen: Mutex<Vec<CallOwned>>,
}

impl CallHook for Snap {
    fn check(&self, call: &CallOwned, _actor: Actor, _state: &ProjectState) -> HookVerdict {
        self.seen.lock().expect("no panic").push(call.clone());
        match call {
            CallOwned::PutItem(i) => match i.anchor().map(|a| a.place) {
                Some(Place::At(Tick(t))) if t < 0 => HookVerdict::Veto("before the start"),
                Some(Place::At(Tick(t))) => {
                    let mut snapped = i.clone();
                    snapped.anchors[0].place = Place::At(Tick((t + 5) / 10 * 10));
                    HookVerdict::Adjust(Box::new(CallOwned::PutItem(snapped)))
                }
                _ => HookVerdict::Accept,
            },
            CallOwned::Undo(_) => HookVerdict::Veto("no undo here"),
            _ => HookVerdict::Accept,
        }
    }
}

/// The hook adjusts and vetoes the calls made through the project, undos too, and never sees a writer's own.
#[test]
fn a_hook_adjusts_and_vetoes_edits() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let project = ProjectFile::create(&path, options(1)).expect("created");
    let hook = Arc::new(Snap { seen: Mutex::new(Vec::new()) });
    project.set_hook(Some(hook.clone()));
    let (_, _) = run(&project, 1);
    let m = marker(&project, 1, 44);
    project.call(CallOwned::PutItem(m.clone())).expect("snapped");
    assert_eq!(project.state().items[&m.id].anchor().map(|a| a.place), Some(Place::At(Tick(40))));
    let early = marker(&project, 2, -3);
    let vetoed = project.call(CallOwned::PutItem(early.clone()));
    assert!(
        matches!(vetoed, Err(StoreError::Refused(Refused::Vetoed { why: "before the start" }))),
        "{vetoed:?}"
    );
    assert!(!project.state().items.contains_key(&early.id), "a vetoed call changes nothing");
    assert!(matches!(project.undo(), Err(StoreError::Refused(Refused::Vetoed { .. }))));
    let seen = hook.seen.lock().expect("no panic").clone();
    assert_eq!(seen.len(), 3, "the two markers and the undo, not the run's began and closed: {seen:?}");
    project.set_hook(None);
    project.undo().expect("no hook, the undo is made");
    assert!(project.state().items.is_empty());
    let pin = eventfull_core::Pin {
        track: TrackId(1),
        run: RunId { record: [9; 16], nonce: 0 },
        range: None,
    };
    assert!(
        matches!(refusal(project.call(CallOwned::Pin(pin))), Refusal::Missing(_)),
        "a pin of a run not there"
    );
    project.close().expect("closed");
}

/// Two actors edit through one writer: each entry names its actor, the hook sees it, each undo stack is the actor's
/// own, and a delete by one is named as such until the other reverts it; it stays so over a reopen.
#[test]
fn two_actors_edit_through_one_writer_with_their_own_stacks() {
    struct Seen(Mutex<Vec<ActorId>>);
    impl CallHook for Seen {
        fn check(&self, _: &CallOwned, actor: Actor, _: &ProjectState) -> HookVerdict {
            self.0.lock().expect("not poisoned").push(actor.id);
            HookVerdict::Accept
        }
    }
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let project = ProjectFile::create(&path, options(1)).expect("created");
    let seen = Arc::new(Seen(Mutex::new(Vec::new())));
    project.set_hook(Some(seen.clone()));
    let widget = Actor { id: ActorId(7), session: 1 };
    let agent = Actor { id: ActorId(8), session: 2 };
    let m = marker(&project, 1, 5);
    let made = project.call_as(widget, CallOwned::PutItem(m.clone())).expect("the widget's marker");
    let deleted = project
        .call_as(agent, CallOwned::DeleteItem(eventfull_core::DeleteItem { id: m.id }))
        .expect("the agent's delete");
    assert_eq!(project.actor_of(made), Some(widget.id));
    assert_eq!(project.actor_of(deleted), Some(agent.id));
    assert_eq!(*seen.0.lock().expect("not poisoned"), vec![widget.id, agent.id], "the hook sees each actor");
    assert_eq!(project.undo_next(), None, "the open's actor made no edit");
    assert_eq!(project.undo_next_of(widget), Some(CallOwned::Undo(eventfull_core::Undo { of: made })));
    assert_eq!(refusal(project.undo_as(widget)), Refusal::ChangedSince { of: made, by: deleted });
    assert_eq!(project.item_gone_by(m.id), Some(deleted));
    let project = reopen(project, &path, 1);
    assert_eq!(project.item_gone_by(m.id), Some(deleted), "kept over a reopen");
    assert_eq!(project.actor_of(deleted), Some(agent.id));
    project
        .call_as(widget, CallOwned::Revert(eventfull_core::Revert { of: deleted }))
        .expect("reverted");
    assert_eq!(project.state().items.get(&m.id), Some(&m), "back");
    project.undo_as(widget).expect("the revert undone");
    assert!(!project.state().items.contains_key(&m.id), "gone again");
    project.redo_as(widget).expect("redone");
    assert_eq!(project.state().items.get(&m.id), Some(&m));
}

/// Each entry reads back at the wall time it was written at, also over a reopen; an entry never made has none.
#[test]
fn the_wall_time_of_an_entry_reads_back_over_a_reopen() {
    #[derive(Debug, Default)]
    struct Steps(std::sync::atomic::AtomicI64);
    impl WallSource for Steps {
        fn now(&self) -> Tick {
            Tick(self.0.load(std::sync::atomic::Ordering::Relaxed))
        }
    }
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let clock = Arc::new(Steps::default());
    let project = ProjectFile::create(&path, ProjectOptions { wall: WallClock::Source(clock.clone()), ..options(1) }).expect("created");
    let put_at = |n: u64, wall: i64| {
        clock.0.store(wall, std::sync::atomic::Ordering::Relaxed);
        project.call(CallOwned::PutItem(marker(&project, n, 5))).expect("the marker")
    };
    let (first, second) = (put_at(1, 1_000), put_at(2, 7_000));
    let never = EntryRef::Project(ProjectRef { project: project.id(), ordinal: 9_999 });
    assert_eq!([first, second, never].map(|e| project.wall_of(e)), [Some(Tick(1_000)), Some(Tick(7_000)), None]);
    let project = reopen(project, &path, 1);
    assert_eq!([first, second].map(|e| project.wall_of(e)), [Some(Tick(1_000)), Some(Tick(7_000))]);
}

/// A clip with as many effects as one may hold, each of `len` bytes, all `fill`.
fn full_clip(project: &ProjectFile, len: usize, fill: u8) -> UserItemOwned {
    let span = TickSpan::new(Tick(0), Tick(600_000)).expect("in order");
    let effect = TypedItemOwned {
        ty: eventfull_core::type_ref_owned("Bleep"),
        value: vec![fill; len],
    };
    let clip = ClipOwned {
        name: String::new(),
        colour: None,
        sources: vec![ClipSource {
            anchor: 0,
            track: TrackId(7),
            clock: HOST,
            range: span,
            run: None,
        }],
        effects: vec![effect; CLIP_EFFECTS_MAX],
    };
    let anchor = AnchorOwned {
        clock: HOST,
        place: Place::Span(span),
        on: OnOwned::Track(TrackId(8)),
        run: None,
    };
    let payload = TypedItemOwned {
        ty: eventfull_core::type_ref_owned(CLIP_PATH),
        value: clip.to_ww_bytes_owned().expect("encodes"),
    };
    UserItemOwned { anchors: vec![anchor], payload, ..marker(project, 1, 0) }
}

/// A clip at the limit of its effects is put, changed whole and taken back, and each step reads back after a reopen: no
/// limit on an entry or on what undoes it comes first.
#[test]
fn a_clip_with_the_most_effects_is_stored_changed_undone_and_read_back() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let project = ProjectFile::create(&path, options(1)).expect("created");
    let (first, second) = (full_clip(&project, 200, 1), full_clip(&project, 200, 2));
    project.call(CallOwned::PutItem(first.clone())).expect("put");
    let project = reopen(project, &path, 1);
    assert_eq!(project.state().items.get(&first.id), Some(&first), "put");
    project.call(CallOwned::PutItem(second.clone())).expect("changed");
    let project = reopen(project, &path, 1);
    assert_eq!(project.state().items.get(&first.id), Some(&second), "changed");
    project.undo().expect("undone");
    let project = reopen(project, &path, 1);
    assert_eq!(project.state().items.get(&first.id), Some(&first), "undone");
}
