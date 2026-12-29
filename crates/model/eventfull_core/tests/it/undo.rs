//! Undo, redo and revert as one stack in file order across the project track and every facts track: an actor's
//! undo takes back its newest edit in force, its redo its newest undo; an undo is refused where a later entry in force
//! changed the same thing, or where the entry is another actor's.
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

use eventfull_core::*;
use exact_units::Ratio64;
use proptest::prelude::*;

use crate::entries::{ACTOR, PROJECT};
use crate::round_trip::{item_at, run, span};

const OTHER: Actor = Actor { id: ActorId(2), session: 9 };
const T: TrackId = TrackId(5);

/// Runs 1 to 3 begun on tracks 5 and 6 and closed, by a writer of actor 0.
fn begun() -> ProjectModel {
    let writer = Actor { id: ActorId(0), session: 0 };
    let mut m = ProjectModel::new(PROJECT);
    for r in 1..=3 {
        let call = CallOwned::Began(TracksOwned { run: run(r), tracks: vec![T, TrackId(6)] });
        m.apply(Tick(0), writer, &call).expect("began");
        m.apply(Tick(0), writer, &CallOwned::Closed(RunOnly { run: run(r) })).expect("closed");
    }
    m
}

fn put(r: u8) -> CallOwned {
    CallOwned::Put(PutOwned {
        run: run(r),
        tracks: vec![T],
        range: None,
        over: Vec::new(),
        from: None,
        withheld: false,
    })
}

/// A marker item with id `n`, at tick `at`.
fn marker(n: u64, at: i64) -> UserItemOwned {
    UserItemOwned {
        id: EntryRef::Project(ProjectRef { project: PROJECT, ordinal: n }),
        ..item_at(Place::At(Tick(at)))
    }
}

#[expect(clippy::needless_pass_by_value, reason = "each call is built where it is applied")]
fn apply(m: &mut ProjectModel, actor: Actor, call: CallOwned) -> EntryRef {
    m.apply(Tick(0), actor, &call).unwrap_or_else(|r| panic!("{call:?} refused: {r:?}")).0
}

/// Apply the next undo or redo of `actor`, which must have one.
fn step(m: &mut ProjectModel, actor: Actor, redo: bool) -> EntryRef {
    let call = if redo { m.redo_next(actor.id) } else { m.undo_next(actor.id) };
    apply(m, actor, call.expect("a step to take"))
}

/// A put, a delete and a marker, three edits on three tracks: undone in each of the six orders, every state between
/// is the one of the edits still in force.
#[test]
fn undo_of_a_put_a_delete_and_a_marker_in_any_order_restores_each_state() {
    let edits = [
        put(1),
        CallOwned::DeleteRun(RunOnly { run: run(2) }),
        CallOwned::PutItem(marker(100, 4)),
    ];
    let orders = [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]];
    for order in orders {
        let mut m = begun();
        let at: Vec<EntryRef> = edits.iter().map(|e| apply(&mut m, ACTOR, e.clone())).collect();
        let tracks: std::collections::BTreeSet<EntryTrack> = at.iter().map(EntryRef::track).collect();
        assert_eq!(tracks.len(), 3, "three tracks");
        let mut left = vec![true; 3];
        for i in order {
            apply(&mut m, ACTOR, CallOwned::Undo(Undo { of: at[i] }));
            left[i] = false;
            let mut want = begun();
            for (e, _) in edits.iter().zip(&left).filter(|(_, l)| **l) {
                apply(&mut want, ACTOR, e.clone());
            }
            assert_eq!(m.state, want.state, "order {order:?}, undone through {i}");
        }
        assert_eq!(m.state, begun().state, "order {order:?}: all undone");
        assert_eq!(m.undo_next(ACTOR.id), None, "nothing left to undo");
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Edits of an actor, then any steps of undo and redo: the state is always that after the edits up to a
    /// cursor, which an undo moves back by one and a redo forward by one.
    #[test]
    fn undo_and_redo_steps_walk_the_states_of_the_edits(kinds in prop::collection::vec(0u8..6, 1..12), steps in prop::collection::vec(any::<bool>(), 0..40)) {
        let mut m = begun();
        let mut states = vec![m.state.clone()];
        let mut shown = [false; 3];
        for (n, k) in kinds.iter().enumerate() {
            let r = usize::from(k % 3);
            let call = match k / 3 {
                0 if !shown[r] => put(k % 3 + 1),
                _ => CallOwned::PutItem(marker(1000 + n as u64 % 3, i64::try_from(n).expect("few"))),
            };
            if let CallOwned::Put(_) = call {
                shown[r] = true;
            }
            apply(&mut m, ACTOR, call);
            states.push(m.state.clone());
        }
        let top = states.len() - 1;
        let mut cursor = top;
        for redo in steps {
            let can = if redo { cursor < top } else { cursor > 0 };
            let next = if redo { m.redo_next(ACTOR.id) } else { m.undo_next(ACTOR.id) };
            prop_assert_eq!(next.is_some(), can, "a step there is exactly while the cursor can move");
            if can {
                step(&mut m, ACTOR, redo);
                cursor = if redo { cursor + 1 } else { cursor - 1 };
            }
            prop_assert_eq!(&m.state, &states[cursor], "at {}", cursor);
        }
    }
}

