//! A signal of a bank (CORE-284): [BankSignal], and what it tells as plain facts ([BankFacts]).
//!
//! A bank's chunks and the open changes of its writer are read one after the other as [Unit]s. Each says what the signal is
//! at its start and what it did from there: stretches of changes, and gaps. Between two units that don't meet, data is
//! missing.

use std::sync::Arc;

use eventfull_signal::{
    Alphabet, Changes, ColumnsBuf, ColumnsFill, Fact, FactBuf, Facts, GapCause, Level, LevelSet, Levels, ReadError, Repeats, SignalCursor,
    SignalInfo, SignalRead, Steps, Strength, known_part,
};
use eventfull_store::{BankChunk, BankReader, BankReads, HeldRun};
use eventfull_time::{Tick, TickSpan};
use ww_tape::levels::{GapCause as TapeCause, LevelBuf, Planes, StretchBuf};

use crate::samples::{gap, read_error};

/// What the signals of one bank share.
#[derive(Debug)]
pub(crate) struct HeldBank {
    pub(crate) run: Arc<HeldRun>,
    pub(crate) bank: BankReader,
    /// What a memory bound or a keep rule dropped, in order
    pub(crate) dropped: Vec<TickSpan>,
    /// Where the source recorded nothing, in order
    pub(crate) paused: Vec<TickSpan>,
    pub(crate) is_ended: bool,
}

impl HeldBank {
    /// The chunks, and the open changes behind them.
    fn units(&self) -> usize {
        self.bank.chunks().len() + usize::from(self.bank.open().is_some())
    }

    /// The ticks unit `i` tells of: its first, and the one behind its last.
    fn span(&self, i: usize) -> Option<(i64, i64)> {
        match self.bank.chunks().get(i) {
            Some(c) => Some((c.first_tick, c.latest_end)),
            None => self.bank.open().filter(|_| i == self.bank.chunks().len()).map(|o| (o.start(), o.known_to())),
        }
    }

    /// The last unit that begins before `tick`.
    fn before(&self, tick: i64) -> Option<usize> {
        let chunks = self.bank.chunks().partition_point(|c| c.first_tick < tick);
        let is_open = self.bank.open().is_some_and(|o| o.start() < tick);
        (chunks + usize::from(is_open)).checked_sub(1)
    }

    fn unit(&self, i: usize) -> Result<Unit, ReadError> {
        if i >= self.bank.chunks().len() {
            return Ok(Unit::Open);
        }
        let chunk = self.run.bank_chunk(&self.bank, i).map_err(read_error)?;
        Ok(chunk.map_or(Unit::Damaged, Unit::Chunk))
    }

    fn holds(spans: &[TickSpan], tick: i64) -> bool {
        let at = spans.partition_point(|s| s.end().0 <= tick);
        spans.get(at).is_some_and(|s| s.start().0 <= tick)
    }

    /// Why no unit tells of `tick`, behind the first.
    fn cause_of_missing(&self, tick: i64) -> GapCause {
        if Self::holds(&self.dropped, tick) {
            GapCause::Dropped
        } else if Self::holds(&self.paused, tick) {
            GapCause::NotRecorded
        } else {
            GapCause::Lost
        }
    }

    /// Why nothing is known at `tick`, before the first unit.
    fn cause_before_first(&self, tick: i64) -> GapCause {
        if Self::holds(&self.dropped, tick) {
            GapCause::Dropped
        } else {
            GapCause::NotStarted
        }
    }

    /// Why the tick before unit `i` is told of by no unit; None where the unit before ends right there.
    fn cause_before(&self, i: usize) -> Option<GapCause> {
        let (start, _) = self.span(i)?;
        let before = start.saturating_sub(1);
        match i.checked_sub(1).and_then(|i| self.span(i)) {
            Some((_, end)) if end >= start => None,
            Some(_) => Some(self.cause_of_missing(before)),
            None => Some(self.cause_before_first(before)),
        }
    }
}

/// A signal of a bank ([RunSignals::bank](crate::RunSignals::bank)), as the run held it when opened.
#[derive(Debug, Clone)]
pub struct BankSignal {
    pub(crate) info: SignalInfo,
    pub(crate) signal: u32,
    pub(crate) held: Arc<HeldBank>,
}

