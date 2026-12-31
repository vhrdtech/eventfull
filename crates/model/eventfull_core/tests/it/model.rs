//! The model of a project's calls: after any calls in any order, a call accepted and then its inverse, or an undo of
//! it, gives the state before.

use std::collections::BTreeSet;

use eventfull_core::*;
use proptest::prelude::*;

use crate::entries::{ACTOR, PROJECT, every_call};
use crate::round_trip::{item_at, run, segment, span};

const TICKS: core::ops::Range<i64> = -2..14;
const ORDINALS: [u64; 6] = [0, 3, 9, 20, 41, 90];

/// What a state's puts show: each track of each put with the put's run, range and the puts it goes over, whichever
/// entry holds it. A put again after a withdrawal is a new entry showing the same.
fn shown(s: &ProjectState) -> BTreeSet<(RunId, TrackId, String)> {
    let mut out = BTreeSet::new();
    let puts = s.puts.iter().map(|p| (p, "shown"));
    for ((at, put), hold) in puts.chain(s.withheld.iter().map(|p| (p, "withheld"))) {
        for t in &put.tracks {
            out.insert((at.run, *t, format!("{hold} {:?} over {:?}", put.range, put.over)));
        }
    }
    out
}

/// `r` with what is in force of its keep rules only: an undo leaves the rules data may be under, and stretches let go.
fn with_keep_in_force(r: &RunState) -> RunState {
    let mut r = r.clone();
    for rules in r.keep.rules.values_mut() {
        rules.drain(..rules.len().saturating_sub(1));
        for rule in rules {
            (rule.by, rule.actor, rule.wall, rule.next) = (FactRef { run: run(1), ordinal: 0 }, ActorId(0), Tick(0), None);
        }
    }
    r.keep.kept.retain(|_, k| k.held);
    r
}

/// What two states must agree on: every field, puts by what they show, cuts by what they remove of each probed
/// item.
pub(crate) fn assert_same(before: &ProjectState, after: &ProjectState, what: &str) {
    let rest = |s: &ProjectState| ProjectState {
        cuts: Default::default(),
        puts: Default::default(),
        withheld: Default::default(),
        runs: s.runs.iter().map(|(run, r)| (*run, with_keep_in_force(r))).collect(),
        ..s.clone()
    };
    assert_eq!(rest(after), rest(before), "{what}");
    assert_eq!(shown(after), shown(before), "{what}");
    for r in 1..=3 {
        for t in 5..=7 {
            for tick in TICKS {
                for o in ORDINALS {
                    let probe = |s: &ProjectState| s.removed(run(r), TrackId(t), Tick(tick), o).is_some();
                    assert_eq!(probe(after), probe(before), "{what}: run {r} track {t} tick {tick} item {o}");
                }
            }
        }
    }
}

pub(crate) fn reach(a: i8, b: i8) -> Reach {
    let start = i64::from(a.rem_euclid(12));
    Reach {
        start: Tick(start),
        end: (b % 3 != 0).then(|| Tick(start + i64::from(b.rem_euclid(6)))),
    }
}

fn frontier(b: i8) -> Option<Frontier> {
    (b % 4 != 0).then(|| Frontier { next: u64::from(b.unsigned_abs() % 50), backfill: None })
}

