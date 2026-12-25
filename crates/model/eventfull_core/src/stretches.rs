//! What a cut still removes, as sets of ticks: a file may name a track any number of times in a cut and in its keeps, so
//! the work and what comes out grow with the stretches named, never with their product.

use std::collections::{BTreeMap, BTreeSet};
use std::vec::Vec;

use eventfull_time::Tick;

use crate::entry::{Reach, Stretch};
use crate::ids::TrackId;
use crate::model::CutState;

/// The end of a reach that goes on with the writer: past every tick.
const OPEN: i128 = i64::MAX as i128 + 1;

/// A set of ticks: the last tick of each stretch of it by the first, none overlapping.
#[derive(Debug, Clone, Default)]
struct Ticks(BTreeMap<i64, i128>);

impl Ticks {
    fn all() -> Self {
        Self(BTreeMap::from([(i64::MIN, OPEN)]))
    }

    fn add(&mut self, r: Reach) {
        let (mut start, mut end) = bounds(r);
        if i128::from(start) > end {
            return;
        }
        for (s, e) in self.remove_meeting(start, end) {
            (start, end) = (start.min(s), end.max(e));
        }
        self.0.insert(start, end);
    }

    /// Take the ticks of `r` out; those of them it had, in order.
    fn take(&mut self, r: Reach) -> Vec<Reach> {
        let (start, end) = bounds(r);
        let mut taken = Vec::new();
        for (s, e) in self.remove_meeting(start, end) {
            if s < start {
                self.0.insert(s, i128::from(start) - 1);
            }
            // an end after the last tick there is starts nothing
            if e > end
                && let Ok(after) = i64::try_from(end + 1)
            {
                self.0.insert(after, e);
            }
            let last = e.min(end);
            taken.push(Reach {
                start: Tick(s.max(start)),
                end: i64::try_from(last).ok().map(Tick),
            });
        }
        taken
    }

    /// Remove the stretches that share a tick with `start` to `end`; them, in order.
    fn remove_meeting(&mut self, start: i64, end: i128) -> Vec<(i64, i128)> {
        if i128::from(start) > end {
            return Vec::new();
        }
        let before = self.0.range(..start).next_back().filter(|(_, e)| **e >= i128::from(start));
        let last = i64::try_from(end).unwrap_or(i64::MAX);
        let met: Vec<(i64, i128)> = before.into_iter().chain(self.0.range(start..=last)).map(|(s, e)| (*s, *e)).collect();
        for (s, _) in &met {
            self.0.remove(s);
        }
        met
    }
}

fn bounds(r: Reach) -> (i64, i128) {
    (r.start.0, r.end.map_or(OPEN, |e| i128::from(e.0)))
}

/// The stretches of a new cut that undoes the keep of `kept` on `cut`, which has it not yet: what the keep brings back that
/// no earlier keep did, with the frontier the cut had; or, where the keep fixes an open frontier, all that is still removed.
/// A tick is of the first stretch of the cut that reaches it.
pub(crate) fn cut_again(cut: &CutState, kept: &[Stretch]) -> Vec<Stretch> {
    let mut of_track: BTreeMap<TrackId, OfTrack<'_>> = BTreeMap::new();
    for k in kept {
        of_track.entry(k.track).or_default().kept.push(k);
    }
    for s in &cut.stretches {
        if let Some(t) = of_track.get_mut(&s.track) {
            t.stretches.push(s);
        }
    }
    for o in cut.keeps.iter().flatten() {
        if let Some(t) = of_track.get_mut(&o.track) {
            t.earlier.push(o);
        }
    }
    let mut seen = BTreeSet::new();
    let tracks = kept.iter().map(|k| k.track).filter(|t| seen.insert(*t));
    tracks.filter_map(|t| of_track.get(&t)).flat_map(OfTrack::again).collect()
}

/// What a cut and its keeps say of one track.
#[derive(Debug, Default)]
struct OfTrack<'a> {
    stretches: Vec<&'a Stretch>,
    earlier: Vec<&'a Stretch>,
    kept: Vec<&'a Stretch>,
}

