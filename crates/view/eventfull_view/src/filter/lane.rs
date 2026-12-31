//! A filter over what one lane shows: the runs behind it, its count, its jumps, and the stretches to dim.

use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use eventfull_core::RunId;
use eventfull_store::LayerPlace;
use eventfull_time::{Clock, Rounding, Tick, TickSpan};
use exact_units::Ratio64;

use super::{FilterRefused, ItemMatches, LaneFilter, Matches, SpanMatches, Tally, Verdict};
use crate::axis::TimeAxis;
use crate::lane_map::{LaneMap, Place};

/// Whether a run's items still have the numbers its result names them by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Numbering {
    /// They do: they are no states, or there is no result, or its items start where they did.
    Kept,
    /// Some were numbered anew since they were judged: the run's states, which count as not judged then, or its open items
    /// ([ItemMatches::settled]), which alone do.
    Moved,
    /// They are states, and the result does not say where they start.
    Unknown,
}

/// Items a lane shows of one run: those a newer layer covers are not among them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemPart {
    /// The run.
    pub run: RunId,
    /// Its items the lane shows, in the run's numbering.
    pub own: Range<u64>,
    /// The lane's number of the first of them.
    pub lane: u64,
    /// Whether its items have the numbers the result names.
    pub numbering: Numbering,
    /// Whether the run is still being written.
    pub is_live: bool,
}

/// The time a lane shows of one run: without what a newer layer covers.
#[derive(Debug, Clone)]
pub struct TimePart {
    /// The run.
    pub run: RunId,
    /// The ticks of the track's clock from its first sample there to its last.
    pub shown: TickSpan,
    /// Where the run lies on the track's clock when it counts another.
    pub place: Option<LayerPlace>,
    /// Ticks a second of the run's own clock of the track; None for one that counts places, not time.
    pub rate: Option<Ratio64>,
    /// Whether the run is still being written.
    pub is_live: bool,
}

/// What a lane shows, by run: what its [LaneFilter] is read against. The lane's layout makes it, in the lane's order.
#[derive(Debug, Clone)]
pub enum LaneParts {
    /// A lane of items.
    Items(Vec<ItemPart>),
    /// A lane of a value over time.
    Time(Vec<TimePart>),
    /// A lane that takes no filter.
    None,
}

/// How many matches a lane shows: items, or stretches of time.
///
/// Only what the lane shows counts: not what a newer layer covers, nor what a trim dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchCount {
    /// Of a lane of items.
    Items {
        /// Items that match, are judged, and did not read.
        tally: Tally,
        /// Items the lane shows.
        shown: u64,
        /// Whether a run's states were numbered anew since they were judged: they count as not judged, and the host
        /// judges the run again.
        is_renumbered: bool,
        /// Whether it can no longer change: all judged, and no run of the lane still being written.
        is_final: bool,
    },
    /// Of a lane of a value over time.
    Stretches {
        /// Stretches that match: one judged in adjoining pieces is one, one that goes on in another run is two.
        matches: u64,
        /// The time judged, by each run's own clock.
        judged: Duration,
        /// Whether it can no longer change: all judged, and no run of the lane still being written.
        is_final: bool,
    },
}

impl MatchCount {
    /// The matches: items or stretches.
    pub fn matches(&self) -> u64 {
        match self {
            Self::Items { tally, .. } => tally.matches,
            Self::Stretches { matches, .. } => *matches,
        }
    }

    /// Whether it can no longer change: all judged, and no run of the lane still being written.
    pub fn is_final(&self) -> bool {
        match self {
            Self::Items { is_final, .. } | Self::Stretches { is_final, .. } => *is_final,
        }
    }
}

/// What became of a lane's filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterState {
    /// The lane is drawn by it, with this many matches so far.
    Shown(MatchCount),
    /// The lane does not take it and is drawn as without a filter.
    Refused(FilterRefused),
}

