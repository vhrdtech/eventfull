//! Lineage on the timeline: which current runs read inputs that are no longer current, and the items of one track
//! matched across two runs.
//!
//! A run record lists each track it read, with the run and the range read ([InputRead](eventfull_core::InputRead)).
//! The input is stale where the timeline of that track no longer gives that run over that range: a newer layer owns
//! some of it, or nothing does. The check is exact to the track and the range read, never to the whole run.
//!
//! [Timeline::join] is an overlap join of one track over two runs: each pair of items that share a tick, or are at
//! most `slack` ticks apart, is a match; an item of the first run with no match is dropped, one of the second with
//! none is added. What a match means is the application's.

use eventfull_core::{ItemRef, RunId, TrackId};
use eventfull_time::{ClockKey, TickSpan, Ticks};

use crate::error::{Refused, StoreError};
use crate::timeline::{Covered, Stopped, Timeline, TimelineItem, TrackState};

/// Most pairs one [Timeline::join] returns: a join of two dense runs with a wide slack is refused past it.
pub const JOIN_PAIRS_MAX: usize = 1 << 24;

/// A current run's input that is not current any more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaleInput {
    /// The current run that read it.
    pub run: RunId,
    /// The run it read.
    pub input: RunId,
    /// The track it read.
    pub track: TrackId,
    pub why: Stale,
}

/// Why an input is stale.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stale {
    /// Over these sub-ranges of the range read, another run owns the track, or none does.
    Replaced(Vec<Covered>),
    /// The range read counts another clock than the track's timeline: not comparable here.
    OtherClock { clock: ClockKey },
    /// The input run doesn't give the track now, and the range read was all of it.
    Missing(TrackState),
}

/// The items of one track in two runs, matched by overlap.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Join {
    /// Each pair of an item of the first run and one of the second that overlap, in order of the later start.
    pub matched: Vec<(ItemRef, ItemRef)>,
    /// Items of the first run that match none of the second.
    pub dropped: Vec<ItemRef>,
    /// Items of the second run that match none of the first.
    pub added: Vec<ItemRef>,
    /// Where a read of either run stopped at damage: the join holds only items starting before it.
    pub stopped: Option<Stopped>,
}

impl Timeline {
    /// The inputs of the current runs of `track` that are not current any more, exact to each track and range read
    /// (R7). Inputs naming no track (a backfill run's mark of its run) are not inputs here.
    pub fn stale(&self, track: TrackId) -> Result<Vec<StaleInput>, StoreError> {
        let t = self.track(track)?;
        let mut out = Vec::new();
        for run in t.current() {
            let Some(record) = t.run_at(run).and_then(|r| r.record.clone()) else {
                continue;
            };
            for input in &record.inputs {
                for read in &input.tracks {
                    let j = read.identity.id();
                    let tj = self.track(j)?;
                    let range = match read.range {
                        Some(r) => {
                            if let Some(clock) = tj.clock.filter(|c| *c != r.clock) {
                                out.push(StaleInput {
                                    run,
                                    input: input.run,
                                    track: j,
                                    why: Stale::OtherClock { clock },
                                });
                                continue;
                            }
                            r.span
                        }
                        None => {
                            let at = match tj.run_at(input.run) {
                                Some(a) => a.extent().ok_or(a.state),
                                None => {
                                    let a = self.run_at(input.run, j)?;
                                    a.extent().ok_or(a.state)
                                }
                            };
                            match at {
                                Ok(span) => span,
                                Err(TrackState::Present) => continue,
                                Err(state) => {
                                    out.push(StaleInput { run, input: input.run, track: j, why: Stale::Missing(state) });
                                    continue;
                                }
                            }
                        }
                    };
                    let replaced: Vec<Covered> = tj
                        .coverage(range)
                        .into_iter()
                        .filter(|c| c.owner.is_none_or(|o| o.run != input.run || o.state != TrackState::Present))
                        .collect();
                    if !replaced.is_empty() {
                        out.push(StaleInput { run, input: input.run, track: j, why: Stale::Replaced(replaced) });
                    }
                }
            }
        }
        Ok(out)
    }

    /// The items of `track` overlapping `range` (all for None) in run `a` and in run `b`, each with its backfill
    /// runs, matched by overlap: two items match when they share a tick or lie at most `slack` ticks apart. Refused
    /// past [JOIN_PAIRS_MAX] pairs and for a series track. The runs need no pointer; the timeline holds them.
    pub fn join(&self, track: TrackId, a: RunId, b: RunId, range: Option<TickSpan>, slack: Ticks) -> Result<Join, StoreError> {
        let cache = self.cache();
        let ra = self.run_at(a, track)?.items(range, cache)?;
        let rb = self.run_at(b, track)?.items(range, cache)?;
        let stopped = match (ra.stopped, rb.stopped) {
            (Some(x), Some(y)) => Some(if y.at < x.at { y } else { x }),
            (x, y) => x.or(y),
        };
        let before = |i: &TimelineItem| stopped.is_none_or(|s| i.item.start < s.at);
        let left: Vec<TimelineItem> = ra.items.into_iter().filter(before).collect();
        let right: Vec<TimelineItem> = rb.items.into_iter().filter(before).collect();
        let mut join = overlap_join(&left, &right, slack.0.max(0), track)?;
        join.stopped = stopped;
        Ok(join)
    }
}

