//! The layers of a track from puts and withdrawals: in any interleaving they match a stack per track, a put that
//! names no other is concurrent with the rest, and an undone withdrawal puts the put back where it was.

use std::collections::{BTreeMap, BTreeSet};

use eventfull_core::*;
use proptest::prelude::*;

use crate::entries::{ACTOR, PROJECT};
use crate::round_trip::{run, span};

const TRACKS: [TrackId; 3] = [TrackId(5), TrackId(6), TrackId(7)];

/// Runs 1 to 3 begun on tracks 5 to 7.
fn begun() -> ProjectModel {
    let mut model = ProjectModel::new(PROJECT);
    for r in 1..=3 {
        let call = CallOwned::Began(TracksOwned { run: run(r), tracks: TRACKS.to_vec() });
        model.apply(Tick(0), ACTOR, &call).expect("a run begins once");
    }
    model
}

fn put(model: &mut ProjectModel, wall: i64, r: u8, tracks: &[TrackId], range: Option<ClockSpan>, over: Vec<FactRef>) -> FactRef {
    let call = CallOwned::Put(PutOwned {
        run: run(r),
        tracks: tracks.to_vec(),
        range,
        over,
        from: None,
        withheld: false,
    });
    match model.apply(Tick(wall), ACTOR, &call) {
        Ok((EntryRef::Fact(at), _)) => at,
        other => panic!("{call:?}: {other:?}"),
    }
}

fn ranged(a: i64) -> ClockSpan {
    ClockSpan { clock: ClockKey(1), span: span(a, a + 3) }
}

/// The naive model: a stack of puts per track, newest last.
#[derive(Default)]
struct Stacks(BTreeMap<TrackId, Vec<(FactRef, Option<ClockSpan>)>>);

impl Stacks {
    /// The tops of `tracks`, each once: what a writer names as a put's `over`.
    fn tops(&self, tracks: &[TrackId]) -> Vec<FactRef> {
        let mut tops: Vec<FactRef> = tracks.iter().filter_map(|t| self.0.get(t)?.last().map(|(p, _)| *p)).collect();
        tops.sort();
        tops.dedup();
        tops
    }

