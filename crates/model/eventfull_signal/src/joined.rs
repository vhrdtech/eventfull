//! Several signals of one clock as one: [joined].

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;

use eventfull_time::{ClockKey, ClockMap, Tick, TickSpan, Ticks};
use exact_units::{Count, Index};

use crate::bits::Place;
use crate::columns::ColumnsBuf;
use crate::facts::known_part;
use crate::mapped::Mapped;
use crate::next::{self, NOTHING, Next};
use crate::planes::ChangesBuf;
use crate::window::{Turn, Window};
use crate::{
    Alphabet, Edge, FIRST, Fact, FactBuf, Facts, GapCause, LevelsBuf, ReadError, Repeats, SIGNAL_WIDTH_MAX, SignalCursor, SignalInfo,
    SignalRead, Step, Steps, Wire, search,
};

/// The changes from which on a fact of a joined signal is full, but for those of its last tick.
const BATCH: usize = 4096;

/// Why signals can't be joined.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum JoinError {
    /// There is none to join.
    Nothing,
    /// Two parts count different clocks: [joined_mapped] takes the maps between them.
    Clocks {
        /// The clock of part 0, or the one to join onto.
        expected: ClockKey,
        /// The other clock.
        got: ClockKey,
        /// The part that counts it.
        part: Index<Wire, u32>,
    },
    /// A map leads to another clock than the one joined onto.
    MapOnto {
        /// The clock joined onto.
        expected: ClockKey,
        /// Where the map leads.
        got: ClockKey,
    },
    /// The map of a part goes one way only, so it may turn the order of changes round.
    OneWay {
        /// The clock mapped from.
        from: ClockKey,
    },
    /// Together they have more wires than a signal may.
    TooWide {
        /// The wires of all parts.
        wires: Count<Wire, u64>,
    },
}

impl fmt::Display for JoinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Nothing => f.write_str("no signal to join"),
            Self::Clocks { expected, got, part } => write!(
                f,
                "part {} counts clock {:x}, not {:x}: a map between them is needed",
                part.get(),
                got.0,
                expected.0
            ),
            Self::MapOnto { expected, got } => write!(f, "a map leads to clock {:x}, not to {:x}", got.0, expected.0),
            Self::OneWay { from } => write!(f, "the map from clock {:x} goes one way only", from.0),
            Self::TooWide { wires } => write!(f, "{} wires together, more than {}", wires.get(), SIGNAL_WIDTH_MAX.get()),
        }
    }
}

impl Error for JoinError {}

/// Several signals of one clock as one, part 0 on the lowest wires.
///
/// A gap in any part is a gap of all, and it is known as far as the least known of them. It has the widest alphabet and
/// the largest `early` of its parts. A signal of a single part is that part.
pub fn joined(parts: &[Arc<dyn SignalRead>]) -> Result<Arc<dyn SignalRead>, JoinError> {
    let Some((first, rest)) = parts.split_first() else {
        return Err(JoinError::Nothing);
    };
    if rest.is_empty() {
        return Ok(Arc::clone(first));
    }
    let clock = first.info().clock;
    for (i, part) in rest.iter().enumerate() {
        let got = part.info().clock;
        if got != clock {
            return Err(JoinError::Clocks { expected: clock, got, part: Index::new(i as u32 + 1) });
        }
    }
    Ok(Arc::new(Joined::new(parts.to_vec())?))
}

/// Several signals as one on clock `onto`, each through the map handed in; part 0 on the lowest wires.
///
/// Ticks are rounded down, so changes of a part that land on one tick are settled there. A part is not known where its
/// map says no time for it. A part of clock `onto` takes a map too, one of no offset.
pub fn joined_mapped(parts: &[(Arc<dyn SignalRead>, ClockMap)], onto: ClockKey) -> Result<Arc<dyn SignalRead>, JoinError> {
    let mut mapped: Vec<Arc<dyn SignalRead>> = Vec::with_capacity(parts.len());
    for (i, (part, map)) in parts.iter().enumerate() {
        let (from, clock) = (map.from(), part.info().clock);
        if clock != from {
            return Err(JoinError::Clocks { expected: from, got: clock, part: Index::new(i as u32) });
        }
        if map.to() != onto {
            return Err(JoinError::MapOnto { expected: onto, got: map.to() });
        }
        if map.is_one_way() {
            return Err(JoinError::OneWay { from });
        }
        mapped.push(Arc::new(Mapped::new(Arc::clone(part), map.clone())));
    }
    joined(&mapped)
}

