//! A signal on another clock: [Mapped].

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;

use eventfull_time::{ClockMap, MapSegment, Ratio64, Rounding, Tick, TickSpan, Ticks};
use exact_units::Index;

use crate::columns::{self, ColumnsBuf};
use crate::facts::known_part;
use crate::picked::pick;
use crate::{FIRST, Fact, FactBuf, Facts, GapCause, LAST, ReadError, Repeats, SignalCursor, SignalInfo, SignalRead, Step, Steps, Wire};

/// A signal through a two-way map onto another clock, its ticks rounded down.
pub(crate) struct Mapped {
    signal: Arc<dyn SignalRead>,
    map: ClockMap,
    info: SignalInfo,
    known_to: Tick,
}

/// Where `segment` puts `tick`, rounded by `rounding`; the last tick there is where that lies past it.
fn image(segment: &MapSegment, tick: Tick, rounding: Rounding) -> Tick {
    // a segment's own start has an image, so none is past the last tick
    segment.map_line(tick, rounding).unwrap_or(LAST)
}

/// The first source tick of `segment` that lands on `target` or later, its end where none does.
fn first_onto(segment: &MapSegment, target: Tick) -> Tick {
    let (mut low, mut high) = (segment.a0(), segment.a1().unwrap_or(LAST));
    while low < high {
        // half way, without passing i64
        let middle = Tick(low.0 + (i128::from(high.0) - i128::from(low.0)).div_euclid(2) as i64);
        if image(segment, middle, Rounding::Floor) >= target {
            high = middle;
        } else {
            low = Tick(middle.0 + 1);
        }
    }
    low
}

/// Whether segment `at` begins at the source tick where the one before it ends.
fn follows(segments: &[MapSegment], at: usize) -> bool {
    let before = at.checked_sub(1).and_then(|i| segments.get(i));
    before.is_some_and(|b| b.a1().is_some() && b.a1() == segments.get(at).map(|s| s.a0()))
}

/// The time `early` of the source, on the target: by the steepest segment, rounded up.
fn stretched(early: Ticks, map: &ClockMap) -> Ticks {
    let steepest: Option<Ratio64> = map.segments().iter().map(|s| s.slope()).max();
    let Some((num, den)) = steepest.map(|s| s.parts()) else {
        return early;
    };
    let whole = i128::from(early.0).saturating_mul(i128::from(num));
    let up = whole.div_euclid(i128::from(den)) + i128::from(whole.rem_euclid(i128::from(den)) != 0);
    Ticks(i64::try_from(up).unwrap_or(i64::MAX))
}

/// Up to where a signal known to `source` is known on the target clock.
fn known_onto(map: &ClockMap, source: Tick, is_ended: bool) -> Tick {
    let segments = map.segments();
    match segments.iter().find(|s| s.a1().is_none_or(|a1| a1 > source)) {
        // what comes later lands at the segment's start or behind it
        Some(s) if source < s.a0() => s.b0(),
        Some(s) => image(s, source, if is_ended { Rounding::Ceil } else { Rounding::Floor }),
        None => segments.last().and_then(|s| Some(image(s, s.a1()?, Rounding::Ceil))).unwrap_or(FIRST),
    }
}

impl Mapped {
    /// `signal` through `map`, a two-way map from its clock.
    pub(crate) fn new(signal: Arc<dyn SignalRead>, map: ClockMap) -> Self {
        let info = SignalInfo {
            clock: map.to(),
            early: stretched(signal.info().early, &map),
            ..*signal.info()
        };
        let known_to = known_onto(&map, signal.known_to(), signal.is_ended());
        Self { signal, map, info, known_to }
    }