/// The levels of a signal of `alphabet` as the interface names them.
pub(crate) fn alphabet_of(alphabet: ww_tape::levels::Alphabet) -> Alphabet {
    match alphabet {
        ww_tape::levels::Alphabet::Two => Alphabet::Two,
        ww_tape::levels::Alphabet::Four => Alphabet::Four,
        ww_tape::levels::Alphabet::Nine => Alphabet::Nine,
    }
}

fn cause_of(cause: TapeCause) -> GapCause {
    match cause {
        TapeCause::NOT_RECORDED => GapCause::NotRecorded,
        TapeCause::DROPPED => GapCause::Dropped,
        // one of a newer writer too
        _ => GapCause::Lost,
    }
}

/// Planes without a bit left out.
fn used(plane: Option<&[u64]>) -> Option<&[u64]> {
    plane.filter(|p| p.iter().any(|w| *w != 0))
}

/// The planes `value`, `other`, and `weak` with `special`, as both crates have them.
type Used<'a> = (&'a [u64], Option<&'a [u64]>, Option<Strength<'a>>);

fn planes(of: Planes<'_>) -> Used<'_> {
    let strength = of.strength.filter(|s| used(Some(s.weak)).or(used(Some(s.special))).is_some());
    (of.value, used(of.other), strength.map(|s| Strength { weak: s.weak, special: s.special }))
}

fn levels(of: Planes<'_>) -> Levels<'_> {
    let (value, other, strength) = planes(of);
    Levels { value, other, strength }
}

/// A part of a bank that tells of its ticks whole.
#[derive(Debug)]
enum Unit {
    Chunk(Arc<BankChunk>),
    /// A chunk that does not read
    Damaged,
    /// The changes its writer holds
    Open,
}

/// One thing a signal did in a unit.
enum Piece<'a> {
    Changes {
        ticks: &'a [i64],
        levels: Planes<'a>,
    },
    Gap {
        from: i64,
        cause: GapCause,
    },
    /// Nothing: a run of the open changes may be empty
    Nothing,
}

/// The buffers a unit is read through.
#[derive(Debug, Default)]
struct Bufs {
    stretch: StretchBuf,
    /// The piece of the unit at hand [Self::stretch] holds
    holds: Option<usize>,
    level: LevelBuf,
}

/// What a unit says of the signal at its start.
enum AtStart {
    /// The levels, in [Bufs::level] or the open changes
    Known,
    Unknown,
    /// The unit before says it, if that one is whole
    Lost,
}

impl Unit {
    /// What signal `s` is at the unit's start.
    fn at_start(&self, s: &BankSignal, bufs: &mut Bufs) -> AtStart {
        let is_known = match self {
            Self::Chunk(chunk) if chunk.is_start_lost() => return AtStart::Lost,
            Self::Chunk(chunk) => chunk.level_at_start(s.signal, &mut bufs.level),
            Self::Damaged => false,
            Self::Open => s.held.bank.open().is_some_and(|o| o.level(s.signal).is_some()),
        };
        if is_known { AtStart::Known } else { AtStart::Unknown }
    }

    /// The levels [Self::at_start] found.
    fn level<'a>(&self, s: &'a BankSignal, bufs: &'a Bufs) -> Option<Planes<'a>> {
        match self {
            Self::Chunk(_) => Some(bufs.level.planes()),
            Self::Damaged => None,
            Self::Open => s.held.bank.open()?.level(s.signal),
        }
    }

    /// Where piece `i` begins, a tick not after its first; None past the last.
    fn from(&self, s: &BankSignal, i: usize) -> Option<i64> {
        match self {
            Self::Chunk(chunk) => chunk.stretches(s.signal).get(i).map(|e| e.first),
            Self::Damaged => None,
            Self::Open => {
                let run = s.held.bank.open()?.run(s.signal, i / 2)?;
                let gap = run.gap().map(|(at, _)| at);
                let first = if i.is_multiple_of(2) { run.ticks().first().copied() } else { gap };
                // nothing said: as if where the next would be, for a search by tick to look on
                Some(first.or(gap).or(run.ticks().last().copied()).unwrap_or(i64::MAX))
            }
        }
    }

    /// The pieces that begin before `tick`.
    fn count_before(&self, s: &BankSignal, tick: i64) -> usize {
        match self {
            Self::Chunk(chunk) => chunk.stretches(s.signal).partition_point(|e| e.first < tick),
            Self::Damaged => 0,
            Self::Open => {
                let (mut from, mut to) = (0, 0);
                while self.from(s, to).is_some() {
                    to = to * 2 + 2;
                }
                while from < to {
                    let mid = from + (to - from) / 2;
                    if self.from(s, mid).is_some_and(|t| t < tick) {
                        from = mid + 1;
                    } else {
                        to = mid;
                    }
                }
                from
            }
        }
    }

    /// Piece `i`; None past the last.
    fn piece<'a>(&'a self, s: &'a BankSignal, i: usize, bufs: &'a mut Bufs) -> Option<Piece<'a>> {
        match self {
            Self::Chunk(chunk) => {
                let entry = chunk.stretches(s.signal).get(i)?;
                if entry.is_gap() {
                    return Some(Piece::Gap { from: entry.first, cause: cause_of(entry.cause) });
                }
                if bufs.holds != Some(i) {
                    bufs.holds = None;
                    if chunk.changes(entry, &mut bufs.stretch).is_err() {
                        return Some(Piece::Gap { from: entry.first, cause: GapCause::Damaged });
                    }
                    bufs.holds = Some(i);
                }
                Some(Piece::Changes { ticks: bufs.stretch.ticks(), levels: bufs.stretch.levels() })
            }
            Self::Damaged => None,
            Self::Open => {
                let run = s.held.bank.open()?.run(s.signal, i / 2)?;
                Some(match (i % 2, run.gap()) {
                    (0, _) if !run.ticks().is_empty() => Piece::Changes { ticks: run.ticks(), levels: run.levels() },
                    (1, Some((from, cause))) => Piece::Gap { from, cause: cause_of(cause) },
                    _ => Piece::Nothing,
                })
            }
        }
    }
}