/// A call over a small universe of runs, tracks, items, files and entries, so that calls meet each other.
pub(crate) fn call_of((kind, a, b, c, x, y): (u8, u8, u8, u8, i8, i8)) -> CallOwned {
    let r = run(a % 3 + 1);
    let track = TrackId(u64::from(b % 3) + 5);
    let tracks = (0..=c % 3).map(|i| TrackId(u64::from((b % 3 + i) % 3) + 5)).collect::<Vec<_>>();
    let fact = FactRef { run: r, ordinal: u64::from(c % 8) };
    let entry = if x % 2 == 0 {
        EntryRef::Fact(fact)
    } else {
        EntryRef::Project(ProjectRef { project: PROJECT, ordinal: u64::from(c % 8) })
    };
    let file = FileId([b % 2; 32]);
    let item_id = EntryRef::Project(ProjectRef { project: PROJECT, ordinal: u64::from(b % 2) });
    let stretch = Stretch { track, reach: reach(x, y), frontier: frontier(y) };
    match kind % 26 {
        0 => CallOwned::Began(TracksOwned { run: r, tracks }),
        1 => CallOwned::TracksAdded(TracksOwned { run: r, tracks }),
        2 | 3 => CallOwned::Put(PutOwned {
            run: r,
            tracks,
            range: (x % 2 == 0).then(|| ClockSpan { clock: ClockKey(1), span: span(0, i64::from(y.unsigned_abs())) }),
            over: if c % 2 == 0 {
                Vec::new()
            } else {
                vec![FactRef { run: run(b % 3 + 1), ordinal: u64::from(c % 5) }]
            },
            from: None,
            withheld: x % 3 == 0,
        }),
        4 => CallOwned::Withdraw(WithdrawOwned { put: fact, tracks: vec![track] }),
        5 => CallOwned::Cut(CutOwned { run: r, stretches: vec![stretch], why: None }),
        6 => CallOwned::Keep(KeepOwned { of: fact, stretches: vec![stretch] }),
        7 => CallOwned::Abort(AbortOwned { run: r, reason: "stop".into() }),
        8 => CallOwned::Closed(RunOnly { run: r }),
        9 => CallOwned::DeleteRun(RunOnly { run: r }),
        10 => CallOwned::RestoreRun(RunOnly { run: r }),
        11 => CallOwned::Attach(AttachOwned { path: format!("f{c}.wwt"), file, run: r, tracks, extent: None }),
        12 => CallOwned::Relink(RelinkOwned { file, path: format!("g{c}.wwt") }),
        13 => CallOwned::Detach(Detach { file }),
        14 => CallOwned::PutItem(UserItemOwned { id: item_id, ..item_at(Place::At(Tick(x.into()))) }),
        15 => CallOwned::DeleteItem(DeleteItem { id: item_id }),
        16 => CallOwned::PutMapSegment(PutMapSegment {
            from: ClockKey(u64::from(b % 2)),
            to: ClockKey(9),
            segment: segment(),
            one_way: b & 4 != 0,
            from_run: None,
            to_run: None,
        }),
        17 => CallOwned::DropMapSegment(DropMapSegment {
            from: ClockKey(u64::from(b % 2)),
            to: ClockKey(9),
            a0: segment().a0(),
            from_run: None,
            to_run: None,
        }),
        18 => CallOwned::Pin(Pin {
            track,
            run: r,
            range: (x % 2 == 0).then(|| ClockSpan { clock: ClockKey(1), span: span(0, i64::from(c)) }),
        }),
        19 => CallOwned::Unpin(Unpin { track, run: r }),
        20 => CallOwned::SetMirror(SetMirrorOwned {
            path: format!("m{}", b % 2),
            tracks: (c % 2 == 0).then_some(tracks),
        }),
        // a put, then a delete that may meet nothing: an edit of several items taken back whole when refused
        21 => {
            let other = EntryRef::Project(ProjectRef { project: PROJECT, ordinal: (u64::from(b) + 1) % 2 });
            CallOwned::EditItems(EditItemsOwned {
                edits: vec![
                    ItemEditOwned::Put(UserItemOwned { id: other, ..item_at(Place::At(Tick(y.into()))) }),
                    ItemEditOwned::Delete(DeleteItem { id: item_id }),
                ],
            })
        }
        22 => {
            let path = |n: u8| {
                let name = match n % 4 {
                    0 => "files/a",
                    1 => "data/a",
                    2 => "scripts/a",
                    _ => "settings/a",
                };
                name.to_owned()
            };
            let put =
                |path, moved_from| PathEditOwned::Put(PutPathOwned { path, value: crate::paths::typed_value(c, vec![r]), moved_from });
            let edits = match x.rem_euclid(3) {
                0 => vec![put(path(b), None)],
                1 => vec![PathEditOwned::Remove(RemovePathOwned { path: path(b) })],
                _ => vec![
                    put(path(b.wrapping_add(1)), Some(path(b))),
                    PathEditOwned::Remove(RemovePathOwned { path: path(b) }),
                ],
            };
            CallOwned::EditPaths(EditPathsOwned { edits })
        }
        // puts with an item and a path, one of them often refused: taken back whole then
        23 | 24 => {
            let other = FactRef { run: run(b % 3 + 1), ordinal: u64::from(b % 8) };
            let (show, hide) = match y.rem_euclid(3) {
                0 => (vec![fact], Vec::new()),
                1 => (Vec::new(), vec![fact]),
                _ => (vec![fact], vec![other]),
            };
            let items = match x.rem_euclid(4) {
                0 => vec![ItemEditOwned::Put(UserItemOwned {
                    id: item_id,
                    ..item_at(Place::At(Tick(y.into())))
                })],
                1 => vec![ItemEditOwned::Delete(DeleteItem { id: item_id })],
                _ => Vec::new(),
            };
            let paths = match c % 5 {
                0 => vec![crate::paths::put("data/a", b)],
                1 => vec![crate::paths::remove("data/a")],
                _ => Vec::new(),
            };
            CallOwned::ShowPuts(ShowPutsOwned { show, hide, items, paths })
        }
        _ => match y % 8 {
            0 => CallOwned::Undo(Undo { of: entry }),
            1 => CallOwned::Redo(Redo { of: entry }),
            2 => CallOwned::Compact(CompactOwned { runs: vec![r], clocks: vec![], forgets: vec![] }),
            3 => CallOwned::PruneTrack(PruneTrack { run: r, track, head: head(c) }),
            4 => {
                let start = i64::from(x.rem_euclid(12));
                CallOwned::Gap(Gap { run: r, track, span: span(start, start + i64::from(c % 4)) })
            }
            5 => {
                let start = i64::from(x.rem_euclid(12));
                CallOwned::Evicted(EvictedOwned {
                    run: r,
                    tracks: vec![EvictedTrack { track, span: span(start, start + i64::from(c % 4)) }],
                    bytes_max: exact_units::Bytes::new(u64::from(b % 2) + 1),
                })
            }
            6 => CallOwned::GapFrom(GapFrom { run: r, track, from: Tick(i64::from(x.rem_euclid(12))) }),
            _ => CallOwned::EndMirror(EndMirrorOwned { path: format!("m{}", b % 2) }),
        },
    }
}