/// A part and its wires' place in the joined signal.
struct Part {
    signal: Arc<dyn SignalRead>,
    place: Place,
}

/// Signals of one clock as one.
pub(crate) struct Joined {
    info: SignalInfo,
    parts: Vec<Part>,
    known_to: Tick,
    is_ended: bool,
}

impl Joined {
    /// `signals`, at least one, all of one clock.
    pub(crate) fn new(signals: Vec<Arc<dyn SignalRead>>) -> Result<Self, JoinError> {
        let wires: u64 = signals.iter().map(|s| u64::from(s.info().width.get())).sum();
        let width = u32::try_from(wires).ok().filter(|w| *w <= SIGNAL_WIDTH_MAX.get());
        let (Some(width), Some(clock)) = (width, signals.first().map(|s| s.info().clock)) else {
            return Err(JoinError::TooWide { wires: Count::new(wires) });
        };
        let known_to = signals.iter().map(|s| s.known_to()).min().unwrap_or(FIRST);
        let info = SignalInfo {
            width: Count::new(width),
            alphabet: signals.iter().map(|s| s.info().alphabet).max().unwrap_or(Alphabet::Two),
            clock,
            early: signals.iter().map(|s| s.info().early).max().unwrap_or(Ticks(0)),
        };
        // over where the first of its parts to end is
        let is_ended = signals.iter().any(|s| s.is_ended() && s.known_to() == known_to);
        let mut from = 0;
        let parts = signals.into_iter().map(|signal| {
            let place = Place::new(from, signal.info().width.get(), width);
            from += signal.info().width.get();
            Part { signal, place }
        });
        Ok(Self { info, parts: parts.collect(), known_to, is_ended })
    }

    /// The gap that holds or touches `gap`, with every gap of a part that touches it.
    fn whole_gap(&self, mut gap: TickSpan) -> Result<TickSpan, ReadError> {
        loop {
            let before = gap;
            for part in &self.parts {
                for at in [gap.start().0.checked_sub(1), Some(gap.end().0)].into_iter().flatten() {
                    if let Some(found) = search::gap_at(&*part.signal, Tick(at))? {
                        gap = gap.hull(found);
                    }
                }
            }
            if gap == before {
                let end = gap.end().min(self.known_to);
                return Ok(TickSpan::new(gap.start().min(end), end).unwrap_or(gap));
            }
        }
    }

    /// The nearest edge of any part, as `edge_of` finds it: the earliest for `is_next`, else the latest.
    fn nearest(
        &self,
        looked_to: Tick,
        is_next: bool,
        edge_of: impl Fn(&dyn SignalRead) -> Result<Edge, ReadError>,
    ) -> Result<Edge, ReadError> {
        let is_nearer = |a: Tick, b: Tick| if is_next { a < b } else { a > b };
        let (mut change, mut gap): (Option<Tick>, Option<(Tick, TickSpan)>) = (None, None);
        for part in &self.parts {
            match edge_of(&*part.signal)? {
                Edge::Change(t) if change.is_none_or(|c| is_nearer(t, c)) => change = Some(t),
                Edge::Gap(span) => {
                    let reach = if is_next { span.start() } else { span.end() };
                    if gap.is_none_or(|(g, _)| is_nearer(reach, g)) {
                        gap = Some((reach, span));
                    }
                }
                Edge::Change(_) | Edge::None { .. } => {}
            }
        }
        // a change at the tick where a gap begins or ends is part of what the gap hides
        match (change, gap) {
            (Some(c), Some((g, _))) if is_nearer(c, g) => Ok(Edge::Change(c)),
            (_, Some((_, span))) => self.whole_gap(span).map(Edge::Gap),
            (Some(c), None) => Ok(Edge::Change(c)),
            (None, None) => Ok(Edge::None { looked_to }),
        }
    }
}

impl SignalRead for Joined {
    fn info(&self) -> &SignalInfo {
        &self.info
    }

    fn known_to(&self) -> Tick {
        self.known_to
    }

    fn is_ended(&self) -> bool {
        self.is_ended
    }