    /// The layers of `track`, oldest first: down from the top to the newest unranged put.
    fn layers(&self, track: TrackId) -> Vec<(FactRef, Option<ClockSpan>)> {
        let stack = self.0.get(&track).map(Vec::as_slice).unwrap_or_default();
        let from = stack.iter().rposition(|(_, r)| r.is_none()).unwrap_or(0);
        stack.iter().skip(from).copied().collect()
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Puts that name the tops of their tracks and withdrawals of any of their tracks, in any interleaving: every
    /// track's layers are its stack, and none is concurrent.
    #[test]
    fn layers_from_puts_and_withdrawals_match_a_stack_per_track(
        steps in prop::collection::vec(any::<(bool, u8, u8, u8, bool)>(), 1..80),
    ) {
        let mut model = begun();
        let mut stacks = Stacks::default();
        for (wall, (is_put, a, b, c, unranged)) in steps.into_iter().enumerate() {
            let wall = i64::try_from(wall).expect("few steps");
            if is_put {
                let tracks: Vec<TrackId> = TRACKS.iter().copied().enumerate().filter(|(i, _)| b & (1 << i) != 0).map(|(_, t)| t).collect();
                if tracks.is_empty() {
                    continue;
                }
                let range = if unranged { None } else { Some(ranged(i64::from(c % 9))) };
                let at = put(&mut model, wall, a % 3 + 1, &tracks, range, stacks.tops(&tracks));
                for t in &tracks {
                    stacks.0.entry(*t).or_default().push((at, range));
                }
            } else {
                let shown: Vec<(FactRef, Vec<TrackId>)> =
                    model.state.puts.iter().map(|(at, p)| (*at, p.tracks.iter().copied().collect())).collect();
                if shown.is_empty() {
                    continue;
                }
                let (at, tracks) = shown.get(usize::from(a) % shown.len()).expect("an index below the length");
                let take: Vec<TrackId> = tracks.iter().copied().enumerate().filter(|(i, _)| c & (1 << i) != 0).map(|(_, t)| t).collect();
                let take = if take.is_empty() { tracks.clone() } else { take };
                model
                    .apply(Tick(wall), ACTOR, &CallOwned::Withdraw(WithdrawOwned { put: *at, tracks: take.clone() }))
                    .expect("a shown put's tracks withdraw");
                for t in &take {
                    stacks.0.entry(*t).or_default().retain(|(p, _)| p != at);
                }
            }
            for t in TRACKS {
                let layers = model.layers(t);
                prop_assert!(layers.iter().all(|l| !l.concurrent), "track {t:?}: {layers:?}");
                let got: Vec<(FactRef, Option<ClockSpan>)> = layers.iter().map(|l| (l.put().expect("a put"), l.range)).collect();
                prop_assert_eq!(got, stacks.layers(t), "track {:?}", t);
            }
        }
    }
}

/// Two puts that don't reach each other are concurrent: both are layers, each says so, oldest wall first; an unranged
/// one hides only the puts it reaches.
#[test]
fn puts_that_do_not_name_each_other_are_concurrent() {
    let mut m = begun();
    let t = TRACKS[0];
    let base = put(&mut m, 1, 1, &[t], Some(ranged(0)), Vec::new());
    let late = put(&mut m, 9, 2, &[t], None, vec![base]);
    let early = put(&mut m, 5, 3, &[t], Some(ranged(4)), vec![base]);
    let layers = m.layers(t);
    let order: Vec<(FactRef, bool)> = layers.iter().map(|l| (l.put().expect("a put"), l.concurrent)).collect();
    assert_eq!(
        order,
        vec![(early, true), (late, true)],
        "the unranged put on top hides the base, not the put beside it"
    );
    let over_both = put(&mut m, 10, 1, &[t], Some(ranged(1)), vec![early, late]);
    let order: Vec<(FactRef, bool)> = m.layers(t).iter().map(|l| (l.put().expect("a put"), l.concurrent)).collect();
    assert_eq!(
        order,
        vec![(early, true), (late, true), (over_both, false)],
        "a ranged put over both leaves them concurrent"
    );
    let all = put(&mut m, 11, 2, &[t], None, vec![over_both]);
    let order: Vec<(FactRef, bool)> = m.layers(t).iter().map(|l| (l.put().expect("a put"), l.concurrent)).collect();
    assert_eq!(order, vec![(all, false)], "an unranged put over both hides them");
}

/// An undone withdrawal puts the put back in its place among the layers, and a redo takes it out again.
#[test]
fn an_undone_withdrawal_puts_the_put_back_in_its_place() {
    let mut m = begun();
    let t = TRACKS[1];
    let a = put(&mut m, 1, 1, &[t], Some(ranged(0)), Vec::new());
    let b = put(&mut m, 2, 2, &[t, TRACKS[2]], Some(ranged(2)), vec![a]);
    let c = put(&mut m, 3, 3, &[t], Some(ranged(4)), vec![b]);
    let (withdrawn, _) = m
        .apply(Tick(4), ACTOR, &CallOwned::Withdraw(WithdrawOwned { put: b, tracks: vec![t] }))
        .expect("withdraw");
    let puts = |m: &ProjectModel| m.layers(t).iter().map(|l| (l.put().expect("a put"), l.concurrent)).collect::<Vec<_>>();
    assert_eq!(puts(&m), vec![(a, false), (c, false)]);
    let (undo, _) = m.apply(Tick(5), ACTOR, &CallOwned::Undo(Undo { of: withdrawn })).expect("undo");
    assert_eq!(puts(&m), vec![(a, false), (b, false), (c, false)], "back between the puts it was between");
    m.apply(Tick(6), ACTOR, &CallOwned::Redo(Redo { of: undo })).expect("redo");
    assert_eq!(puts(&m), vec![(a, false), (c, false)]);
}

/// A put as a test made it: what it went over and when.
type Made = BTreeMap<FactRef, (Vec<FactRef>, i64)>;

/// A layer as [plain] and [ProjectModel::stack] give it: the put, whether it is concurrent, what hides it.
type Plain = (FactRef, bool, Option<FactRef>);

/// Every put `from` reaches through the over-references of the puts made.
fn reached(made: &Made, from: FactRef) -> BTreeSet<FactRef> {
    let mut seen = BTreeSet::new();
    let mut next = made.get(&from).map(|(over, _)| over.clone()).unwrap_or_default();
    while let Some(p) = next.pop() {
        if seen.insert(p) {
            next.extend(made.get(&p).into_iter().flat_map(|(over, _)| over.iter().copied()));
        }
    }
    seen
}

/// The stack of `track` by its definition, each put's whole reach held: the plain reference.
fn plain(made: &Made, state: &ProjectState, track: TrackId) -> Vec<Plain> {
    let shows = state.puts.iter().filter(|(_, p)| p.tracks.contains(&track));
    let puts: BTreeMap<FactRef, (bool, BTreeSet<FactRef>)> = shows.map(|(at, p)| (*at, (p.range.is_none(), reached(made, *at)))).collect();
    let mut hidden: BTreeMap<FactRef, FactRef> = BTreeMap::new();
    for (at, (_, below)) in puts.iter().filter(|(_, (unranged, _))| *unranged) {
        for b in below.iter().filter(|b| puts.contains_key(b)) {
            // the newest hider names it: one a later put reaches is itself hidden
            if hidden.get(b).is_none_or(|h| below.contains(h)) {
                hidden.insert(*b, *at);
            }
        }
    }
    let concurrent = |at: &FactRef, below: &BTreeSet<FactRef>| {
        let mut shown = puts.iter().filter(|(other, _)| !hidden.contains_key(other));
        shown.any(|(other, (_, under))| other != at && !below.contains(other) && !under.contains(at))
    };
    let mut layers = Vec::new();
    for hidden_set in [true, false] {
        let mut left: BTreeSet<FactRef> = puts.keys().filter(|at| hidden.contains_key(at) == hidden_set).copied().collect();
        while !left.is_empty() {
            let free = puts.iter().filter(|(at, (_, below))| left.contains(at) && below.is_disjoint(&left));
            let (at, (_, below)) = free.min_by_key(|(at, _)| (made[at].1, at.run, at.ordinal)).expect("no cycle");
            left.remove(at);
            let hider = hidden.get(at).copied();
            layers.push((*at, hider.is_none() && concurrent(at, below), hider));
        }
    }
    layers
}

/// What a generated step does to the project.
#[derive(Debug, Clone)]
enum Step {
    /// A put of run `run` on the tracks of the bits `tracks`, over the puts made that `over` picks, or over the tops.
    Put {
        run: u8,
        tracks: u8,
        range: Option<(i64, i64)>,
        over: Option<Vec<usize>>,
        wall: i64,
    },
    /// The shown put `put` picks, taken off the tracks of the bits `tracks`.
    Withdraw { put: usize, tracks: u8 },
    /// The newest withdrawal undone.
    Undo,
}

fn steps() -> impl Strategy<Value = Vec<Step>> {
    // short spans, long ones around them, and none
    let range = prop_oneof![
        3 => (0..40_i64, 1..5_i64).prop_map(Some),
        1 => (0..10_i64, 10..40_i64).prop_map(Some),
        1 => Just(None),
    ];
    // mostly over the tops as a writer puts them, else over any puts: beside others, or over what lies deep
    let over = prop_oneof![2 => Just(None), 1 => prop::collection::vec(any::<usize>(), 0..4).prop_map(Some)];
    let put = (1..=3_u8, 1..8_u8, range, over, 0..50_i64).prop_map(|(run, tracks, range, over, wall)| Step::Put {
        run,
        tracks,
        range,
        over,
        wall,
    });
    let withdraw = (any::<usize>(), 1..8_u8).prop_map(|(put, tracks)| Step::Withdraw { put, tracks });
    prop::collection::vec(prop_oneof![6 => put, 2 => withdraw, 1 => Just(Step::Undo)], 1..60)
}

fn tracks_of(bits: u8) -> Vec<TrackId> {
    TRACKS.iter().copied().enumerate().filter(|(i, _)| bits & (1 << i) != 0).map(|(_, t)| t).collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]