/// How far a read is.
#[derive(Debug)]
enum Place {
    /// Nothing told yet
    Begin,
    /// Unit `unit` comes next
    Enter {
        unit: usize,
    },
    /// Piece `piece` of the unit at hand comes next
    In {
        unit: usize,
        piece: usize,
        /// The first of the piece's changes not told; 0 where the range says it
        from: usize,
    },
    Done,
}

/// The facts of a signal of a bank over a range.
#[derive(Debug)]
pub(crate) struct BankFacts<'s> {
    signal: &'s BankSignal,
    /// The part of the range that is known
    range: TickSpan,
    place: Place,
    /// The unit at hand
    unit: Unit,
    bufs: Bufs,
    /// Since when the signal is not known, and why; None while it is
    unknown: Option<(i64, GapCause)>,
}

/// What was found of the levels before a tick.
enum Found {
    Level,
    Not(GapCause),
}

impl<'s> BankFacts<'s> {
    /// The facts of `signal` over what is known of `range`.
    pub(crate) fn new(signal: &'s BankSignal, range: TickSpan) -> Self {
        let part = known_part(signal, range);
        Self {
            signal,
            range: part.unwrap_or(range),
            place: if part.is_some() { Place::Begin } else { Place::Done },
            unit: Unit::Damaged,
            bufs: Bufs::default(),
            unknown: None,
        }
    }

    fn take_unit(&mut self, i: usize) -> Result<(), ReadError> {
        self.unit = self.signal.held.unit(i)?;
        self.bufs.holds = None;
        Ok(())
    }

    /// The levels just before the range, into `into`, and where to go on.
    fn begin(&mut self, into: &mut FactBuf) -> Result<Option<Fact>, ReadError> {
        let (s, start) = (self.signal, self.range.start().0);
        let Some(i) = s.held.before(start) else {
            self.unknown = Some((start, s.held.cause_before_first(start.saturating_sub(1))));
            self.place = Place::Enter { unit: 0 };
            return Ok(None);
        };
        if s.held.span(i).is_none_or(|(_, end)| end < start) {
            self.unknown = Some((start, s.held.cause_of_missing(start.saturating_sub(1))));
            self.place = Place::Enter { unit: i + 1 };
            return Ok(None);
        }
        self.take_unit(i)?;
        let piece = self.unit.count_before(s, start);
        let found = self.level_before(i, start, into)?;
        if !matches!(self.place, Place::Begin) {
            // the levels were sought in a unit before
            self.take_unit(i)?;
        }
        // the piece the range begins in holds changes behind its start too
        self.place = Place::In { unit: i, piece: piece.saturating_sub(1), from: 0 };
        match found {
            Found::Level => Ok(Some(Fact::Before)),
            Found::Not(cause) => {
                self.unknown = Some((start, cause));
                Ok(None)
            }
        }
    }