    /// `bounds` on the source clock, where columns there hold just the changes of those here: one segment that loses
    /// no tick, and columns no narrower than a source tick.
    fn source_bounds(&self, bounds: &[Tick]) -> Option<Vec<Tick>> {
        let [segment] = self.map.segments() else { return None };
        let (num, den) = segment.slope().parts();
        let (first, last) = (bounds.first()?, bounds.last()?);
        if num < den || *first <= segment.b0() || *last > self.known_to {
            return None;
        }
        let onto: Vec<Tick> = bounds.iter().map(|b| first_onto(segment, *b)).collect();
        onto.is_sorted_by(|a, b| a < b).then_some(onto)
    }

    /// Whether the tick before `at` may hold a gap that ends in it: one of several source ticks, or where a hole is.
    fn may_hide(&self, at: Tick) -> bool {
        let segments = self.map.segments();
        let Some(before) = at.0.checked_sub(1).map(Tick) else {
            return false;
        };
        let last = segments.partition_point(|s| s.b0() <= before).checked_sub(1);
        last.and_then(|i| Some((i, segments.get(i)?))).is_some_and(|(i, segment)| {
            let (num, den) = segment.slope().parts();
            num < den || (i > 0 && segment.b0() == before)
        })
    }

    /// Why the signal is not known at the tick before `at`; None where it is known there.
    fn hidden_before(&self, at: Tick) -> Result<Option<GapCause>, ReadError> {
        let range = TickSpan::new(Tick(at.0.saturating_sub(1)), at).unwrap_or(TickSpan::instant(at));
        let mut steps = Steps::new(self, range, Repeats::Last, MappedFacts::new(self, Some(range), Repeats::Last));
        let mut hidden = None;
        loop {
            match steps.next()? {
                Step::Gap { span, cause, .. } => hidden = (!span.is_instant()).then_some(cause),
                Step::Held(_) | Step::End(_) => return Ok(hidden),
                Step::Start { .. } | Step::Changes(_) => {}
            }
        }
    }
}

impl SignalRead for Mapped {
    fn info(&self) -> &SignalInfo {
        &self.info
    }

    fn known_to(&self) -> Tick {
        self.known_to
    }

    fn is_ended(&self) -> bool {
        self.signal.is_ended()
    }

    fn changes(&self, range: TickSpan, repeats: Repeats) -> Result<Box<dyn SignalCursor + '_>, ReadError> {
        let known = known_part(self, range);
        let mut facts = MappedFacts::new(self, known, repeats);
        if known.is_some() && facts.open.is_none() && self.may_hide(range.start()) {
            facts.open = self.hidden_before(range.start())?.map(|cause| Open::cut(range.start(), cause));
        }
        Ok(Box::new(Steps::new(self, range, repeats, facts)))
    }

    fn columns(&self, bounds: &[Tick], out: &mut ColumnsBuf) -> Result<(), ReadError> {
        match self.source_bounds(bounds) {
            Some(onto) => self.signal.columns(&onto, out),
            None => columns::by_changes(self, bounds, out),
        }
    }

    fn picked(&self, wires: &[Index<Wire, u32>]) -> Option<Arc<dyn SignalRead>> {
        let picked = pick(Arc::clone(&self.signal), wires).ok()?;
        Some(Arc::new(Self::new(picked, self.map.clone())))
    }
}

/// A gap whose end was not met yet.
#[derive(Debug, Clone, Copy)]
struct Open {
    start: Tick,
    cause: GapCause,
    /// It ends here at the earliest: a gap within one tick hides that tick
    end_min: Tick,
}

impl Open {
    /// A gap from `start` on that hides a tick at least.
    fn from(start: Tick, cause: GapCause) -> Self {
        Self { start, cause, end_min: Tick(start.0.saturating_add(1)) }
    }

    /// A gap that began before `start`, where the range cuts it: it may end right there.
    fn cut(start: Tick, cause: GapCause) -> Self {
        Self { start, cause, end_min: start }
    }
}

/// The steps of a signal, segment by segment of its map, as facts on the target clock.
struct MappedFacts<'s> {
    signal: &'s dyn SignalRead,
    segments: &'s [MapSegment],
    repeats: Repeats,
    start: Tick,
    limit: Tick,
    /// The segment read, or read next
    at: usize,
    cursor: Option<Box<dyn SignalCursor + 's>>,
    open: Option<Open>,
    /// Whether a fact was told
    is_told: bool,
    is_done: bool,
}