impl OfTrack<'_> {
    fn again(&self) -> Vec<Stretch> {
        let fixed_before = self.earlier.iter().find_map(|o| o.frontier);
        let fixes = self.kept.iter().any(|k| k.frontier.is_some());
        let mut brought_back = Ticks::default();
        let mut removed = Ticks::all();
        for k in &self.kept {
            brought_back.add(k.reach);
        }
        for o in &self.earlier {
            brought_back.take(o.reach);
            removed.take(o.reach);
        }
        let mut again = Vec::new();
        for s in &self.stretches {
            let frontier = s.frontier.or(fixed_before);
            let (some, all) = (brought_back.take(s.reach), removed.take(s.reach));
            let pieces = if frontier.is_none() && fixes { all } else { some };
            again.extend(pieces.into_iter().map(|reach| Stretch { track: s.track, reach, frontier }));
        }
        again
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::entry::{FactRef, Frontier};
    use crate::ids::RunId;
    use crate::model::ProjectState;

    fn stretch(start: i64, end: Option<i64>, next: Option<u64>) -> Stretch {
        Stretch {
            track: TrackId(1),
            reach: Reach { start: Tick(start), end: end.map(Tick) },
            frontier: next.map(|next| Frontier { next, backfill: None }),
        }
    }

    /// A keep of many stretches on a cut of many, each over all others: as many come out as go in, not their product.
    #[test]
    fn stretches_over_each_other_come_out_once() {
        let n = 2000;
        let nested = |from: i64| (0..n).map(move |i| stretch(from + i, Some(100_000 - i), Some(9)));
        let cut = CutState { stretches: nested(0).collect(), keeps: Vec::new() };
        let kept: Vec<Stretch> = nested(1).collect();
        assert_eq!(cut_again(&cut, &kept), [stretch(1, Some(100_000), Some(9))]);
        let apart: Vec<Stretch> = (0..n).map(|i| stretch(10 * i, Some(10 * i + 5), None)).collect();
        assert_eq!(cut_again(&cut, &apart).len(), apart.len());
    }

    #[test]
    fn a_reach_to_the_last_tick_and_an_open_one_end_apart() {
        let cut = CutState {
            stretches: vec![stretch(0, None, None)],
            keeps: vec![vec![stretch(5, Some(i64::MAX), None)]],
        };
        assert_eq!(cut_again(&cut, &[stretch(0, None, None)]), [stretch(0, Some(4), None)]);
        assert_eq!(cut_again(&cut, &[stretch(9, Some(3), None)]), [], "a reach that ends before it starts");
    }

    /// The ticks two reaches share; none when they share none.
    fn overlap(a: Reach, b: Reach) -> Option<Reach> {
        let start = a.start.max(b.start);
        let end = match (a.end, b.end) {
            (Some(x), Some(y)) => Some(x.min(y)),
            (x, None) => x,
            (None, y) => y,
        };
        end.is_none_or(|e| start <= e).then_some(Reach { start, end })
    }

    /// The ticks of `a` that are not in `b`: none, one or two reaches.
    fn minus(a: Reach, b: Reach) -> Vec<Reach> {
        let Some(shared) = overlap(a, b) else { return vec![a] };
        let mut out = Vec::new();
        if a.start < shared.start {
            out.push(Reach { start: a.start, end: Some(Tick(shared.start.0 - 1)) });
        }
        // nothing comes after the last tick there is
        if let Some(end) = shared.end
            && a.end.is_none_or(|e| end < e)
            && let Some(after) = end.0.checked_add(1)
        {
            out.push(Reach { start: Tick(after), end: a.end });
        }
        out
    }

    /// [cut_again] written plainly: each stretch kept against each of the cut, a tick as often as pairs reach it.
    fn pair_by_pair(cut: &CutState, kept: &[Stretch]) -> Vec<Stretch> {
        let mut again = Vec::new();
        for k in kept {
            for s in cut.stretches.iter().filter(|s| s.track == k.track) {
                let earlier: Vec<&Stretch> = cut.keeps.iter().flatten().filter(|o| o.track == s.track).collect();
                let frontier = s.frontier.or_else(|| earlier.iter().find_map(|o| o.frontier));
                let mut pieces: Vec<Reach> = if frontier.is_none() && k.frontier.is_some() {
                    vec![s.reach]
                } else {
                    overlap(s.reach, k.reach).into_iter().collect()
                };
                for o in &earlier {
                    pieces = pieces.into_iter().flat_map(|p| minus(p, o.reach)).collect();
                }
                again.extend(pieces.into_iter().map(|reach| Stretch { track: s.track, reach, frontier }));
            }
        }
        again
    }

    /// The ticks a reach is made of here: both ends of all ticks and some between.
    fn ticks() -> impl Iterator<Item = i64> {
        (i64::MIN..i64::MIN + 4).chain(-3..12).chain(i64::MAX - 3..=i64::MAX)
    }

    /// The first of `stretches` that reaches `tick`: the project's state reads a cut by it.
    fn first_at(stretches: &[Stretch], track: u64, tick: i64) -> Option<&Stretch> {
        let reaches = |s: &&Stretch| s.reach.start.0 <= tick && s.reach.end.is_none_or(|e| tick <= e.0);
        stretches.iter().filter(|s| s.track == TrackId(track)).find(reaches)
    }

    fn any_stretches() -> impl Strategy<Value = Vec<Stretch>> {
        let all: Vec<i64> = ticks().collect();
        let tick = prop::sample::select(all);
        let one = (
            0u64..2,
            tick.clone(),
            prop::option::weighted(0.8, tick),
            prop::option::of((0u64..4, prop::option::of(0u64..4))),
        );
        let one = one.prop_map(|(track, start, end, f)| Stretch {
            track: TrackId(track),
            reach: Reach { start: Tick(start), end: end.map(Tick) },
            frontier: f.map(|(next, backfill)| Frontier { next, backfill }),
        });
        prop::collection::vec(one, 0..7)
    }

    proptest! {
        /// Undone, a keep leaves removed what was removed before it, item by item: none more, as that would take data away,
        /// and none less, as that would bring removed data back. Each tick comes once.
        #[test]
        fn a_keep_undone_leaves_removed_what_was(
            stretches in any_stretches(), keeps in prop::collection::vec(any_stretches(), 0..4), kept in any_stretches(),
        ) {
            let run = RunId { record: [1; 16], nonce: 1 };
            let of = |cuts: Vec<CutState>| ProjectState {
                cuts: (0..).zip(cuts).map(|(ordinal, cut)| (FactRef { run, ordinal }, cut)).collect(),
                ..ProjectState::default()
            };
            let cut = CutState { stretches, keeps };
            let new = cut_again(&cut, &kept);
            let mut after = cut.clone();
            after.keeps.push(kept);
            let undone = of(vec![after, CutState { stretches: new.clone(), keeps: Vec::new() }]);
            let before = of(vec![cut]);
            for (track, tick) in (0..2).flat_map(|t| ticks().map(move |at| (t, at))) {
                for ordinal in 0..5 {
                    let at = (TrackId(track), Tick(tick));
                    let removed = |s: &ProjectState| {
                        (s.removed(run, at.0, at.1, ordinal).is_some(), s.removed_late(run, at.0, at.1, ordinal).is_some())
                    };
                    prop_assert_eq!(removed(&undone), removed(&before), "track {} tick {} item {}", track, tick, ordinal);
                }
                let reached = new.iter().filter(|s| first_at(&[**s], track, tick).is_some()).count();
                prop_assert!(reached <= 1, "track {} tick {} comes {} times", track, tick, reached);
            }
        }

        /// On a cut whose stretches lie apart, the ticks and frontiers are those that each pair of stretches gives.
        #[test]
        fn a_cut_again_is_what_each_pair_gives(
            stretches in any_stretches(), keeps in prop::collection::vec(any_stretches(), 0..4), kept in any_stretches(),
        ) {
            let mut apart: Vec<Stretch> = Vec::new();
            for s in stretches {
                if apart.iter().all(|o| o.track != s.track || overlap(o.reach, s.reach).is_none()) {
                    apart.push(s);
                }
            }
            let cut = CutState { stretches: apart, keeps };
            let (new, plain) = (cut_again(&cut, &kept), pair_by_pair(&cut, &kept));
            for (track, tick) in (0..2).flat_map(|t| ticks().map(move |at| (t, at))) {
                let frontier = |of| first_at(of, track, tick).map(|s| s.frontier);
                prop_assert_eq!(frontier(&new), frontier(&plain), "track {} tick {}", track, tick);
            }
            // as this program writes them: files it wrote hold the same stretches, so their state is the same too
            if cut.stretches.len() == 1 && kept.len() == 1 && kept.iter().chain(&cut.stretches).all(|s| ends_after_start(s.reach)) {
                prop_assert_eq!(new, plain);
            }
        }
    }

    fn ends_after_start(r: Reach) -> bool {
        r.end.is_none_or(|e| r.start <= e)
    }
}