/// A stretch along a lane that is not drawn as it is: judged without a match, or not judged yet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shade {
    /// Where it starts along the axis, points.
    pub along0: f64,
    /// Where it ends.
    pub along1: f64,
    /// [Verdict::NoMatch] or [Verdict::NotJudged].
    pub verdict: Verdict,
}

/// The least width a matching stretch keeps along the lane, points: a short one zoomed out stays visible.
pub const MATCH_MIN_PX: f64 = 3.0;

impl ItemPart {
    /// Its items among the lane's `ordinals`, in the run's numbering.
    fn of_lane(&self, ordinals: &Range<u64>) -> Range<u64> {
        let to_run = |o: u64| self.own.start.saturating_add(o.saturating_sub(self.lane)).min(self.own.end);
        to_run(ordinals.start)..to_run(ordinals.end)
    }

    fn end(&self) -> u64 {
        self.lane + (self.own.end - self.own.start)
    }

    fn matches<'f>(&self, filter: &'f LaneFilter) -> Option<&'f ItemMatches> {
        match (filter.run(self.run)?, self.numbering) {
            (Matches::Items(m), Numbering::Kept) => Some(m),
            (Matches::Items(m), Numbering::Moved) => m.settled(),
            (Matches::Items(_), Numbering::Unknown) | (Matches::Spans(_), _) => None,
        }
    }
}

impl TimePart {
    /// Tick `t` of the track's clock on the run's own.
    fn to_run(&self, t: i64) -> i64 {
        self.place.as_ref().map_or(t, |p| p.from_track(t))
    }

    /// Tick `t` of the run's own clock on the track's, held to what is shown.
    fn to_track(&self, t: i64) -> i64 {
        let at = self.place.as_ref().map_or(t, |p| p.bound(t));
        at.clamp(self.shown.start().0, self.shown.end().0)
    }

    /// What is shown of it, in the run's own ticks.
    fn own(&self) -> (i64, i64) {
        let from = self.to_run(self.shown.start().0);
        (from, self.to_run(self.shown.end().0).max(from))
    }

    fn matches<'f>(&self, filter: &'f LaneFilter) -> Option<&'f SpanMatches> {
        match filter.run(self.run)? {
            Matches::Spans(m) => Some(m),
            Matches::Items(_) => None,
        }
    }

    /// `ticks` of the run's own clock as time.
    fn time(&self, ticks: u64) -> Duration {
        let Some((n, d)) = self.rate.map(|r| r.parts()) else {
            return Duration::ZERO;
        };
        let (n, d) = (u128::from(n).max(1), u128::from(d));
        let ns = (u128::from(ticks) * d).saturating_mul(1_000_000_000) / n;
        Duration::from_nanos(u64::try_from(ns).unwrap_or(u64::MAX))
    }
}

impl LaneParts {
    /// Whether the lane takes `filter`: every result of a run in the form it needs.
    ///
    /// # Errors
    ///
    /// Why it does not.
    pub fn takes(&self, filter: &LaneFilter) -> Result<(), FilterRefused> {
        let of = |f: fn(&Matches) -> bool| filter.runs().iter().any(|(_, m)| f(m));
        match self {
            Self::None => Err(FilterRefused::NotFilterable),
            Self::Items(_) if of(|m| matches!(m, Matches::Spans(_))) => Err(FilterRefused::NeedsItems),
            Self::Items(parts) if parts.iter().any(|p| p.numbering == Numbering::Unknown) => Err(FilterRefused::NeedsStarts),
            Self::Time(_) if of(|m| matches!(m, Matches::Items(_))) => Err(FilterRefused::NeedsSpans),
            Self::Items(_) | Self::Time(_) => Ok(()),
        }
    }