/// A new edit after an undo ends the redo; undos and redos of the writer's entries of another actor are not the
/// person's to step.
#[test]
fn an_edit_after_an_undo_ends_redo() {
    let mut m = begun();
    assert_eq!(m.undo_next(ACTOR.id), None, "the writer's begins and closes are no edits, nor the person's");
    apply(&mut m, ACTOR, CallOwned::PutItem(marker(1, 1)));
    apply(&mut m, ACTOR, CallOwned::PutItem(marker(2, 2)));
    step(&mut m, ACTOR, false);
    assert!(m.redo_next(ACTOR.id).is_some());
    apply(&mut m, OTHER, CallOwned::PutItem(marker(3, 3)));
    assert!(m.redo_next(ACTOR.id).is_some(), "another actor's edit leaves this one's redo");
    apply(&mut m, ACTOR, CallOwned::PutItem(marker(4, 4)));
    assert_eq!(m.redo_next(ACTOR.id), None, "an own edit ends it");
    let undone: Vec<EntryRef> = (0..2).map(|_| step(&mut m, ACTOR, false)).collect();
    assert_eq!(
        m.state.items.keys().copied().collect::<Vec<_>>(),
        vec![marker(3, 3).id],
        "both own markers undone, the other's kept"
    );
    assert_eq!(undone.len(), 2);
    assert_eq!(m.undo_next(ACTOR.id), None);
}

/// An undo that would change back what another actor changed since is refused until that change is undone; the
/// version of the item follows.
#[test]
fn an_undo_under_a_later_change_is_refused() {
    let mut m = begun();
    let made = apply(&mut m, ACTOR, CallOwned::PutItem(marker(7, 1)));
    assert_eq!(m.item_version(marker(7, 1).id), Some(made));
    let moved = apply(&mut m, OTHER, CallOwned::PutItem(marker(7, 5)));
    assert_eq!(m.item_version(marker(7, 1).id), Some(moved));
    let undo = CallOwned::Undo(Undo { of: made });
    assert_eq!(m.apply(Tick(0), ACTOR, &undo), Err(Refusal::ChangedSince { of: made, by: moved }));
    assert_eq!(
        m.apply(Tick(0), ACTOR, &CallOwned::Undo(Undo { of: moved })),
        Err(Refusal::OtherActor { of: moved }),
        "another actor's entry is reverted, not undone"
    );
    let revert = apply(&mut m, ACTOR, CallOwned::Revert(Revert { of: moved }));
    assert_eq!(m.state.items.get(&marker(7, 1).id), Some(&marker(7, 1)), "back where this actor put it");
    assert_eq!(m.item_version(marker(7, 1).id), Some(made));
    assert_eq!(m.undo_next(ACTOR.id), Some(CallOwned::Undo(Undo { of: revert })), "a revert is an edit");
    step(&mut m, ACTOR, false);
    assert_eq!(m.state.items.get(&marker(7, 1).id), Some(&marker(7, 5)), "the revert undone: the move is back");
    assert_eq!(m.item_version(marker(7, 1).id), Some(moved));
    step(&mut m, ACTOR, true);
    assert_eq!(m.state.items.get(&marker(7, 1).id), Some(&marker(7, 1)), "redone");
    apply(&mut m, ACTOR, undo);
    assert!(m.state.items.is_empty(), "the move taken back: the make undoes");
}

/// A redo is refused where an entry made after the undone one changed the same thing since the undo.
#[test]
fn a_redo_under_a_later_change_is_refused() {
    let mut m = begun();
    let made = apply(&mut m, ACTOR, CallOwned::PutItem(marker(7, 1)));
    let undo = apply(&mut m, ACTOR, CallOwned::Undo(Undo { of: made }));
    let again = apply(&mut m, OTHER, CallOwned::PutItem(marker(7, 9)));
    let redo = CallOwned::Redo(Redo { of: undo });
    assert_eq!(m.apply(Tick(0), ACTOR, &redo), Err(Refusal::ChangedSince { of: undo, by: again }));
    assert_eq!(
        m.apply(Tick(0), ACTOR, &CallOwned::Redo(Redo { of: made })),
        Err(Refusal::NotUndoable { of: made }),
        "a redo names an undo"
    );
}