/// What a step came to.
enum Turn {
    Tell(Fact),
    /// Nothing to tell
    On,
    /// The segment is read
    Over,
}

impl<'s> MappedFacts<'s> {
    fn new(mapped: &'s Mapped, range: Option<TickSpan>, repeats: Repeats) -> Self {
        let segments = mapped.map.segments();
        let (start, limit) = range.map_or((LAST, FIRST), |r| (r.start(), r.end()));
        let mut facts = Self {
            signal: &*mapped.signal,
            segments,
            repeats,
            start,
            limit,
            at: 0,
            cursor: None,
            open: None,
            is_told: false,
            is_done: range.is_none(),
        };
        // the last segment that begins at or before the range
        let unmapped = Some(Open::cut(start, GapCause::NotMapped));
        match segments.partition_point(|s| s.b0() <= start).checked_sub(1) {
            None => facts.open = unmapped,
            Some(at) => {
                facts.at = at;
                let is_past = facts.hole_behind(at).is_some_and(|hole| hole < start);
                let is_first = segments.get(at).is_some_and(|s| s.b0() == start) && !follows(segments, at);
                // the hole before it may have no width: then the segment before tells of the tick before
                let before = at.checked_sub(1).filter(|before| is_first && facts.hole_behind(*before) == Some(start));
                if let Some(before) = before {
                    facts.at = before;
                } else if is_past {
                    facts.at += 1;
                }
                if is_past || (is_first && before.is_none()) {
                    facts.open = unmapped;
                }
            }
        }
        facts
    }

    /// The first target tick behind segment `at` that no source tick maps to; None where the next goes on from it.
    fn hole_behind(&self, at: usize) -> Option<Tick> {
        let segment = self.segments.get(at)?;
        let end = image(segment, segment.a1()?, Rounding::Ceil);
        match self.segments.get(at + 1) {
            Some(_) if follows(self.segments, at + 1) => None,
            Some(next) => Some(end.min(next.b0())),
            None => Some(end),
        }
    }

    /// Where the range starts in `segment`: a tick behind the source's last may land in it, but is not known.
    fn source_start(&self, segment: &MapSegment) -> Tick {
        first_onto(segment, self.start).min(self.signal.known_to().max(segment.a0()))
    }

    /// Begin to read segment `at`; false where none is left in the range.
    fn enter(&mut self) -> Result<bool, ReadError> {
        let Some(segment) = self.segments.get(self.at).filter(|s| s.b0() < self.limit || s.b0() <= self.start) else {
            return Ok(false);
        };
        let from = self.source_start(segment);
        let to = first_onto(segment, self.limit).max(from);
        self.cursor = Some(self.signal.changes(TickSpan::new(from, to).unwrap_or(TickSpan::instant(from)), self.repeats)?);
        Ok(true)
    }