    /// What the lane says of `filter`: its count, or why it does not take it.
    ///
    /// The cost goes by the runs, and for stretches by the leaves of them: for a new snapshot or layout, not a frame.
    pub fn state(&self, filter: &LaneFilter) -> FilterState {
        if let Err(why) = self.takes(filter) {
            return FilterState::Refused(why);
        }
        FilterState::Shown(match self {
            Self::Items(parts) => {
                let (mut tally, mut shown) = (Tally::default(), 0);
                for p in parts {
                    shown += p.own.end - p.own.start;
                    tally.add(p.matches(filter).map_or_else(Tally::default, |m| m.count(&p.own)));
                }
                let is_final = tally.judged == shown && !parts.iter().any(|p| p.is_live);
                let is_renumbered = parts.iter().any(|p| p.numbering == Numbering::Moved && p.matches(filter).is_none());
                MatchCount::Items { tally, shown, is_renumbered, is_final }
            }
            Self::Time(parts) => {
                let (mut matches, mut judged) = (0, Duration::ZERO);
                let mut is_final = !parts.iter().any(|p| p.is_live);
                for p in parts {
                    let (from, to) = p.own();
                    let counted = TickSpan::new(Tick(from), Tick(to)).zip(p.matches(filter)).map(|(s, m)| m.count(s));
                    let (n, ticks) = counted.unwrap_or((0, 0));
                    matches += n;
                    judged = judged.saturating_add(p.time(ticks));
                    is_final &= ticks == to.abs_diff(from);
                }
                MatchCount::Stretches { matches, judged, is_final }
            }
            Self::None => return FilterState::Refused(FilterRefused::NotFilterable),
        })
    }

    /// What `filter` says of the lane's items `ordinals`, in the lane's numbering.
    pub fn verdict(&self, filter: &LaneFilter, ordinals: &Range<u64>) -> Verdict {
        let Self::Items(parts) = self else { return Verdict::NotJudged };
        let first = parts.partition_point(|p| p.end() <= ordinals.start);
        let mut all = Verdict::NoMatch;
        for p in parts.iter().skip(first).take_while(|p| p.lane < ordinals.end) {
            all = all.and(p.matches(filter).map_or(Verdict::NotJudged, |m| m.verdict(&p.of_lane(ordinals))));
            if all == Verdict::Match {
                break;
            }
        }
        all
    }

    /// How many of the lane's items `ordinals` are not judged yet; none for a lane of another form.
    pub fn not_judged(&self, filter: &LaneFilter, ordinals: &Range<u64>) -> u64 {
        let Self::Items(parts) = self else { return 0 };
        let first = parts.partition_point(|p| p.end() <= ordinals.start);
        let left = |p: &ItemPart| {
            let own = p.of_lane(ordinals);
            own.end - own.start - p.matches(filter).map_or(0, |m| m.count(&own).judged)
        };
        parts.iter().skip(first).take_while(|p| p.lane < ordinals.end).map(left).sum()
    }

    /// Whether all the lane shows between `from` and `to`, ticks of the track's clock, is judged; true for a lane of another
    /// form.
    pub fn is_time_judged(&self, filter: &LaneFilter, from: Tick, to: Tick) -> bool {
        let Self::Time(parts) = self else { return true };
        parts.iter().filter(|p| p.shown.start() < to && from < p.shown.end()).all(|p| {
            let (start, end) = p.own();
            let (a, b) = (p.to_run(from.0).clamp(start, end), p.to_run(to.0).clamp(start, end));
            let Some(span) = TickSpan::new(Tick(a), Tick(b)).filter(|_| a < b) else {
                return true;
            };
            p.matches(filter).is_some_and(|m| m.not_judged_from(Tick(a), span).is_none())
        })
    }

    /// The run of the lane's item `ordinal` and its number there, as an [ItemRef](eventfull_core::ItemRef) names it.
    pub fn item(&self, ordinal: u64) -> Option<(RunId, u64)> {
        let Self::Items(parts) = self else { return None };
        let p = parts.get(parts.partition_point(|p| p.end() <= ordinal)).filter(|p| p.lane <= ordinal)?;
        Some((p.run, p.own.start + (ordinal - p.lane)))
    }

