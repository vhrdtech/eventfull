//! From what a source holds to the steps of a read: [Facts] and [Steps].
//!
//! A source tells plain facts in time order and [Steps] keeps the promises of [SignalCursor] for it: gaps that touch
//! are one, the changes of a tick are settled and never split over batches, a level behind a gap is no change.

use eventfull_time::{Tick, TickSpan};

use crate::planes::ChangesBuf;
use crate::{GapCause, LevelsBuf, ReadError, Repeats, SignalCursor, SignalRead, Step};

/// What [Facts] write into.
#[derive(Debug, Default)]
pub struct FactBuf {
    /// The levels of a [Fact::Before] and of a stated [Fact::Gap].
    pub level: LevelsBuf,
    /// The changes of a [Fact::Changes], appended behind those already there.
    pub changes: ChangesBuf,
}

impl FactBuf {
    /// Buffers for a signal of `words` words a level ([SignalInfo::words](crate::SignalInfo::words)).
    pub fn new(words: usize) -> Self {
        Self { level: LevelsBuf::zeros(words), changes: ChangesBuf::new(words) }
    }
}

/// One fact of a signal over a range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fact {
    /// The first fact where the signal is known just before the range: its levels there are in [FactBuf::level].
    Before,
    /// Changes were appended, by their ticks, none before one told of already. Several at one tick, and ones to the
    /// levels before, are fine; those in the tick a gap begins at are hidden by it.
    Changes,
    /// The signal is not known over `span`. The first fact where it is not known just before the range, the span then
    /// from the range's start and empty where the signal is known from there on.
    Gap {
        /// The ticks not known.
        span: TickSpan,
        /// Why.
        cause: GapCause,
        /// Whether the levels at the end of the span, before any change there, are in [FactBuf::level]; else the gap
        /// goes on with the next fact, or to the end.
        is_stated: bool,
    },
    /// No more: the levels hold to the end of the range or of what is known.
    Done,
}

/// What a source tells of a signal over a range, in time order.
///
/// Facts lie in the range and before what is known. Each pull may stop where it likes.
pub trait Facts: Send {
    /// The next fact, its data in `into`.
    ///
    /// # Errors
    ///
    /// On an error nothing was appended, and the next call tries the same again.
    fn next(&mut self, into: &mut FactBuf) -> Result<Fact, ReadError>;
}

/// The part of `range` that is known of `signal`, as its [Facts] tell of it; None where the range starts past it.
///
/// The span may be empty: only the levels before it are to be told.
pub fn known_part(signal: &(impl SignalRead + ?Sized), range: TickSpan) -> Option<TickSpan> {
    TickSpan::new(range.start(), range.end().min(signal.known_to()))
}

/// A gap whose end is not known yet.
#[derive(Debug, Clone, Copy)]
struct OpenGap {
    start: Tick,
    end: Tick,
    cause: GapCause,
    is_stated: bool,
}

/// A step that the changes held wait behind.
#[derive(Debug, Clone, Copy)]
enum Head {
    Start { is_known: bool },
    Gap(OpenGap),
}

/// The cursor over a source's [Facts].
#[derive(Debug)]
pub struct Steps<F> {
    facts: F,
    into: FactBuf,
    repeats: Repeats,
    /// Where the known part of the range ends
    limit: Tick,
    /// The last step
    last: Step<'static>,
    /// Given before the changes held
    head: Option<Head>,
    /// The levels before the first change held; with a head, those it gives
    level: LevelsBuf,
    /// The changes given by the last step, let go at the next
    lent: usize,
    /// The changes held that are in order and apart, the last one still open to changes of its tick
    settled: usize,
    /// The gap behind the changes held, and the levels stated at its end
    gap: Option<OpenGap>,
    gap_level: LevelsBuf,
    is_started: bool,
    is_done: bool,
    position: Tick,
}

impl<F: Facts> Steps<F> {
    /// The steps of `signal` over `range`, whose facts over [known_part] of it `facts` tells.
    pub fn new(signal: &(impl SignalRead + ?Sized), range: TickSpan, repeats: Repeats, facts: F) -> Self {
        let words = signal.info().words();
        let limit = range.end().min(signal.known_to());
        let last = if signal.is_ended() || range.end() <= signal.known_to() {
            Step::End(limit)
        } else {
            Step::Held(limit)
        };
        Self {
            facts,
            into: FactBuf::new(words),
            repeats,
            limit,
            last,
            head: None,
            level: LevelsBuf::zeros(words),
            lent: 0,
            settled: 0,
            gap: None,
            gap_level: LevelsBuf::zeros(words),
            is_started: false,
            is_done: false,
            position: range.start(),
        }
    }