    /// The levels behind every change before `tick`, by unit `i`, which is at hand, and those it goes on from.
    fn level_before(&mut self, i: usize, tick: i64, into: &mut FactBuf) -> Result<Found, ReadError> {
        let s = self.signal;
        let (mut i, mut tick) = (i, tick);
        // set once a unit says that the levels are not known where it starts: only why is asked from there on
        let mut is_known_not = false;
        loop {
            let mut pieces = self.unit.count_before(s, tick);
            while let Some(at) = pieces.checked_sub(1) {
                pieces = at;
                match self.unit.piece(s, at, &mut self.bufs) {
                    Some(Piece::Changes { .. }) if is_known_not => return Ok(Found::Not(GapCause::Lost)),
                    Some(Piece::Changes { ticks, levels: of }) => {
                        let words = of.value.len().checked_div(ticks.len()).unwrap_or(0);
                        let last = ticks.partition_point(|t| *t < tick).checked_sub(1);
                        if let Some(level) = last.and_then(|k| of.part(k, 1, words)) {
                            into.level.set(levels(level));
                            return Ok(Found::Level);
                        }
                    }
                    Some(Piece::Gap { cause, .. }) => return Ok(Found::Not(cause)),
                    Some(Piece::Nothing) | None => {}
                }
            }
            if matches!(self.unit, Unit::Damaged) {
                return Ok(Found::Not(GapCause::Damaged));
            }
            match self.unit.at_start(s, &mut self.bufs) {
                AtStart::Known if is_known_not => return Ok(Found::Not(GapCause::Lost)),
                AtStart::Known => {
                    if let Some(level) = self.unit.level(s, &self.bufs) {
                        into.level.set(levels(level));
                    }
                    return Ok(Found::Level);
                }
                AtStart::Unknown => is_known_not = true,
                AtStart::Lost => {}
            }
            if let Some(cause) = s.held.cause_before(i) {
                let is_lost = matches!(&self.unit, Unit::Chunk(c) if c.is_start_lost());
                return Ok(Found::Not(if is_lost { GapCause::Damaged } else { cause }));
            }
            i -= 1;
            tick = i64::MAX;
            self.take_unit(i)?;
            self.place = Place::Enter { unit: i };
        }
    }

    /// The gap up to `to`, with the levels in `into` from there on; None where the signal was known.
    fn end_gap(&mut self, to: i64) -> Option<Fact> {
        let (from, cause) = self.unknown.take()?;
        Some(gap(self.range, (from, to), cause, true))
    }

    fn lose(&mut self, from: i64, cause: GapCause) {
        self.unknown.get_or_insert((from, cause));
    }

    /// Go into unit `i`: the fact of what lies before it, if there is one.
    fn enter(&mut self, i: usize, into: &mut FactBuf) -> Result<Option<Fact>, ReadError> {
        let (s, limit) = (self.signal, self.range.end().0);
        let Some((start, _)) = s.held.span(i).filter(|_| i < s.held.units()) else {
            return Ok(Some(self.finish()));
        };
        let before = i.checked_sub(1).and_then(|b| s.held.span(b)).map(|(_, end)| end);
        if let Some(end) = before.filter(|end| *end < start && *end < limit) {
            self.lose(end, s.held.cause_of_missing(end));
        }
        if start >= limit {
            return Ok(Some(self.finish()));
        }
        self.take_unit(i)?;
        self.place = Place::In { unit: i, piece: 0, from: 0 };
        if matches!(self.unit, Unit::Damaged) {
            self.lose(start, GapCause::Damaged);
            return Ok(None);
        }
        match self.unit.at_start(s, &mut self.bufs) {
            AtStart::Known if self.unknown.is_some() => {
                if let Some(level) = self.unit.level(s, &self.bufs) {
                    into.level.set(levels(level));
                }
                Ok(self.end_gap(start))
            }
            AtStart::Unknown => {
                self.lose(start, GapCause::Lost);
                Ok(None)
            }
            // the levels hold on from the unit before
            AtStart::Known | AtStart::Lost => Ok(None),
        }
    }