    /// Puts of several runs beside, inside and over each other, replaced, withdrawn and put back, over the tops or
    /// over any puts, with clocks that disagree: every track's stack is what its definition gives, in every field.
    #[test]
    fn stacks_match_the_plain_reference(steps in steps()) {
        let mut model = begun();
        let mut made = Made::new();
        let mut withdrawn = Vec::new();
        // what each track showed when it was asked last, as one who keeps it has it
        let mut kept: BTreeMap<TrackId, (PutsRevision, Vec<eventfull_core::Layer>)> = BTreeMap::new();
        for (n, step) in steps.into_iter().enumerate() {
            match step {
                Step::Put { run, tracks, range, over, wall } => {
                    let tracks = tracks_of(tracks);
                    let over: BTreeSet<FactRef> = match over {
                        None => tracks.iter().flat_map(|t| model.put_tops(*t)).collect(),
                        Some(picks) => picks.iter().filter_map(|i| made.keys().nth(i % made.len().max(1)).copied()).collect(),
                    };
                    let over: Vec<FactRef> = over.into_iter().collect();
                    let range = range.map(|(from, len)| ClockSpan { clock: ClockKey(1), span: span(from, from + len) });
                    let at = put(&mut model, wall, run, &tracks, range, over.clone());
                    made.insert(at, (over, wall));
                }
                Step::Withdraw { put, tracks } => {
                    let Some(at) = model.state.puts.keys().nth(put % model.state.puts.len().max(1)).copied() else { continue };
                    let tracks: Vec<TrackId> =
                        tracks_of(tracks).into_iter().filter(|t| model.state.puts.get(&at).is_some_and(|p| p.tracks.contains(t))).collect();
                    if tracks.is_empty() {
                        continue;
                    }
                    let call = CallOwned::Withdraw(WithdrawOwned { put: at, tracks });
                    withdrawn.push(model.apply(Tick(60), ACTOR, &call).expect("a shown put's tracks withdraw").0);
                }
                Step::Undo => {
                    let Some(of) = withdrawn.pop() else { continue };
                    model.apply(Tick(60), ACTOR, &CallOwned::Undo(Undo { of })).expect("a withdrawal is undone once");
                }
            }
            // a track is asked now and then: its order goes on over several puts, or is made anew
            for (_, t) in TRACKS.into_iter().enumerate().filter(|(i, _)| n % (i + 1) == 0) {
                let layers = model.layers(t);
                let got: Vec<Plain> = layers.iter().map(|l| (l.put().expect("a put"), l.concurrent, None)).collect();
                let shown: Vec<Plain> = plain(&made, &model.state, t).into_iter().filter(|(_, _, hidden)| hidden.is_none()).collect();
                prop_assert_eq!(got, shown, "track {:?} after step {}", t, n);
                if let Some((revision, mut had)) = kept.remove(&t)
                    && let Some(more) = model.layers_on_top(t, &revision)
                {
                    had.extend(more);
                    prop_assert_eq!(&had, &layers, "track {:?} gone on after step {}", t, n);
                }
                kept.insert(t, (model.puts_revision(), layers));
            }
        }
        for t in TRACKS {
            let got: Vec<Plain> =
                model.stack(t).iter().map(|l| (l.put().expect("a put"), l.concurrent, l.hidden_by.map(|h| h.put))).collect();
            prop_assert_eq!(got, plain(&made, &model.state, t), "track {:?}", t);
        }
    }
}