    fn changes(&self, range: TickSpan, repeats: Repeats) -> Result<Box<dyn SignalCursor + '_>, ReadError> {
        let part = known_part(self, range);
        let facts = Merge::new(self, part, repeats)?;
        Ok(Box::new(Steps::new(self, range, repeats, facts)))
    }

    fn next_change(&self, after: Tick) -> Result<Edge, ReadError> {
        if after >= self.known_to {
            return Ok(Edge::None { looked_to: self.known_to });
        }
        let found = self.nearest(self.known_to, true, |s| s.next_change(after))?;
        // a part known further may change where the joined signal is not known yet
        Ok(match found {
            Edge::Change(t) if t >= self.known_to => Edge::None { looked_to: self.known_to },
            Edge::Gap(span) if span.start() >= self.known_to => Edge::None { looked_to: self.known_to },
            found => found,
        })
    }

    fn prev_change(&self, before: Tick) -> Result<Edge, ReadError> {
        let before = before.min(self.known_to);
        self.nearest(FIRST, false, |s| s.prev_change(before))
    }

    fn columns(&self, bounds: &[Tick], out: &mut ColumnsBuf) -> Result<(), ReadError> {
        // no part tells more than the least known of them
        let known: Vec<Tick> = bounds.iter().map(|b| (*b).min(self.known_to)).collect();
        out.begin_join(&self.info, bounds.len().saturating_sub(1));
        let mut of_part = ColumnsBuf::default();
        for part in &self.parts {
            part.signal.columns(&known, &mut of_part)?;
            out.join(&of_part, &part.place);
        }
        out.end_join(bounds, self.known_to);
        Ok(())
    }

    fn picked(&self, wires: &[Index<Wire, u32>]) -> Option<Arc<dyn SignalRead>> {
        crate::picked::of_joined(self.parts.iter().map(|p| (&p.signal, p.place)), wires)
    }
}

/// What a part does next.
#[derive(Debug, Clone, Copy)]
enum Head {
    /// The change at this place of the batch.
    Change(usize),
    /// A gap up to this tick, the levels behind it held in the part's `then` where they are stated.
    Gap { end: Tick, cause: GapCause, is_stated: bool },
    /// Nothing more in the range.
    End,
}

/// One part as it is merged.
struct Reading<'s> {
    cursor: Box<dyn SignalCursor + 's>,
    place: Place,
    batch: ChangesBuf,
    then: LevelsBuf,
    head: Head,
    /// Changes given at the tick of the last one
    round: u32,
    /// Whether its levels are known: it is in no gap
    is_known: bool,
}

/// The parts' steps merged into facts.
struct Merge<'s> {
    parts: Vec<Reading<'s>>,
    next: Next,
    /// The part whose cursor is asked before anything else
    due: Option<usize>,
    /// The parts whose first step was taken
    begun: usize,
    /// A gap told of whose end was not, up to where it reaches
    open: Option<Tick>,
    /// The tick and the round of the last change appended
    last: Option<u128>,
    limit: Tick,
    /// The levels of all parts
    level: LevelsBuf,
    /// Whether `level` has nothing on the planes above `value`
    is_clean: bool,
    is_begun: bool,
    is_all: bool,
    /// Whether changes are merged by windows: the levels are one word, and the order within a tick does not matter
    is_windowed: bool,
    window: Window,
}

impl<'s> Merge<'s> {
    fn new(joined: &'s Joined, range: Option<TickSpan>, repeats: Repeats) -> Result<Self, ReadError> {
        let is_all = repeats == Repeats::All;
        let words = joined.info.words();
        let mut parts = Vec::new();
        if let Some(range) = range {
            for part in &joined.parts {
                parts.push(Reading {
                    cursor: part.signal.changes(range, repeats)?,
                    place: part.place,
                    batch: ChangesBuf::new(part.signal.info().words()),
                    then: LevelsBuf::zeros(part.signal.info().words()),
                    head: Head::End,
                    round: 0,
                    is_known: false,
                });
            }
        }
        Ok(Self {
            next: Next::new(parts.len()),
            due: None,
            begun: 0,
            open: None,
            last: None,
            limit: range.map_or(FIRST, |r| r.end()),
            level: LevelsBuf::zeros(words),
            is_clean: true,
            is_begun: range.is_none(),
            is_all,
            is_windowed: words == 1 && !is_all,
            window: Window::default(),
            parts,
        })
    }

    /// Take each part's first step and the one after it.
    fn begin(&mut self, into: &mut FactBuf) -> Result<Fact, ReadError> {
        while let Some(part) = self.parts.get_mut(self.begun) {
            if let Step::Start { level, .. } = part.cursor.next()? {
                part.is_known = level.is_some();
                if let Some(level) = level {
                    part.place.put(level, &mut self.level);
                }
            }
            self.due = Some(self.begun);
            self.begun += 1;
            self.refill()?;
        }
        self.refill()?;
        self.is_begun = true;
        self.is_clean = is_clean(&self.level);
        if self.parts.iter().all(|p| p.is_known) {
            into.level.set(self.level.levels());
            return Ok(Fact::Before);
        }
        Ok(self.gap(into))
    }

