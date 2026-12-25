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
    use super::*;
    use crate::entry::Frontier;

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
}