/// A head of a pruned track, told apart by `n`.
fn head(n: u8) -> HeadRef {
    HeadRef { value: u64::from(n), len: 100, hash: [n; 32] }
}

/// `model` with runs 1 to 3 begun on tracks 5 to 7; runs 1 and 2 closed, run 3 still written.
pub(crate) fn begun() -> ProjectModel {
    let mut model = ProjectModel::new(PROJECT);
    for r in 1..=3 {
        let call = CallOwned::Began(TracksOwned { run: run(r), tracks: vec![TrackId(5), TrackId(6), TrackId(7)] });
        model.apply(Tick(0), ACTOR, &call).expect("a run begins once");
    }
    for r in 1..=2 {
        model.apply(Tick(0), ACTOR, &CallOwned::Closed(RunOnly { run: run(r) })).expect("a run closes");
    }
    model
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// After any calls, each next call accepted is undone exactly by its inverse and by an undo.
    #[test]
    fn a_call_then_its_inverse_gives_the_state_before(
        calls in prop::collection::vec(any::<(u8, u8, u8, u8, i8, i8)>(), 1..60),
    ) {
        let mut model = begun();
        for raw in calls {
            let call = call_of(raw);
            let before = model.clone();
            let Ok((at, inverse)) = model.apply(Tick(0), ACTOR, &call) else {
                continue;
            };
            if inverse.is_empty() {
                continue;
            }
            let mut by_inverse = model.clone();
            for c in &inverse {
                by_inverse.apply(Tick(0), ACTOR, c).unwrap_or_else(|r| panic!("{call:?}: its inverse {c:?} refused: {r:?}"));
            }
            assert_same(&before.state, &by_inverse.state, &format!("{call:?} then {inverse:?}"));
            let mut by_undo = model.clone();
            let undo = CallOwned::Undo(Undo { of: at });
            let (undo_at, _) = by_undo.apply(Tick(0), ACTOR, &undo).unwrap_or_else(|r| panic!("undo of {call:?} refused: {r:?}"));
            assert_same(&before.state, &by_undo.state, &format!("{call:?} undone"));
            prop_assert_eq!(by_undo.apply(Tick(0), ACTOR, &undo), Err(Refusal::NotUndoable { of: at }), "undone once");
            by_undo.apply(Tick(0), ACTOR, &CallOwned::Redo(Redo { of: undo_at })).unwrap_or_else(|r| panic!("redo of {call:?} refused: {r:?}"));
            assert_same(&model.state, &by_undo.state, &format!("{call:?} undone and redone"));
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// After any calls, a call refused leaves the model as it was: `apply` changes it only when it accepts.
    #[test]
    fn a_refused_call_changes_nothing(
        calls in prop::collection::vec(any::<(u8, u8, u8, u8, i8, i8)>(), 1..80),
    ) {
        let mut model = begun();
        for raw in calls {
            let call = call_of(raw);
            let before = format!("{model:?}");
            if model.apply(Tick(0), ACTOR, &call).is_err() {
                prop_assert_eq!(format!("{model:?}"), before, "{:?} refused", call);
            }
        }
    }
}

/// Every kind of call meets the model without a panic: on an empty project every call about a run but a begin is
/// refused; on one with runs, a run begins only once.
#[test]
fn every_call_meets_the_model() {
    for call in every_call() {
        let empty = ProjectModel::new(PROJECT).apply(Tick(0), ACTOR, &call);
        if call.run().is_some() && !matches!(call, CallOwned::Began(_)) {
            assert!(matches!(empty, Err(Refusal::Missing(_))), "{call:?}: {empty:?}");
        }
        let with_runs = begun().apply(Tick(0), ACTOR, &call);
        if let CallOwned::Began(t) = &call {
            assert_eq!(with_runs.map(|_| ()), Err(Refusal::BeganAlready { run: t.run }));
        }
    }
}

/// A put shows a run until withdrawn; a run is deleted only once no put of it shows, and restored until a compact.
#[test]
fn delete_waits_for_withdrawal_and_compact_ends_restore() {
    let mut m = begun();
    let r = run(1);
    let put = CallOwned::Put(PutOwned {
        run: r,
        tracks: vec![TrackId(5)],
        range: None,
        over: Vec::new(),
        from: None,
        withheld: false,
    });
    let (EntryRef::Fact(at), _) = m.apply(Tick(0), ACTOR, &put).expect("put") else {
        panic!("on the facts track")
    };
    assert_eq!(m.apply(Tick(0), ACTOR, &CallOwned::DeleteRun(RunOnly { run: r })), Err(Refusal::Shown { run: r }));
    m.apply(Tick(0), ACTOR, &CallOwned::Withdraw(WithdrawOwned { put: at, tracks: vec![TrackId(5)] }))
        .expect("withdraw");
    m.apply(Tick(0), ACTOR, &CallOwned::DeleteRun(RunOnly { run: r })).expect("delete");
    let put_hidden = m.apply(Tick(0), ACTOR, &put);
    assert_eq!(put_hidden, Err(Refusal::Hidden { run: r }));
    m.apply(Tick(0), ACTOR, &CallOwned::Compact(CompactOwned { runs: vec![r], clocks: vec![], forgets: vec![] }))
        .expect("compact");
    assert_eq!(
        m.apply(Tick(0), ACTOR, &CallOwned::RestoreRun(RunOnly { run: r })),
        Err(Refusal::Removed { run: r })
    );
}

/// A run is deleted only once its session closed: a run being written, begun or reopened, is refused.
#[test]
fn a_run_being_written_is_not_deleted() {
    let mut m = begun();
    let delete = |r| CallOwned::DeleteRun(RunOnly { run: run(r) });
    assert_eq!(m.apply(Tick(0), ACTOR, &delete(3)), Err(Refusal::Open { run: run(3) }));
    m.apply(Tick(0), ACTOR, &CallOwned::Reopened(RunOnly { run: run(1) })).expect("reopened");
    assert_eq!(m.apply(Tick(0), ACTOR, &delete(1)), Err(Refusal::Open { run: run(1) }));
    m.apply(Tick(0), ACTOR, &CallOwned::Closed(RunOnly { run: run(1) })).expect("closed again");
    m.apply(Tick(0), ACTOR, &delete(1)).expect("deleted once closed");
}

/// A run's aborted and recovered marks follow its last close: a session reopened after either and closed cleanly
/// clears them, another abort or recovery sets one again; the abort's reason stays.
#[test]
fn a_run_is_aborted_or_recovered_by_its_last_close() {
    let mut m = begun();
    let r = RunOnly { run: run(3) };
    let mut call = |c: CallOwned| {
        m.apply(Tick(0), ACTOR, &c).expect("applied");
        let s = m.state.runs.get(&run(3)).expect("run 3");
        (s.aborted, s.recovered, s.ended_aborted(), s.abort.clone())
    };
    let why = || Some("cable".to_owned());
    assert_eq!(call(CallOwned::Recovered(r)), (false, true, true, None), "recovered");
    assert_eq!(call(CallOwned::Closed(r)), (false, true, true, None), "closed by the recovery");
    assert_eq!(call(CallOwned::Reopened(r)), (false, false, false, None), "a new session");
    assert_eq!(call(CallOwned::Closed(r)), (false, false, false, None), "closed cleanly");
    call(CallOwned::Reopened(r));
    let abort = CallOwned::Abort(AbortOwned { run: run(3), reason: "cable".to_owned() });
    assert_eq!(call(abort), (true, false, true, why()), "aborted");
    assert_eq!(call(CallOwned::Closed(r)), (true, false, true, why()), "closed by the abort");
    assert_eq!(call(CallOwned::Reopened(r)), (false, false, false, why()), "a new session");
    assert_eq!(call(CallOwned::Closed(r)), (false, false, false, why()), "closed cleanly, the reason kept");
    call(CallOwned::Reopened(r));
    assert_eq!(call(CallOwned::Recovered(r)), (false, true, true, why()), "recovered again");
    assert_eq!(call(CallOwned::Closed(r)), (false, true, true, why()), "closed by the second recovery");
}

/// A track is pruned once, of a closed run only, and nothing undoes it; a run with a pruned track is not reopened.
#[test]
fn a_track_is_pruned_once_of_a_closed_run() {
    let mut m = begun();
    let prune = |r, t| CallOwned::PruneTrack(PruneTrack { run: run(r), track: TrackId(t), head: head(1) });
    assert_eq!(m.apply(Tick(0), ACTOR, &prune(3, 5)), Err(Refusal::Open { run: run(3) }));
    assert_eq!(
        m.apply(Tick(0), ACTOR, &prune(1, 9)),
        Err(Refusal::Missing(Missing::Track { run: run(1), track: TrackId(9) }))
    );
    let (at, inverse) = m.apply(Tick(0), ACTOR, &prune(1, 5)).expect("pruned");
    assert!(inverse.is_empty(), "nothing undoes a prune");
    assert_eq!(m.apply(Tick(0), ACTOR, &CallOwned::Undo(Undo { of: at })), Err(Refusal::NotUndoable { of: at }));
    assert_eq!(m.state.runs.get(&run(1)).map(|r| r.pruned.clone()), Some([(TrackId(5), head(1))].into()));
    assert_eq!(m.apply(Tick(0), ACTOR, &prune(1, 5)), Err(Refusal::Pruned { run: run(1), track: TrackId(5) }));
    m.apply(Tick(0), ACTOR, &prune(1, 6)).expect("another track");
    assert_eq!(
        m.apply(Tick(0), ACTOR, &CallOwned::Reopened(RunOnly { run: run(1) })),
        Err(Refusal::Pruned { run: run(1), track: TrackId(5) })
    );
    m.apply(Tick(0), ACTOR, &CallOwned::Reopened(RunOnly { run: run(2) }))
        .expect("a run without a pruned track reopens");
}

/// Gaps of a track join where they touch or overlap and stay in order; an instant adds nothing, nothing undoes one,
/// and a track the run lacks is refused.
#[test]
fn gaps_join_in_order() {
    let mut m = begun();
    let gap = |t, a, b| CallOwned::Gap(Gap { run: run(3), track: TrackId(t), span: span(a, b) });
    for (a, b) in [(30, 40), (10, 20), (20, 25), (35, 50), (60, 60), (70, 80)] {
        let (at, inverse) = m.apply(Tick(0), ACTOR, &gap(5, a, b)).expect("a gap");
        assert!(inverse.is_empty(), "nothing undoes a gap");
        assert_eq!(m.apply(Tick(0), ACTOR, &CallOwned::Undo(Undo { of: at })), Err(Refusal::NotUndoable { of: at }));
    }
    m.apply(Tick(0), ACTOR, &gap(6, 0, 5)).expect("a gap of a closed run's track");
    let gaps = m.state.runs.get(&run(3)).map(|r| r.gaps.clone()).expect("run 3");
    assert_eq!(gaps.get(&TrackId(5)), Some(&vec![span(10, 25), span(30, 50), span(70, 80)]));
    assert_eq!(gaps.get(&TrackId(6)), Some(&vec![span(0, 5)]));
    assert_eq!(
        m.apply(Tick(0), ACTOR, &gap(9, 0, 5)),
        Err(Refusal::Missing(Missing::Track { run: run(3), track: TrackId(9) }))
    );
}

/// A track's open gap lasts from the earliest start said until a gap from there closes it, an instant one leaving
/// none; a gap elsewhere leaves it open, nothing undoes it, and a track the run lacks is refused.
#[test]
fn an_open_gap_lasts_until_the_gap_from_its_start() {
    let mut m = begun();
    let from = |t, at| CallOwned::GapFrom(GapFrom { run: run(3), track: TrackId(t), from: Tick(at) });
    let gap = |a, b| CallOwned::Gap(Gap { run: run(3), track: TrackId(5), span: span(a, b) });
    let of = |m: &ProjectModel| {
        let r = m.state.runs.get(&run(3)).expect("run 3");
        (r.open_gaps.get(&TrackId(5)).copied(), r.gaps.get(&TrackId(5)).cloned().unwrap_or_default())
    };
    let (at, inverse) = m.apply(Tick(0), ACTOR, &from(5, 12)).expect("an open gap");
    assert!(inverse.is_empty(), "nothing undoes an open gap");
    assert_eq!(m.apply(Tick(0), ACTOR, &CallOwned::Undo(Undo { of: at })), Err(Refusal::NotUndoable { of: at }));
    m.apply(Tick(0), ACTOR, &from(5, 10)).expect("said earlier");
    m.apply(Tick(0), ACTOR, &from(5, 15)).expect("said later");
    assert_eq!(of(&m), (Some(Tick(10)), vec![]), "the earliest start");
    m.apply(Tick(0), ACTOR, &gap(2, 4)).expect("a gap before it");
    assert_eq!(of(&m), (Some(Tick(10)), vec![span(2, 4)]), "still open");
    m.apply(Tick(0), ACTOR, &gap(10, 20)).expect("its close");
    assert_eq!(of(&m), (None, vec![span(2, 4), span(10, 20)]), "closed");
    m.apply(Tick(0), ACTOR, &from(5, 30)).expect("another");
    m.apply(Tick(0), ACTOR, &gap(30, 30)).expect("closed where it starts");
    assert_eq!(of(&m), (None, vec![span(2, 4), span(10, 20)]), "no gap left of it");
    assert_eq!(
        m.apply(Tick(0), ACTOR, &from(9, 0)),
        Err(Refusal::Missing(Missing::Track { run: run(3), track: TrackId(9) }))
    );
}

/// Evicted stretches of a track by one bound join where they touch or overlap, keeping their first and last drop; a
/// stretch of another bound takes the ticks it overlaps. An instant adds nothing, nothing undoes one, and a track the
/// run lacks is refused.
#[test]
fn evictions_join_by_bound() {
    let mut m = begun();
    let evicted = |t, a, b, bytes| {
        CallOwned::Evicted(EvictedOwned {
            run: run(3),
            tracks: vec![EvictedTrack { track: TrackId(t), span: span(a, b) }],
            bytes_max: exact_units::Bytes::new(bytes),
        })
    };
    for (wall, (a, b, bytes)) in [(10, 20, 1), (20, 30, 1), (40, 40, 1), (50, 60, 1), (55, 70, 2)].into_iter().enumerate() {
        let (at, inverse) = m
            .apply(Tick(i64::try_from(wall).expect("small")), ACTOR, &evicted(5, a, b, bytes))
            .expect("evicted");
        assert!(inverse.is_empty(), "nothing undoes an eviction");
        assert_eq!(m.apply(Tick(9), ACTOR, &CallOwned::Undo(Undo { of: at })), Err(Refusal::NotUndoable { of: at }));
    }
    let got = m
        .state
        .runs
        .get(&run(3))
        .and_then(|r| r.evicted.get(&TrackId(5)).cloned())
        .expect("track 5 evicted");
    let e = |a, b, bytes, first, last| Eviction {
        span: span(a, b),
        bytes_max: exact_units::Bytes::new(bytes),
        first: Tick(first),
        last: Tick(last),
    };
    assert_eq!(got, vec![e(10, 30, 1, 0, 1), e(50, 55, 1, 3, 3), e(55, 70, 2, 4, 4)]);
    assert_eq!(
        m.apply(Tick(0), ACTOR, &evicted(9, 0, 5, 1)),
        Err(Refusal::Missing(Missing::Track { run: run(3), track: TrackId(9) }))
    );
}

/// A cut removes what was recorded before it in its reach; a keep carves out of it; recorded again is kept.
#[test]
fn a_cut_removes_up_to_its_frontier() {
    let mut m = begun();
    let r = run(2);
    let s = Stretch {
        track: TrackId(6),
        reach: Reach { start: Tick(10), end: Some(Tick(20)) },
        frontier: Some(Frontier { next: 50, backfill: None }),
    };
    let (EntryRef::Fact(cut), _) = m
        .apply(Tick(0), ACTOR, &CallOwned::Cut(CutOwned { run: r, stretches: vec![s], why: None }))
        .expect("cut")
    else {
        panic!("on the facts track")
    };
    assert_eq!(m.state.removed(r, TrackId(6), Tick(15), 49), Some(cut));
    assert_eq!(m.state.removed(r, TrackId(6), Tick(15), 50), None, "recorded again");
    assert_eq!(m.state.removed(r, TrackId(6), Tick(21), 0), None, "past its reach");
    assert_eq!(m.state.removed(r, TrackId(5), Tick(15), 0), None, "another track");
    assert_eq!(m.state.removed_late(r, TrackId(6), Tick(15), 0), None, "no backfill run when cut");
    let s = Stretch { frontier: Some(Frontier { next: 50, backfill: Some(3) }), ..s };
    let (EntryRef::Fact(late), _) = m
        .apply(Tick(0), ACTOR, &CallOwned::Cut(CutOwned { run: r, stretches: vec![s], why: None }))
        .expect("cut")
    else {
        panic!("on the facts track")
    };
    assert_eq!(m.state.removed_late(r, TrackId(6), Tick(15), 2), Some(late), "below the backfill run's count");
    assert_eq!(m.state.removed_late(r, TrackId(6), Tick(15), 3), None, "recorded late again");
    m.apply(
        Tick(0),
        ACTOR,
        &CallOwned::Keep(KeepOwned { of: late, stretches: vec![Stretch { frontier: None, ..s }] }),
    )
    .expect("keep of the whole");
    let keep = Stretch {
        reach: Reach { start: Tick(12), end: Some(Tick(13)) },
        frontier: None,
        ..s
    };
    m.apply(Tick(0), ACTOR, &CallOwned::Keep(KeepOwned { of: cut, stretches: vec![keep] }))
        .expect("keep");
    assert_eq!(m.state.removed(r, TrackId(6), Tick(12), 0), None, "kept");
    assert_eq!(m.state.removed(r, TrackId(6), Tick(14), 0), Some(cut));
}

/// Stretches of tracks 5 to 7, any of them over others of its track.
fn stretches() -> impl Strategy<Value = Vec<Stretch>> {
    let one = any::<(u8, i8, i8)>().prop_map(|(t, x, y)| Stretch {
        track: TrackId(u64::from(t % 3) + 5),
        reach: reach(x, y),
        frontier: frontier(y),
    });
    prop::collection::vec(one, 1..6)
}

proptest! {
    /// Keeps that name a track more than once, on a cut that does too, are undone exactly.
    #[test]
    fn a_keep_of_many_stretches_is_undone(cut in stretches(), keeps in prop::collection::vec(stretches(), 1..4)) {
        let mut m = begun();
        let cut = CallOwned::Cut(CutOwned { run: run(1), stretches: cut, why: None });
        let (EntryRef::Fact(of), _) = m.apply(Tick(0), ACTOR, &cut).expect("cut") else {
            panic!("on the facts track")
        };
        for stretches in keeps {
            let before = m.clone();
            let (at, _) = m.apply(Tick(0), ACTOR, &CallOwned::Keep(KeepOwned { of, stretches })).expect("keep");
            let mut undone = m.clone();
            match undone.apply(Tick(0), ACTOR, &CallOwned::Undo(Undo { of: at })) {
                Ok(_) => assert_same(&before.state, &undone.state, "undone"),
                Err(e) => {
                    assert_eq!(e, Refusal::NotUndoable { of: at });
                    assert_same(&before.state, &m.state, "a keep nothing undoes changed nothing");
                }
            }
        }
    }

    /// An entry that names a track many times evicts what as many entries of one stretch each do.
    #[test]
    fn an_eviction_of_many_stretches_is_those_of_each(
        entries in prop::collection::vec((0u64..3, prop::collection::vec((0i64..60, 0i64..9), 1..8)), 1..6),
    ) {
        let (mut together, mut apart) = (begun(), begun());
        for (wall, (bytes, spans)) in entries.into_iter().enumerate() {
            let tracks: Vec<EvictedTrack> =
                spans.into_iter().map(|(a, len)| EvictedTrack { track: TrackId(5), span: span(a, a + len) }).collect();
            let evicted = |tracks| CallOwned::Evicted(EvictedOwned { run: run(3), tracks, bytes_max: exact_units::Bytes::new(bytes) });
            let wall = Tick(i64::try_from(wall).expect("small"));
            for t in &tracks {
                apart.apply(wall, ACTOR, &evicted(vec![*t])).expect("evicted");
            }
            together.apply(wall, ACTOR, &evicted(tracks)).expect("evicted");
        }
        let of = |m: &ProjectModel| m.state.runs.get(&run(3)).expect("begun").evicted.clone();
        assert_eq!(of(&together), of(&apart));
    }
}

/// A chain of reverts, each of the one before, ends at its limit; each entry of it walks the whole chain.
#[test]
fn a_chain_of_reverts_has_a_limit() {
    let mut m = begun();
    let edit = CallOwned::SetMirror(SetMirrorOwned { path: "m".to_owned(), tracks: None });
    let (mut of, _) = m.apply(Tick(0), ACTOR, &edit).expect("applied");
    for _ in 0..UNDO_DEPTH_MAX {
        (of, _) = m.apply(Tick(0), ACTOR, &CallOwned::Revert(Revert { of })).expect("within the limit");
    }
    let before = m.state.clone();
    assert_eq!(m.apply(Tick(0), ACTOR, &CallOwned::Revert(Revert { of })), Err(Refusal::NotUndoable { of }));
    assert_eq!(m.state, before);
}

/// A person who undoes and redoes one edit in turns never comes to the limit of a chain: each undo names the edit again.
#[test]
fn undo_and_redo_in_turns_have_no_limit() {
    let mut m = begun();
    let edit = CallOwned::SetMirror(SetMirrorOwned { path: "m".to_owned(), tracks: None });
    m.apply(Tick(0), ACTOR, &edit).expect("applied");
    let made = m.state.clone();
    for _ in 0..UNDO_DEPTH_MAX {
        let undo = m.undo_next(ACTOR.id).expect("the edit is in force");
        m.apply(Tick(0), ACTOR, &undo).expect("undone");
        let redo = m.redo_next(ACTOR.id).expect("the undo is in force");
        m.apply(Tick(0), ACTOR, &redo).expect("redone");
    }
    assert_eq!(m.state, made);
}