    /// Tell of piece `at` of unit `i` from its change `from` on; None where there is nothing to tell.
    fn tell(&mut self, (i, at, from): (usize, usize, usize), into: &mut FactBuf) -> Option<Fact> {
        let (start, limit) = (self.range.start().0, self.range.end().0);
        self.place = Place::In { unit: i, piece: at + 1, from: 0 };
        let (ticks, of) = match self.unit.piece(self.signal, at, &mut self.bufs) {
            None => {
                self.place = Place::Enter { unit: i + 1 };
                return None;
            }
            Some(Piece::Nothing) => return None,
            Some(Piece::Gap { from, .. }) if from >= limit => return Some(self.finish()),
            Some(Piece::Gap { from, cause }) => {
                self.lose(from.max(start), cause);
                return None;
            }
            Some(Piece::Changes { ticks, levels }) => (ticks, levels),
        };
        let words = of.value.len().checked_div(ticks.len()).unwrap_or(0);
        let from = if from > 0 { from } else { ticks.partition_point(|t| *t < start) };
        let to = ticks.partition_point(|t| *t < limit);
        if from >= to {
            // one that begins past the range ends it
            return (to < ticks.len()).then(|| self.finish());
        }
        if let Some((since, cause)) = self.unknown.take() {
            // the first level behind a gap says what the signal is, and is no change
            into.level.set(levels(of.part(from, 1, words)?));
            let tick = ticks.get(from).copied().unwrap_or(limit);
            self.place = Place::In { unit: i, piece: at, from: from + 1 };
            return Some(gap(self.range, (since, tick), cause, true));
        }
        let (value, other, strength) = planes(of.part(from, to - from, words)?);
        into.changes.extend(Changes { ticks: ticks.get(from..to)?, value, other, strength });
        Some(Fact::Changes)
    }

    /// The fact behind the last piece.
    fn finish(&mut self) -> Fact {
        self.place = Place::Done;
        let end = self.range.end().0;
        match self.unknown.take() {
            Some((from, cause)) if from < end => gap(self.range, (from, end), cause, false),
            _ => Fact::Done,
        }
    }
}

/// What comes next, by the directories alone.
enum Ahead {
    /// A stretch of changes from `first` to `last`, with the levels they went to.
    Stretch { first: i64, last: i64, seen: LevelSet },
    /// What only [Facts::next] tells of.
    Other,
}

impl BankFacts<'_> {
    /// Look at what comes next, going over from unit to unit where the signal is known all the way.
    fn ahead(&mut self) -> Result<Ahead, ReadError> {
        let (s, limit) = (self.signal, self.range.end().0);
        loop {
            if self.unknown.is_some() {
                return Ok(Ahead::Other);
            }
            match self.place {
                Place::Enter { unit } if unit > 0 => {
                    let meets = s.held.span(unit).is_some_and(|(start, _)| start < limit) && s.held.cause_before(unit).is_none();
                    if !meets {
                        return Ok(Ahead::Other);
                    }
                    self.take_unit(unit)?;
                    if matches!(self.unit, Unit::Damaged) || matches!(self.unit.at_start(s, &mut self.bufs), AtStart::Unknown) {
                        return Ok(Ahead::Other);
                    }
                    self.place = Place::In { unit, piece: 0, from: 0 };
                }
                Place::In { unit, piece, from: 0 } => {
                    let Unit::Chunk(chunk) = &self.unit else { return Ok(Ahead::Other) };
                    let Some(entry) = chunk.stretches(s.signal).get(piece) else {
                        self.place = Place::Enter { unit: unit + 1 };
                        continue;
                    };
                    let is_plain = !entry.is_gap() && entry.last < limit && entry.first >= self.range.start().0 && !chunk.is_lost(entry);
                    return Ok(if is_plain {
                        Ahead::Stretch { first: entry.first, last: entry.last, seen: seen(entry.seen) }
                    } else {
                        Ahead::Other
                    });
                }
                _ => return Ok(Ahead::Other),
            }
        }
    }

    /// Leave out the stretch [Self::ahead] found.
    fn pass(&mut self) {
        if let Place::In { unit, piece, .. } = self.place {
            self.place = Place::In { unit, piece: piece + 1, from: 0 };
        }
    }

    /// The levels where the next fact begins, into `into`: by the unit's start where nothing of it was told, else by the
    /// stretch before.
    fn level_here(&mut self, into: &mut FactBuf) -> Result<Found, ReadError> {
        let (place, start) = match self.place {
            Place::In { unit, piece, .. } => {
                let tick = self.unit.from(self.signal, piece).unwrap_or(i64::MAX);
                (unit, if piece == 0 { i64::MIN } else { tick })
            }
            Place::Enter { unit } => (unit.saturating_sub(1), i64::MAX),
            Place::Begin | Place::Done => return Ok(Found::Not(GapCause::Lost)),
        };
        let next = std::mem::replace(&mut self.place, Place::Begin);
        let found = self.level_before(place, start, into)?;
        if !matches!(self.place, Place::Begin) {
            self.take_unit(place)?;
        }
        self.place = next;
        Ok(found)
    }

    /// The signal in columns over `bounds`: a stretch that lies in one column is not unpacked, but where the next column
    /// needs the levels it ends with and no chunk begins between.
    fn columns(mut self, bounds: &[Tick], out: &mut ColumnsBuf) -> Result<(), ReadError> {
        let mut fill = ColumnsFill::new(self.signal, bounds, out);
        let mut into = FactBuf::new(self.signal.info.words());
        let mut told: usize = 0;
        loop {
            let ahead = self.ahead()?;
            if let Ahead::Stretch { first, last, seen } = ahead {
                let ends_before = fill.end().is_some_and(|end| end.0 <= first);
                if !ends_before && fill.end().is_some_and(|end| last < end.0) {
                    fill.pass(seen);
                    self.pass();
                    continue;
                }
            }
            if fill.is_passed() && !(matches!(self.place, Place::Enter { .. }) && fill.is_last()) {
                match self.level_here(&mut into)? {
                    Found::Level => fill.state(into.level.levels()),
                    Found::Not(_) => {}
                }
            }
            if let Ahead::Stretch { first, .. } = ahead
                && fill.end().is_some_and(|end| end.0 <= first)
            {
                fill.close_to(Tick(first));
                continue;
            }
            into.changes.clear();
            match self.next(&mut into)? {
                Fact::Before => fill.state(into.level.levels()),
                Fact::Changes => {
                    for (tick, level) in into.changes.changes().iter() {
                        fill.change(Tick(tick), level);
                    }
                }
                Fact::Gap { span, is_stated, .. } => {
                    if told == 0 {
                        fill.begin_unknown();
                    }
                    fill.lose(span);
                    if is_stated {
                        fill.state(into.level.levels());
                    }
                }
                Fact::Done => break,
            }
            told += 1;
        }
        fill.finish();
        Ok(())
    }
}