/// A pin is a layer above every put of its track, the newest pin on top; a pinned run is not deleted, a hidden one
/// not pinned.
#[test]
fn pins_are_layers_above_the_puts() {
    let mut m = begun();
    let fact = |e: EntryRef| match e {
        EntryRef::Fact(f) => f,
        EntryRef::Project(_) => panic!("a put is on a facts track"),
    };
    let p = apply(&mut m, ACTOR, put(1));
    let part = Some(ClockSpan { clock: ClockKey(1), span: span(2, 4) });
    let over = CallOwned::Put(PutOwned {
        run: run(2),
        tracks: vec![T],
        range: part,
        over: vec![fact(p)],
        from: None,
        withheld: false,
    });
    let p2 = apply(&mut m, ACTOR, over);
    let range = Some(ClockSpan { clock: ClockKey(1), span: span(0, 9) });
    let pin = apply(&mut m, ACTOR, CallOwned::Pin(Pin { track: T, run: run(3), range }));
    let shows: Vec<(RunId, Shows)> = m.layers(T).iter().map(|l| (l.run, l.by)).collect();
    assert_eq!(
        shows,
        vec![
            (run(1), Shows::Put(fact(p))),
            (run(2), Shows::Put(fact(p2))),
            (run(3), Shows::Pin(pin))
        ]
    );
    assert_eq!(m.layers(T).last().map(|l| l.range), Some(range));
    assert_eq!(m.put_tops(T), vec![fact(p2)], "a new put goes over the puts, below the pin");
    assert_eq!(
        m.apply(Tick(0), ACTOR, &CallOwned::DeleteRun(RunOnly { run: run(3) })),
        Err(Refusal::Shown { run: run(3) })
    );
    step(&mut m, ACTOR, false);
    assert_eq!(m.layers(T).len(), 2, "the pin undone");
    apply(&mut m, ACTOR, CallOwned::DeleteRun(RunOnly { run: run(3) }));
    let pin_hidden = CallOwned::Pin(Pin { track: T, run: run(3), range: None });
    assert_eq!(m.apply(Tick(0), ACTOR, &pin_hidden), Err(Refusal::Hidden { run: run(3) }));
    let no_track = CallOwned::Pin(Pin { track: TrackId(99), run: run(1), range: None });
    assert_eq!(
        m.apply(Tick(0), ACTOR, &no_track),
        Err(Refusal::Missing(Missing::Track { run: run(1), track: TrackId(99) }))
    );
}

/// Manual segments of two clocks don't overlap, and replace an estimated map where they lie.
#[test]
fn manual_segments_override_a_map() {
    let mut m = begun();
    let (from, to) = (ClockKey(1), ClockKey(2));
    let seg = |a0: i64, a1: i64, b0: i64| MapSegment::new(Tick(a0), Some(Tick(a1)), Tick(b0), Ratio64::ONE, 0).expect("not empty");
    apply(
        &mut m,
        ACTOR,
        CallOwned::PutMapSegment(PutMapSegment {
            from,
            to,
            segment: seg(10, 20, 115),
            one_way: false,
            from_run: None,
            to_run: None,
        }),
    );
    let overlapping = CallOwned::PutMapSegment(PutMapSegment {
        from,
        to,
        segment: seg(15, 30, 200),
        one_way: false,
        from_run: None,
        to_run: None,
    });
    assert_eq!(m.apply(Tick(0), ACTOR, &overlapping), Err(Refusal::MapOverlap { a0: Tick(10) }));
    let other_clocks = CallOwned::PutMapSegment(PutMapSegment {
        from: ClockKey(3),
        to,
        segment: seg(15, 30, 200),
        one_way: false,
        from_run: None,
        to_run: None,
    });
    apply(&mut m, ACTOR, other_clocks);
    let replaced = CallOwned::PutMapSegment(PutMapSegment {
        from,
        to,
        segment: seg(10, 20, 125),
        one_way: false,
        from_run: None,
        to_run: None,
    });
    apply(&mut m, ACTOR, replaced);
    assert_eq!(m.state.manual_segments(from, to), vec![seg(10, 20, 125)], "the same start replaces");
    let two =
        |a0: i64, a1: Option<i64>, b0: i64| MapSegment::new(Tick(a0), a1.map(Tick), Tick(b0), Ratio64::new(2, 1).expect("positive"), 0);
    let estimated = ClockMap::new(from, to, vec![two(0, None, 100).expect("not empty")]).expect("one segment");
    let map = m.state.with_manual(&estimated).expect("increasing");
    let want = [two(0, Some(10), 100), Some(seg(10, 20, 125)), two(20, None, 140)].map(|s| s.expect("not empty"));
    assert_eq!(map.segments(), want);
}