/// A put over the tops of its track is all that one who keeps the track's layers has to add; anything else is not told so.
#[test]
fn a_put_on_top_is_one_layer_more() {
    let mut model = begun();
    let [track, other, ..] = TRACKS;
    let on_top = |model: &ProjectModel, since: &PutsRevision| {
        model.layers_on_top(track, since).map(|l| l.iter().filter_map(|l| l.put()).collect::<Vec<_>>())
    };
    for n in 0..20 {
        let over = model.put_tops(track);
        put(&mut model, n, 1, &[track], Some(ranged(n)), over);
    }
    assert_eq!(model.layers(track).len(), 20);
    let since = model.puts_revision();
    let over = model.put_tops(track);
    let first = put(&mut model, 30, 2, &[track], Some(ranged(30)), over.clone());
    assert_eq!(on_top(&model, &since), Some(vec![first]));
    put(&mut model, 31, 2, &[other], None, Vec::new());
    assert_eq!(on_top(&model, &since), Some(vec![first]), "another track's put is none of this one's");
    assert_eq!(on_top(&model, &model.puts_revision()), Some(Vec::new()));
    for other in [model.clone(), model.compacted()] {
        assert_eq!(on_top(&other, &since), None, "another model's changes are counted apart");
    }

    let since = model.puts_revision();
    put(&mut model, 32, 3, &[track], Some(ranged(32)), over);
    assert_eq!(on_top(&model, &since), None, "beside the newest: both are concurrent now");
    model.layers(track);
    let since = model.puts_revision();
    let over = model.put_tops(track);
    let whole = put(&mut model, 33, 3, &[track], None, over);
    assert_eq!(on_top(&model, &since), None, "it hides those below");
    assert_eq!(model.layers(track).iter().filter_map(|l| l.put()).collect::<Vec<_>>(), [whole]);
}