    /// The lane's first item at or after `from` that matches, in the lane's numbering.
    pub fn match_from(&self, filter: &LaneFilter, from: u64) -> Option<u64> {
        let Self::Items(parts) = self else { return None };
        let first = parts.partition_point(|p| p.end() <= from);
        parts.iter().skip(first).find_map(|p| {
            let o = p.matches(filter)?.match_from(p.of_lane(&(from.max(p.lane)..p.end())).start)?;
            (o < p.own.end).then(|| p.lane + (o - p.own.start))
        })
    }

    /// The lane's last item before `to` that matches, in the lane's numbering.
    pub fn match_before(&self, filter: &LaneFilter, to: u64) -> Option<u64> {
        let Self::Items(parts) = self else { return None };
        let past = parts.partition_point(|p| p.lane < to);
        parts.iter().take(past).rev().find_map(|p| {
            let o = p.matches(filter)?.match_before(p.of_lane(&(p.lane..to.min(p.end()))).end)?;
            (o >= p.own.start).then(|| p.lane + (o - p.own.start))
        })
    }

    /// The start of the first matching stretch that starts after `t`, a tick of the track's clock as `t` is.
    pub fn stretch_after(&self, filter: &LaneFilter, t: Tick) -> Option<Tick> {
        let Self::Time(parts) = self else { return None };
        parts.iter().filter(|p| p.shown.end() > t).find_map(|p| {
            let m = p.matches(filter)?;
            let (from, to) = p.own();
            let mut at = from.max(p.to_run(t.0));
            // the one `t` lies in started before it: the next one is the stop
            loop {
                let s = m.match_from(Tick(at)).filter(|s| s.start().0 < to)?;
                let start = p.to_track(s.start().0.max(from));
                if start > t.0 {
                    return Some(Tick(start));
                }
                at = s.end().0;
            }
        })
    }

    /// The start of the last matching stretch that starts before `t`, a tick of the track's clock as `t` is.
    pub fn stretch_before(&self, filter: &LaneFilter, t: Tick) -> Option<Tick> {
        let Self::Time(parts) = self else { return None };
        parts.iter().rev().filter(|p| p.shown.start() < t).find_map(|p| {
            let m = p.matches(filter)?;
            let (from, to) = p.own();
            let s = m.match_before(Tick(p.to_run(t.0).min(to))).filter(|s| s.end().0 > from)?;
            let start = p.to_track(s.start().0.max(from));
            (start < t.0).then_some(Tick(start))
        })
    }

    /// The stretches of a lane of a value over time that are dimmed along `axis`, in order: the track counts `clock`,
    /// drawn through `map` where the axis counts another. Empty where the lane is not of that form.
    ///
    /// Exact to a point: a point that holds a matching tick is left as it is. The cost goes by the points of the axis
    /// and by what changes between them, never by the stretches a point holds.
    pub fn shades(&self, filter: &LaneFilter, axis: &TimeAxis, (clock, map): (&Clock, Option<LaneMap<'_>>)) -> Vec<Shade> {
        let Self::Time(parts) = self else { return Vec::new() };
        let Ok(place) = Place::new(axis, clock, map) else {
            return Vec::new();
        };
        let through = map.map(|m| (m.axis_clock, LayerPlace::new(Arc::new(m.map.clone()))));
        let on = On { axis, clock, through, place };
        let mut out = Shades::default();
        for p in parts {
            on.part(p, p.matches(filter), &mut out);
        }
        out.spans
    }
}

/// A lane of a value over time on its axis.
struct On<'a> {
    axis: &'a TimeAxis,
    clock: &'a Clock,
    /// The axis' clock and the way back from it, for a track on another.
    through: Option<(&'a Clock, LayerPlace)>,
    place: Place<'a>,
}

impl On<'_> {
    /// The first tick of the track's clock at or after point `px` along the axis.
    fn tick(&self, px: f64) -> Option<i64> {
        let (anchor, offset) = (self.axis.anchor(), self.axis.offset_at(px));
        match &self.through {
            None => anchor.tick_at(self.clock, offset, Rounding::Ceil).map(|t| t.0),
            Some((axis_clock, back)) => anchor.tick_at(axis_clock, offset, Rounding::Ceil).map(|t| back.from_track(t.0)),
        }
    }

