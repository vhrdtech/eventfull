//! A signal held in memory, written forward: [MemorySignal].

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;

use eventfull_time::{Tick, TickSpan};

use crate::facts::known_part;
use crate::planes::ChangesBuf;
use crate::{FIRST, Fact, FactBuf, Facts, GapCause, Levels, LevelsBuf, ReadError, Repeats, SignalCursor, SignalInfo, SignalRead, Steps};

/// The changes a cursor takes at once.
const BATCH: usize = 4096;

/// A stretch over which the signal is known.
#[derive(Debug, Clone, Copy)]
struct Known {
    /// From where, its levels there under the same place in the list of stated ones.
    from: Tick,
    /// Up to where; what is known so far for the last one while it is open.
    to: Tick,
    /// Its first change; it has those up to the next stretch's.
    first: usize,
    /// Why the signal was not known before it.
    before: GapCause,
}

/// A signal held in memory: written forward in time, read as any other.
///
/// [Self::start] states the levels where the signal becomes known, [Self::change] says each change, [Self::lose]
/// begins a gap that the next start ends, [Self::hold_to] says how far all of it is known and [Self::end] that nothing
/// follows. A clone is a view that does not move.
#[derive(Debug, Clone)]
pub struct MemorySignal {
    info: SignalInfo,
    known: Vec<Known>,
    /// The levels at the start of each stretch of `known`
    stated: ChangesBuf,
    changes: ChangesBuf,
    /// The levels now
    level: LevelsBuf,
    /// Why the signal is not known now; None while it is
    lost: Option<GapCause>,
    known_to: Tick,
    is_ended: bool,
}

/// Why a [MemorySignal] does not take what it was told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum MemoryError {
    /// The width is none a signal may have.
    Width,
    /// The tick lies before what was told already.
    Backward {
        /// The tick told.
        at: Tick,
        /// What was final already.
        known_to: Tick,
    },
    /// The levels are of another width or alphabet than the signal's, or a code no level has.
    Levels,
    /// A change where the signal is not known, or a start where it is.
    Order,
    /// The signal has ended.
    Ended,
}

impl fmt::Display for MemoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Width => f.write_str("a signal has 1 to 65535 wires"),
            Self::Backward { at, known_to } => write!(f, "tick {} lies before {}, up to where all is final", at.0, known_to.0),
            Self::Levels => f.write_str("the levels don't fit the signal's width or alphabet"),
            Self::Order => f.write_str("a change needs a start before it, and a start a gap"),
            Self::Ended => f.write_str("the signal has ended"),
        }
    }
}

impl Error for MemoryError {}

impl MemorySignal {
    /// A signal nothing is known of yet.
    pub fn new(info: SignalInfo) -> Result<Self, MemoryError> {
        if !info.is_valid() {
            return Err(MemoryError::Width);
        }
        Ok(Self {
            info,
            known: Vec::new(),
            stated: ChangesBuf::new(info.words()),
            changes: ChangesBuf::new(info.words()),
            level: LevelsBuf::zeros(info.words()),
            lost: Some(GapCause::NotStarted),
            known_to: FIRST,
            is_ended: false,
        })
    }

    /// A signal not known from the beginning on because of `cause`, for a part that begins inside a gap.
    pub fn lost(info: SignalInfo, cause: GapCause) -> Result<Self, MemoryError> {
        Ok(Self { lost: Some(cause), ..Self::new(info)? })
    }

    /// Go on to `at`.
    fn go_to(&mut self, at: Tick) -> Result<(), MemoryError> {
        if self.is_ended {
            return Err(MemoryError::Ended);
        }
        if at < self.known_to {
            return Err(MemoryError::Backward { at, known_to: self.known_to });
        }
        self.known_to = at;
        if self.lost.is_none()
            && let Some(last) = self.known.last_mut()
        {
            last.to = at;
        }
        Ok(())
    }

    /// Whether `level` fits the signal.
    fn check(&self, level: Levels<'_>) -> Result<(), MemoryError> {
        if level.are_valid(self.info.width.get(), self.info.alphabet) {
            Ok(())
        } else {
            Err(MemoryError::Levels)
        }
    }

    /// The signal is known from `at` on, at first with `level`.
    pub fn start(&mut self, at: Tick, level: Levels<'_>) -> Result<(), MemoryError> {
        self.check(level)?;
        let Some(before) = self.lost else { return Err(MemoryError::Order) };
        if self.known.last().is_some_and(|k| k.to >= at) {
            // the gap has no tick
            return Err(MemoryError::Backward { at, known_to: self.known_to });
        }
        self.go_to(at)?;
        self.lost = None;
        self.known.push(Known { from: at, to: at, first: self.changes.len(), before });
        self.stated.push(at.0, level);
        self.level.set(level);
        Ok(())
    }