    /// Let the changes of the last step go.
    fn drop_lent(&mut self) {
        let lent = core::mem::take(&mut self.lent);
        if lent == 0 {
            return;
        }
        self.level.set(self.into.changes.levels(lent - 1));
        if lent == self.into.changes.len() {
            self.into.changes.clear();
        } else {
            self.into.changes.drop_first(lent);
        }
        self.settled -= lent;
    }

    /// Take the next fact in.
    fn pull(&mut self) -> Result<(), ReadError> {
        let fact = self.facts.next(&mut self.into)?;
        let was_started = core::mem::replace(&mut self.is_started, true);
        if !was_started {
            let is_known = fact == Fact::Before;
            if is_known {
                self.level.set(self.into.level.levels());
            }
            self.head = Some(Head::Start { is_known });
        }
        match fact {
            Fact::Before => debug_assert!(!was_started, "the levels before the range come first"),
            Fact::Changes => self.take_changes(),
            Fact::Gap { span, cause, is_stated } => {
                self.hide_from(span.start());
                self.settle_last();
                self.take_gap(OpenGap { start: span.start(), end: span.end(), cause, is_stated });
            }
            Fact::Done => {
                self.open_waiting();
                self.settle_last();
                self.is_done = true;
            }
        }
        Ok(())
    }

    /// The changes appended: those a gap before them hides go into the levels stated at its end.
    fn take_changes(&mut self) {
        if let Some(gap) = self.gap {
            debug_assert!(gap.is_stated, "changes come where the levels before them are known");
            let is_hidden = |t: &i64| match self.repeats {
                Repeats::Last => *t <= gap.end.0,
                Repeats::All => *t < gap.end.0,
            };
            let hidden = self.into.changes.ticks().iter().take_while(|t| is_hidden(t)).count();
            if let Some(last) = hidden.checked_sub(1) {
                self.gap_level.set(self.into.changes.levels(last));
                self.into.changes.drop_first(hidden);
            }
            // a gap that begins in the tick where this one ends would hide its changes and be one with it
            if self.into.changes.last_tick().is_none_or(|last| last <= gap.end.0) {
                return;
            }
            self.close_gap();
        }
        self.settle();
    }

    /// The changes held behind an open gap, all at its end, are to be told.
    fn open_waiting(&mut self) {
        if self.gap.is_some() && !self.into.changes.is_empty() && self.settled == 0 {
            self.close_gap();
            self.settle();
        }
    }

    /// A gap begins at `start`: what its first tick settles at is not known, so changes there are hidden.
    fn hide_from(&mut self, start: Tick) {
        if self.gap.is_some_and(|gap| start > gap.end) {
            self.open_waiting();
        }
        let hidden = self.into.changes.ticks().iter().rev().take_while(|t| **t >= start.0).count();
        if hidden > 0 {
            let kept = self.into.changes.len() - hidden;
            self.into.changes.truncate(kept);
            self.settled = self.settled.min(kept);
        }
    }

    /// The gap at the end is over: it comes before the changes held.
    fn close_gap(&mut self) {
        if let Some(gap) = self.gap.take() {
            debug_assert!(self.head.is_none(), "a step is given before the next is made");
            self.level.set(self.gap_level.levels());
            self.head = Some(Head::Gap(gap));
        }
    }

    /// A gap: one that touches the gap before goes on with it.
    fn take_gap(&mut self, next: OpenGap) {
        match &mut self.gap {
            Some(gap) if next.start <= gap.end || !gap.is_stated => {
                if gap.start == gap.end {
                    // the range cut the first one down to nothing: the next says why its ticks are not known
                    gap.cause = next.cause;
                }
                gap.end = gap.end.max(next.end);
                gap.is_stated = next.is_stated;
            }
            _ => {
                self.close_gap();
                self.gap = Some(next);
            }
        }
        if next.is_stated {
            self.gap_level.set(self.into.level.levels());
        }
    }

    /// Whether change `i` is to the levels before it.
    fn is_same(&self, i: usize) -> bool {
        let held = &self.into.changes;
        match i.checked_sub(1) {
            Some(before) => held.levels(i) == held.levels(before),
            None => held.levels(i) == self.level.levels(),
        }
    }