    /// Where tick `t` lies along the axis, held to it.
    fn along(&self, t: i64) -> Option<f64> {
        let x = self.place.along(self.axis, Tick(t));
        x.is_finite().then(|| x.clamp(0.0, self.axis.len_px()))
    }

    /// Adds what `matches` says of `p` along the axis.
    fn part(&self, p: &TimePart, matches: Option<&SpanMatches>, out: &mut Shades) {
        let (Some(from), Some(to)) = (self.along(p.shown.start().0), self.along(p.shown.end().0)) else {
            return;
        };
        let mut x = from;
        while x < to {
            let next = (x.floor() + 1.0).min(to);
            let Some(m) = matches else {
                return out.push(x, to, Verdict::NotJudged);
            };
            let (verdict, until) = self.look(p, m, (x, next));
            let reach = until.and_then(|t| self.along(p.to_track(t)));
            // a match keeps the whole of its last point, what is dimmed gives that point up
            let end = reach.map_or(next, |at| if verdict == Verdict::Match { at.ceil() } else { at.floor() });
            let end = end.max(next).min(to);
            out.push(x, end, verdict);
            x = end;
        }
    }

    /// The verdict of the point `x..next` of `p`, and the tick of the run's clock it holds to at least, where that is
    /// known to lie past it.
    fn look(&self, p: &TimePart, m: &SpanMatches, (x, next): (f64, f64)) -> (Verdict, Option<i64>) {
        let (own, past) = p.own();
        let (Some(a), Some(b)) = (self.tick(x), self.tick(next)) else {
            return (Verdict::NotJudged, None);
        };
        let a = p.to_run(a).clamp(own, past);
        let b = p.to_run(b).clamp(a, past).max(a.saturating_add(1));
        let found = m.match_from(Tick(a));
        if let Some(f) = found.filter(|f| f.start().0 < b) {
            return (Verdict::Match, Some(f.end().0));
        }
        let quiet = found.map_or(past, |f| f.start().0.min(past)).max(b);
        let gap = TickSpan::new(Tick(a), Tick(quiet)).and_then(|s| m.not_judged_from(Tick(a), s));
        match gap {
            Some(g) if g.start().0 < b => (Verdict::NotJudged, Some(g.end().0)),
            Some(g) => (Verdict::NoMatch, Some(g.start().0)),
            None => (Verdict::NoMatch, Some(quiet)),
        }
    }
}

/// The stretches found so far, with room made for each match.
#[derive(Default)]
struct Shades {
    spans: Vec<Shade>,
    /// Up to where a match before reaches at its least width.
    lit: f64,
}

impl Shades {
    /// Adds what lies at `from..to`, after everything before it.
    fn push(&mut self, from: f64, to: f64, verdict: Verdict) {
        if verdict == Verdict::Match {
            let grow = (MATCH_MIN_PX - (to - from)).max(0.0) / 2.0;
            self.lit = to + grow;
            while let Some(l) = self.spans.last_mut() {
                l.along1 = l.along1.min(from - grow);
                if l.along0 < l.along1 {
                    break;
                }
                self.spans.pop();
            }
            return;
        }
        let from = from.max(self.lit);
        match self.spans.last_mut() {
            _ if from >= to => {}
            Some(l) if l.verdict == verdict && l.along1 >= from => l.along1 = to,
            _ => self.spans.push(Shade { along0: from, along1: to, verdict }),
        }
    }
}