    /// The signal changes to `level` at `at`; the levels it has already are no change.
    ///
    /// Several changes at one tick are kept in the order told.
    pub fn change(&mut self, at: Tick, level: Levels<'_>) -> Result<(), MemoryError> {
        self.check(level)?;
        if self.lost.is_some() {
            return Err(MemoryError::Order);
        }
        self.go_to(at)?;
        if self.level.levels() != level {
            self.level.set(level);
            self.changes.push(at.0, level);
        }
        Ok(())
    }

    /// The signal is not known from `at` on: changes at that tick are forgotten.
    pub fn lose(&mut self, at: Tick, cause: GapCause) -> Result<(), MemoryError> {
        self.go_to(at)?;
        if self.lost.is_some() {
            return Ok(());
        }
        self.lost = Some(cause);
        let first = self.known.last().map_or(0, |k| k.first);
        let kept = self.changes.ticks().partition_point(|t| *t < at.0).max(first);
        self.changes.truncate(kept);
        if self.known.last().is_some_and(|k| k.from == at) {
            // it was known at no tick: the gap before goes on
            self.lost = self.known.pop().map(|k| k.before);
            self.stated.truncate(self.known.len());
        }
        Ok(())
    }

    /// All of the signal before `at` was told.
    pub fn hold_to(&mut self, at: Tick) -> Result<(), MemoryError> {
        self.go_to(at)
    }

    /// The signal ends at `at`: nothing follows.
    pub fn end(&mut self, at: Tick) -> Result<(), MemoryError> {
        self.go_to(at)?;
        self.is_ended = true;
        Ok(())
    }
}

/// Where [MemoryFacts] are.
#[derive(Debug, Clone, Copy)]
enum Place {
    /// At the range's start.
    Begin,
    /// In stretch `known`, before change `next`.
    In { known: usize, next: usize },
    /// Past the range.
    Done,
}

/// The facts of a [MemorySignal].
#[derive(Debug)]
struct MemoryFacts<'s> {
    signal: &'s MemorySignal,
    range: TickSpan,
    place: Place,
}

impl MemoryFacts<'_> {
    /// The first change at `at` or later.
    fn change_from(&self, at: Tick) -> usize {
        self.signal.changes.ticks().partition_point(|t| *t < at.0)
    }

    /// The first fact.
    fn begin(&mut self, into: &mut FactBuf) -> Fact {
        let start = self.range.start();
        let known = self.signal.known.partition_point(|k| k.to < start);
        match self.signal.known.get(known).filter(|k| k.from < start) {
            Some(k) => {
                let next = self.change_from(start).max(k.first);
                into.level.set(match next.checked_sub(1).filter(|before| *before >= k.first) {
                    Some(before) => self.signal.changes.levels(before),
                    None => self.signal.stated.levels(known),
                });
                self.place = Place::In { known, next };
                Fact::Before
            }
            None => self.gap(known, start, into),
        }
    }

    /// The gap before stretch `known`, from `from` on.
    fn gap(&mut self, known: usize, from: Tick, into: &mut FactBuf) -> Fact {
        let end = self.range.end();
        let next = self.signal.known.get(known);
        let cause = next.map(|k| k.before).or(self.signal.lost).unwrap_or(GapCause::Lost);
        let to = next.map_or(end, |k| k.from);
        let is_stated = to < end;
        if is_stated {
            into.level.set(self.signal.stated.levels(known));
            self.place = Place::In { known, next: next.map_or(0, |k| k.first) };
        } else {
            self.place = Place::Done;
        }
        let span = TickSpan::new(from.min(end), to.min(end)).expect("a gap ends where the next stretch begins");
        Fact::Gap { span, cause, is_stated }
    }

    /// The changes of stretch `known` from `next` on, or what follows it.
    fn stretch(&mut self, known: usize, next: usize, into: &mut FactBuf) -> Fact {
        let of_stretch = self.signal.known.get(known + 1).map_or(self.signal.changes.len(), |k| k.first);
        let ticks = self.signal.changes.ticks().get(next..of_stretch).unwrap_or(&[]);
        let batch = ticks.get(..BATCH).unwrap_or(ticks);
        let n = batch.partition_point(|t| *t < self.range.end().0);
        if n > 0 {
            into.changes.extend(self.signal.changes.range(next..next + n));
            self.place = Place::In { known, next: next + n };
            return Fact::Changes;
        }
        let to = self.signal.known.get(known).map_or(self.range.end(), |k| k.to);
        if to >= self.range.end() {
            self.place = Place::Done;
            return Fact::Done;
        }
        self.gap(known + 1, to.max(self.range.start()), into)
    }
}

impl Facts for MemoryFacts<'_> {
    fn next(&mut self, into: &mut FactBuf) -> Result<Fact, ReadError> {
        Ok(match self.place {
            Place::Begin => self.begin(into),
            Place::In { known, next } => self.stretch(known, next, into),
            Place::Done => Fact::Done,
        })
    }
}

impl SignalRead for MemorySignal {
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
        let facts = MemoryFacts {
            signal: self,
            range: part.unwrap_or(range),
            place: if part.is_some() { Place::Begin } else { Place::Done },
        };
        Ok(Box::new(Steps::new(self, range, repeats, facts)))
    }
}