/// A one-way manual segment makes the pair's map one-way, and its undo brings back the two-way segment it replaced.
#[test]
fn a_one_way_manual_segment_keeps_its_kind_through_undo() {
    let mut m = begun();
    let (from, to) = (ClockKey(1), ClockKey(2));
    let seg = |a0: i64, a1: i64, b0: i64| MapSegment::new(Tick(a0), Some(Tick(a1)), Tick(b0), Ratio64::ONE, 0).expect("not empty");
    apply(
        &mut m,
        ACTOR,
        CallOwned::PutMapSegment(PutMapSegment {
            from,
            to,
            segment: seg(0, 10, 100),
            one_way: false,
            from_run: None,
            to_run: None,
        }),
    );
    assert!(!m.state.manual_one_way(from, to));
    let replay = CallOwned::PutMapSegment(PutMapSegment {
        from,
        to,
        segment: seg(0, 10, 100),
        one_way: true,
        from_run: None,
        to_run: None,
    });
    let done = apply(&mut m, ACTOR, replay);
    // a second segment onto the same target range: only a one-way map takes it
    let second = apply(
        &mut m,
        ACTOR,
        CallOwned::PutMapSegment(PutMapSegment {
            from,
            to,
            segment: seg(10, 20, 100),
            one_way: true,
            from_run: None,
            to_run: None,
        }),
    );
    let map = m.state.manual_map(from, to).expect("manual segments").expect("one-way");
    assert!(map.is_one_way());
    assert_eq!(m.state.manual_pairs().collect::<Vec<_>>(), vec![(from.into(), to.into())]);
    let estimated = ClockMap::offset(from, to, Tick(-100), Tick(0));
    assert!(m.state.with_manual(&estimated).expect("one-way takes any order").is_one_way());
    apply(&mut m, ACTOR, CallOwned::Undo(Undo { of: second }));
    apply(&mut m, ACTOR, CallOwned::Undo(Undo { of: done }));
    assert!(!m.state.manual_one_way(from, to), "the undo puts back the two-way segment");
}

/// User items sit on any track, or on time alone.
#[test]
fn items_on_a_track() {
    let mut m = begun();
    let on = |track: Option<TrackId>, n: u64| {
        let mut item = marker(n, 0);
        item.anchors[0].on = track.map_or(OnOwned::Time, OnOwned::Track);
        item
    };
    for (n, track) in [(1, Some(T)), (2, Some(TrackId(6))), (3, None), (4, Some(T))] {
        apply(&mut m, ACTOR, CallOwned::PutItem(on(track, n)));
    }
    let ids = |track| m.state.items_on(track).map(|i| i.id).collect::<Vec<_>>();
    assert_eq!(ids(Some(T)), vec![on(None, 1).id, on(None, 4).id]);
    assert_eq!(ids(None), vec![on(None, 3).id]);
}

/// The entry that took an item away is its delete, or the undo of the put that made it, past moves undone before;
/// a revert of it brings the item back, and its actor is the one a conflict names.
#[test]
fn an_item_gone_names_the_entry_that_took_it_and_a_revert_brings_it_back() {
    let mut m = begun();
    apply(&mut m, ACTOR, CallOwned::PutItem(marker(100, 4)));
    let id = marker(100, 4).id;
    assert_eq!(m.item_gone_by(id), None, "there");
    let deleted = apply(&mut m, OTHER, CallOwned::DeleteItem(DeleteItem { id }));
    assert_eq!(m.item_gone_by(id), Some(deleted), "the delete");
    assert_eq!(m.actor_of(deleted), Some(OTHER.id));
    apply(&mut m, ACTOR, CallOwned::Revert(Revert { of: deleted }));
    assert_eq!(m.item_gone_by(id), None, "reverted");
    assert_eq!(m.state.items.get(&id), Some(&marker(100, 4)));

    let moved = apply(&mut m, ACTOR, CallOwned::PutItem(marker(100, 9)));
    let undo_move = apply(&mut m, ACTOR, CallOwned::Undo(Undo { of: moved }));
    let deleted_again = step(&mut m, ACTOR, false);
    assert_ne!(deleted_again, undo_move);
    assert!(!m.state.items.contains_key(&id), "the revert undone takes the item away");
    assert_eq!(m.item_gone_by(id), Some(deleted_again), "the newest undo, not the one of the move");
    apply(&mut m, OTHER, CallOwned::Revert(Revert { of: deleted_again }));
    assert_eq!(m.state.items.get(&id), Some(&marker(100, 4)), "back");
}