/// The ticks an item takes, both ends included: an instant its own, a span `[start, end)` up to `end - 1`.
fn ticks(i: &TimelineItem) -> (i64, i64) {
    let last = if i.item.end > i.item.start { i.item.end - 1 } else { i.item.start };
    (i.item.start, last)
}

/// The overlap join of `left` and `right`, both sorted by start: one sweep, each side's items still in reach kept
/// aside; work is the items plus the pairs.
fn overlap_join(left: &[TimelineItem], right: &[TimelineItem], slack: i64, track: TrackId) -> Result<Join, StoreError> {
    let r = |i: &TimelineItem| ItemRef { run: i.run, track, ordinal: i.item.ordinal };
    let mut matched = Vec::new();
    let mut hit_l = vec![false; left.len()];
    let mut hit_r = vec![false; right.len()];
    let (mut active_l, mut active_r): (Vec<usize>, Vec<usize>) = (Vec::new(), Vec::new());
    let (mut li, mut ri) = (0, 0);
    loop {
        let take_left = match (left.get(li), right.get(ri)) {
            (Some(x), Some(y)) => x.item.start <= y.item.start,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => break,
        };
        let (side, other, ix) = if take_left { (left, right, li) } else { (right, left, ri) };
        let item = side.get(ix).expect("the side has an item at its index");
        let (lo, _) = ticks(item);
        let (mine, theirs) = if take_left {
            (&mut active_l, &mut active_r)
        } else {
            (&mut active_r, &mut active_l)
        };
        theirs.retain(|j| other.get(*j).is_some_and(|o| ticks(o).1.saturating_add(slack) >= lo));
        for j in theirs.iter() {
            let o = other.get(*j).expect("active items are of the other side");
            matched.push(if take_left { (r(item), r(o)) } else { (r(o), r(item)) });
            if take_left {
                *hit_l.get_mut(ix).expect("in range") = true;
                *hit_r.get_mut(*j).expect("in range") = true;
            } else {
                *hit_r.get_mut(ix).expect("in range") = true;
                *hit_l.get_mut(*j).expect("in range") = true;
            }
        }
        if matched.len() > JOIN_PAIRS_MAX {
            return Err(StoreError::Refused(Refused::TooMany));
        }
        mine.push(ix);
        if take_left {
            li += 1;
        } else {
            ri += 1;
        }
    }
    let unmatched = |items: &[TimelineItem], hit: &[bool]| items.iter().zip(hit).filter(|(_, h)| !**h).map(|(i, _)| r(i)).collect();
    Ok(Join {
        dropped: unmatched(left, &hit_l),
        added: unmatched(right, &hit_r),
        matched,
        stopped: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::read::EventItem;
    use proptest::prelude::*;

    fn items(run: u8, v: &[(i64, i64)]) -> Vec<TimelineItem> {
        let mut out: Vec<TimelineItem> = v
            .iter()
            .enumerate()
            .map(|(n, (s, len))| TimelineItem {
                run: RunId { record: [run; 16], nonce: 0 },
                item: EventItem {
                    ordinal: n as u64,
                    start: *s,
                    end: s + len,
                    flags: 0,
                    payload: vec![],
                    suspect: false,
                },
            })
            .collect();
        out.sort_by_key(|i| (i.item.start, i.item.ordinal));
        out
    }

    proptest! {
        #[test]
        fn the_join_matches_every_pair_a_naive_scan_finds(
            a in prop::collection::vec((0i64..50, 0i64..6), 0..25),
            b in prop::collection::vec((0i64..50, 0i64..6), 0..25),
            slack in 0i64..4,
        ) {
            let (a, b) = (items(1, &a), items(2, &b));
            let track = TrackId(5);
            let join = overlap_join(&a, &b, slack, track).expect("join");
            let r = |i: &TimelineItem| ItemRef { run: i.run, track, ordinal: i.item.ordinal };
            let mut naive = Vec::new();
            for x in &a {
                for y in &b {
                    let ((xl, xh), (yl, yh)) = (ticks(x), ticks(y));
                    if xl - slack <= yh && yl <= xh + slack {
                        naive.push((r(x), r(y)));
                    }
                }
            }
            let mut got = join.matched.clone();
            got.sort();
            naive.sort();
            prop_assert_eq!(&got, &naive);
            let dropped: Vec<ItemRef> = a.iter().map(r).filter(|x| !naive.iter().any(|(p, _)| p == x)).collect();
            let added: Vec<ItemRef> = b.iter().map(r).filter(|y| !naive.iter().any(|(_, q)| q == y)).collect();
            prop_assert_eq!(join.dropped, dropped);
            prop_assert_eq!(join.added, added);
        }
    }

    #[test]
    fn an_instant_matches_a_span_holding_its_tick_and_not_its_end() {
        let a = items(1, &[(5, 0), (10, 0)]);
        let b = items(2, &[(3, 7)]);
        let join = overlap_join(&a, &b, 0, TrackId(1)).expect("join");
        assert_eq!(join.matched.len(), 1, "[3, 10) holds 5, not 10");
        assert_eq!(join.dropped.len(), 1);
    }
}