    /// Ask the part whose batch is used up for its next step.
    fn refill(&mut self) -> Result<(), ReadError> {
        let Some(due) = self.due else { return Ok(()) };
        let Some(part) = self.parts.get_mut(due) else { return Ok(()) };
        let key = match part.cursor.next()? {
            Step::Start { .. } | Step::Held(_) | Step::End(_) => {
                part.head = Head::End;
                NOTHING
            }
            Step::Changes(changes) => {
                part.batch.clear();
                part.batch.extend(changes);
                part.head = Head::Change(0);
                part.round = 1;
                changes.ticks.first().map_or(NOTHING, |t| next::key(*t, 1, due))
            }
            Step::Gap { span, cause, then } => {
                if let Some(then) = then {
                    part.then.set(then);
                }
                part.head = Head::Gap { end: span.end(), cause, is_stated: then.is_some() };
                next::key(span.start().0, 0, due)
            }
        };
        self.next.set(due, key);
        self.due = None;
        Ok(())
    }

    /// Go behind the change at `at` of part `index`: its next one, or its cursor is due.
    #[inline]
    fn advance(&mut self, index: usize, at: usize, tick: i64) {
        let Some(part) = self.parts.get_mut(index) else { return };
        let ticks = part.batch.ticks();
        if let Some(next) = ticks.get(at + 1) {
            part.round = if self.is_all && *next == tick { part.round + 1 } else { 1 };
            part.head = Head::Change(at + 1);
            self.next.set(index, next::key(*next, part.round, index));
        } else {
            self.due = Some(index);
        }
    }

    /// The gap that begins with the next event, or one told of in part, with every gap that touches it.
    ///
    /// It never fails halfway: a part whose data is away ends the fact, and the next one goes on with the gap.
    fn gap(&mut self, into: &mut FactBuf) -> Fact {
        self.last = None;
        let least = self.next.least();
        let begins = if least == NOTHING { self.limit } else { Tick(next::tick_of(least)) };
        let start = self.open.take().unwrap_or(begins);
        let mut end = start;
        let mut cause = None;
        loop {
            let least = self.next.least();
            let Some(tick) = (least != NOTHING).then(|| Tick(next::tick_of(least))) else {
                break;
            };
            let index = next::part_of(least);
            let Some(head) = self.parts.get(index).map(|p| p.head) else { break };
            match head {
                Head::Gap { end: to, cause: why, is_stated } if tick <= end => {
                    end = end.max(to);
                    cause = cause.or(Some(why));
                    self.enter(index, is_stated);
                }
                Head::Change(at) if tick < end => {
                    self.apply(index, at);
                    self.advance(index, at, tick.0);
                }
                _ => break,
            }
            if self.refill().is_err() {
                // the error comes again at the next call
                break;
            }
        }
        let is_stated = self.due.is_none() && self.parts.iter().all(|p| p.is_known) && end < self.limit;
        if is_stated {
            self.is_clean = is_clean(&self.level);
            into.level.set(self.level.levels());
        } else {
            self.open = Some(end);
        }
        Fact::Gap {
            span: TickSpan::new(start, end).expect("a gap ends at its start or later"),
            cause: cause.unwrap_or(GapCause::Lost),
            is_stated,
        }
    }

    /// Part `index` goes into its gap: its levels are those behind it, where they are stated.
    fn enter(&mut self, index: usize, is_stated: bool) {
        if let Some(part) = self.parts.get_mut(index) {
            part.is_known = is_stated;
            if is_stated {
                part.place.put(part.then.levels(), &mut self.level);
            }
        }
        self.due = Some(index);
    }

    /// Put the levels of change `at` of part `index`.
    fn apply(&mut self, index: usize, at: usize) {
        if let Some(part) = self.parts.get(index) {
            part.place.put(part.batch.levels(at), &mut self.level);
        }
    }