    /// Whether every change held is at a tick of its own and to other levels than the one before: nothing to settle.
    fn is_apart(&self) -> bool {
        let held = &self.into.changes;
        if !held.is_clean() || self.level.levels().other.is_some() || self.level.levels().strength.is_some() {
            return false;
        }
        let from = self.settled.saturating_sub(1);
        let (ticks, value) = (held.ticks().get(from..), held.value().get(from..));
        let (Some(ticks), Some(value)) = (ticks, value) else { return false };
        if held.value().len() != held.len() || self.level.levels().value.len() != 1 {
            return false;
        }
        // counted over the whole batch, not stopped at the first: the compiler does several at once
        let same = value.iter().zip(value.iter().skip(1)).map(|(a, b)| u64::from(a == b)).sum::<u64>();
        let falls = ticks.iter().zip(ticks.iter().skip(1)).map(|(a, b)| u64::from(a >= b)).sum::<u64>();
        let is_first_new = from > 0 || value.first() != Some(&self.level.first_word());
        same == 0 && falls == 0 && is_first_new
    }

    /// Put the changes appended in order behind those settled.
    fn settle(&mut self) {
        let len = self.into.changes.len();
        if self.settled < len && self.is_apart() {
            self.settled = len;
            return;
        }
        let mut to = self.settled;
        for from in self.settled..len {
            let tick = self.into.changes.ticks().get(from).copied();
            let is_repeat = to.checked_sub(1).is_some_and(|last| self.into.changes.ticks().get(last).copied() == tick);
            match self.repeats {
                Repeats::Last if is_repeat => self.into.changes.copy(from, to - 1),
                Repeats::Last => {
                    // the tick before is over: what ended where it began is no change
                    if to > 0 && self.is_same(to - 1) {
                        to -= 1;
                    }
                    self.into.changes.copy(from, to);
                    to += 1;
                }
                Repeats::All => {
                    self.into.changes.copy(from, to);
                    if !self.is_same(to) {
                        to += 1;
                    }
                }
            }
        }
        self.into.changes.truncate(to);
        self.settled = to;
    }

    /// No more changes come at the last tick held.
    fn settle_last(&mut self) {
        if self.settled > 0 && self.is_same(self.settled - 1) {
            self.settled -= 1;
            self.into.changes.truncate(self.settled);
        }
    }

    /// How many of the changes held are final: those before the last tick, all once a gap or the end is known.
    fn finished(&self) -> usize {
        if self.is_done || self.gap.is_some() {
            return self.settled;
        }
        let ticks = self.into.changes.ticks();
        match self.repeats {
            Repeats::Last => self.settled.saturating_sub(1),
            Repeats::All => {
                let same = ticks.iter().rev().take_while(|t| Some(**t) == self.into.changes.last_tick()).count();
                self.settled - same
            }
        }
    }

    /// Whether `head` is a gap of no tick with nothing known behind it: the end of what is known says it all.
    fn says_nothing(&self, head: Head) -> bool {
        matches!(head, Head::Gap(gap) if gap.start >= self.limit)
    }

    /// The step the changes held wait behind.
    fn give_head(&mut self, head: Head) -> Step<'_> {
        match head {
            Head::Start { is_known } => Step::Start { at: self.position, level: is_known.then(|| self.level.levels()) },
            Head::Gap(gap) => {
                let end = gap.end.min(self.limit);
                self.position = end;
                Step::Gap {
                    span: TickSpan::new(gap.start.min(end), end).expect("a gap's start is held at or before its end"),
                    cause: gap.cause,
                    then: (gap.is_stated && gap.end < self.limit).then(|| self.level.levels()),
                }
            }
        }
    }
}

impl<F: Facts> SignalCursor for Steps<F> {
    fn next(&mut self) -> Result<Step<'_>, ReadError> {
        self.drop_lent();
        loop {
            if let Some(head) = self.head.take() {
                if self.says_nothing(head) {
                    continue;
                }
                return Ok(self.give_head(head));
            }
            let finished = self.finished();
            if finished > 0 {
                self.lent = finished;
                let changes = self.into.changes.first(finished);
                if let Some(last) = changes.ticks.last() {
                    self.position = Tick(last.saturating_add(1));
                }
                return Ok(Step::Changes(changes));
            }
            if self.is_done {
                if self.gap.is_none() {
                    self.position = self.position.max(self.limit);
                    return Ok(self.last);
                }
                self.close_gap();
                continue;
            }
            self.pull()?;
        }
    }

    fn position(&self) -> Tick {
        self.position
    }
}
