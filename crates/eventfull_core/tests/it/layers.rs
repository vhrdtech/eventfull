//! The layers of a track from puts and withdrawals: in any interleaving they match a stack per track, a put that
//! names no other is concurrent with the rest, and an undone withdrawal puts the put back where it was.

use std::collections::BTreeMap;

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
    let call = CallOwned::Put(PutOwned { run: run(r), tracks: tracks.to_vec(), range, over, from: None });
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