    /// Append the changes up to where the first part's batch ends or a gap begins, a bounded number; whether there are more
    /// of them.
    /// Those from `begun` on are of this fact.
    fn merge_window(&mut self, begun: usize, into: &mut FactBuf) -> bool {
        if !self.is_windowed || !self.is_clean || !into.changes.is_clean() {
            return false;
        }
        let part_max = Window::part_max(self.parts.len());
        let (mut to, mut is_cut) = (i64::MAX, false);
        for (index, part) in self.parts.iter().enumerate() {
            let (end, is_more) = match part.head {
                Head::Change(_) if !part.batch.is_clean() => return false,
                Head::Change(at) => {
                    let ticks = part.batch.ticks();
                    let cut = ticks.get(at + part_max);
                    (cut.or(ticks.last()).copied().unwrap_or(i64::MIN), cut.is_some())
                }
                Head::Gap { .. } => (self.next.tick(index), false),
                Head::End => continue,
            };
            if end < to {
                (to, is_cut) = (end, is_more);
            }
        }
        self.window.clear();
        for (index, part) in self.parts.iter_mut().enumerate() {
            let Head::Change(at) = part.head else { continue };
            let ticks = part.batch.ticks().get(at..).unwrap_or_default();
            let count = ticks.partition_point(|t| *t < to);
            let mut word = self.level.first_word();
            let turns = ticks.iter().take(count).zip(at..).map(|(tick, at)| {
                let before = word;
                word = part.place.in_word(part.batch.value(), at, before).unwrap_or(before);
                Turn { tick: *tick, bits: before ^ word }
            });
            self.window.push_part(turns);
            if let Some(next) = ticks.get(count).filter(|_| count > 0) {
                part.head = Head::Change(at + count);
                part.round = 1;
                self.next.set(index, next::key(*next, 1, index));
            }
        }
        let turns = self.window.merge();
        let word = into.changes.extend_turned(begun, turns, self.level.first_word());
        self.level.set_first_word(word);
        is_cut && !turns.is_empty()
    }

    /// Append changes until a gap, a full batch or a part whose data is away.
    fn merge(&mut self, into: &mut FactBuf) {
        let begun = into.changes.len();
        let full = begun + BATCH;
        if !self.is_all {
            // the changes of a tick are settled later; those of a round are one only where they are put together here
            self.last = None;
        }
        let mut is_refilled = true;
        loop {
            while is_refilled && into.changes.len() < full {
                is_refilled = self.merge_window(begun, into);
            }
            let least = self.next.least();
            let index = next::part_of(least);
            let Some(part) = self.parts.get(index).filter(|_| least != NOTHING) else {
                return;
            };
            let Head::Change(at) = part.head else { return };
            let tick = next::tick_of(least);
            // the tick and the round: what comes in the same one is one change
            let place = least >> 32;
            let is_same = self.last == Some(place);
            if !is_same && into.changes.len() >= full && into.changes.last_tick() != Some(tick) {
                return;
            }
            self.last = Some(place);
            if self.is_clean
                && part.batch.is_clean()
                && let Some(word) = part.place.in_word(part.batch.value(), at, self.level.first_word())
            {
                self.level.set_first_word(word);
                if is_same {
                    into.changes.set_last_word(word);
                } else {
                    into.changes.push_word(tick, word);
                }
            } else {
                self.apply(index, at);
                self.is_clean = is_clean(&self.level);
                if is_same {
                    into.changes.set_last(self.level.levels());
                } else {
                    into.changes.push(tick, self.level.levels());
                }
            }
            self.advance(index, at, tick);
            if self.due.is_some() {
                if self.refill().is_err() {
                    // the error comes again at the next call, behind what was merged
                    return;
                }
                is_refilled = true;
            }
        }
    }
}

/// Whether only the plane `value` of `level` is used.
fn is_clean(level: &LevelsBuf) -> bool {
    let levels = level.levels();
    levels.other.is_none() && levels.strength.is_none()
}

impl Facts for Merge<'_> {
    fn next(&mut self, into: &mut FactBuf) -> Result<Fact, ReadError> {
        if !self.is_begun {
            return self.begin(into);
        }
        self.refill()?;
        if let Some(end) = self.open {
            let is_over = end >= self.limit || self.parts.iter().any(|p| !p.is_known);
            return Ok(if is_over { Fact::Done } else { self.gap(into) });
        }
        let least = self.next.least();
        let head = self.parts.get(next::part_of(least)).map(|p| p.head);
        Ok(match head.filter(|_| least != NOTHING) {
            Some(Head::Gap { .. }) => self.gap(into),
            Some(Head::Change(_)) => {
                self.merge(into);
                Fact::Changes
            }
            Some(Head::End) | None => Fact::Done,
        })
    }
}