    /// Take one step of the segment's cursor.
    fn step(&mut self, into: &mut FactBuf) -> Result<Turn, ReadError> {
        let (Some(cursor), Some(segment)) = (&mut self.cursor, self.segments.get(self.at)) else {
            return Ok(Turn::Over);
        };
        Ok(match cursor.next()? {
            Step::Start { level: None, .. } => Turn::On,
            Step::Start { level: Some(level), .. } => match self.open.take() {
                Some(open) => {
                    into.level.set(level);
                    let end = open.end_min.max(segment.b0());
                    Turn::Tell(self.gap(open, end, true))
                }
                None if !self.is_told => {
                    into.level.set(level);
                    Turn::Tell(Fact::Before)
                }
                // the segment goes on where the one before it ended
                None => Turn::On,
            },
            Step::Changes(changes) => {
                push_mapped(segment, changes, into);
                Turn::Tell(Fact::Changes)
            }
            Step::Gap { span, cause, then } => {
                // a gap that is told of already goes on; one that only the range cuts is named by what is there
                // one from the segment's first tick on goes on with the hole before it
                let is_behind_hole = span.start() == segment.a0() && !follows(self.segments, self.at);
                let is_first = !self.is_told && segment.b0() <= self.start && !span.is_instant();
                let open = match self.open.take() {
                    Some(open) if !is_first => open,
                    _ if self.is_told && is_behind_hole => Open::cut(segment.b0(), cause),
                    _ if self.is_told => Open::from(image(segment, span.start(), Rounding::Floor), cause),
                    _ => Open::cut(self.start, cause),
                };
                if let Some(level) = then {
                    into.level.set(level);
                    let end = open.end_min.max(image(segment, span.end(), Rounding::Floor));
                    Turn::Tell(self.gap(open, end, true))
                } else {
                    self.open = Some(open);
                    Turn::On
                }
            }
            Step::Held(_) | Step::End(_) => Turn::Over,
        })
    }

    /// The gap `open` up to `end`.
    fn gap(&self, open: Open, end: Tick, is_stated: bool) -> Fact {
        let start = open.start.min(self.limit);
        Fact::Gap {
            span: TickSpan::new(start, end.max(start)).unwrap_or(TickSpan::instant(start)),
            cause: open.cause,
            is_stated,
        }
    }

    /// A range of no source tick inside a gap was told of none: name it by the tick before.
    fn name_gap(&mut self) -> Result<(), ReadError> {
        let Some(segment) = self.segments.get(self.at).filter(|_| !self.is_told && self.open.is_none()) else {
            return Ok(());
        };
        let from = self.source_start(segment);
        let before = TickSpan::new(Tick(from.0.saturating_sub(1)), from).unwrap_or(TickSpan::instant(from));
        let mut steps = self.signal.changes(before, Repeats::Last)?;
        let mut cause = GapCause::NotStarted;
        loop {
            match steps.next()? {
                Step::Gap { cause: found, .. } => cause = found,
                Step::Held(_) | Step::End(_) => break,
                Step::Start { .. } | Step::Changes(_) => {}
            }
        }
        self.open = Some(Open::cut(self.start, cause));
        Ok(())
    }

    /// Go behind the segment read, whose end may be a hole of the map.
    fn leave(&mut self) {
        self.cursor = None;
        if self.open.is_none()
            && let Some(hole) = self.hole_behind(self.at).filter(|hole| *hole < self.limit)
        {
            self.open = Some(Open::from(hole.max(self.start), GapCause::NotMapped));
        }
        self.at += 1;
    }
}

/// Append `changes`, of ticks in `segment`, on the target clock.
fn push_mapped(segment: &MapSegment, changes: crate::Changes<'_>, into: &mut FactBuf) {
    let offset = (segment.slope().parts() == (1, 1)).then(|| segment.b0().0.wrapping_sub(segment.a0().0));
    for (tick, levels) in changes.iter() {
        let onto = match offset {
            // the image fits, so the sum does, whatever the offset alone does
            Some(offset) => tick.wrapping_add(offset),
            None => image(segment, Tick(tick), Rounding::Floor).0,
        };
        into.changes.push(onto, levels);
    }
}

impl Facts for MappedFacts<'_> {
    fn next(&mut self, into: &mut FactBuf) -> Result<Fact, ReadError> {
        while !self.is_done {
            if self.cursor.is_none() && !self.enter()? {
                self.is_done = true;
                if let Some(open) = self.open.take() {
                    return Ok(self.gap(open, self.limit, false));
                }
                break;
            }
            match self.step(into)? {
                Turn::Tell(fact) => {
                    self.is_told = true;
                    return Ok(fact);
                }
                Turn::On => {}
                Turn::Over => {
                    self.name_gap()?;
                    self.leave();
                }
            }
        }
        Ok(Fact::Done)
    }
}