/// The levels of `set` as the interface names them.
fn seen(set: ww_tape::levels::LevelSet) -> LevelSet {
    let levels = Level::ALL.into_iter().filter(|level| set.bits() >> level.code() & 1 == 1);
    levels.fold(LevelSet::EMPTY, LevelSet::with)
}

impl Facts for BankFacts<'_> {
    fn next(&mut self, into: &mut FactBuf) -> Result<Fact, ReadError> {
        loop {
            let fact = match self.place {
                Place::Begin => {
                    let begun = self.begin(into);
                    if begun.is_err() {
                        // asked again it begins again
                        self.place = Place::Begin;
                    }
                    begun?
                }
                Place::Enter { unit } => self.enter(unit, into)?,
                Place::In { unit, piece, from } => self.tell((unit, piece, from), into),
                Place::Done => return Ok(Fact::Done),
            };
            if let Some(fact) = fact {
                return Ok(fact);
            }
        }
    }
}

impl BankSignal {
    /// The signal's number in its bank.
    pub fn number(&self) -> u32 {
        self.signal
    }

    /// What was read of the run's banks so far, by this signal and all others opened with it.
    pub fn reads(&self) -> BankReads {
        self.held.run.bank_reads()
    }
}

impl SignalRead for BankSignal {
    fn info(&self) -> &SignalInfo {
        &self.info
    }

    fn known_to(&self) -> Tick {
        Tick(self.held.bank.known_to())
    }

    fn is_ended(&self) -> bool {
        self.held.is_ended
    }

    fn changes(&self, range: TickSpan, repeats: Repeats) -> Result<Box<dyn SignalCursor + '_>, ReadError> {
        Ok(Box::new(Steps::new(self, range, repeats, BankFacts::new(self, range))))
    }

    fn columns(&self, bounds: &[Tick], out: &mut ColumnsBuf) -> Result<(), ReadError> {
        let ends = bounds.first().zip(bounds.last());
        if let Some(range) = ends.and_then(|(start, end)| TickSpan::new(*start, *end)) {
            BankFacts::new(self, range).columns(bounds, out)
        } else {
            ColumnsFill::new(self, bounds, out).finish();
            Ok(())
        }
    }
}
