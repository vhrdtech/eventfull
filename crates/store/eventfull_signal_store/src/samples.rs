//! A series of bits as plain facts: where a sample differs from the one before, and where that is not known
//! ([SampleFacts]).

use std::ops::ControlFlow;

use eventfull_signal::{Fact, FactBuf, Facts, GapCause, Levels, ReadError, known_part};
use eventfull_store::{BitsPart, StoreError};
use eventfull_time::{Tick, TickSpan};

use crate::signal::SeriesSignal;
use crate::stretches::{Grid, Ruler};
use crate::words::Bits;

/// Changes given at once.
const BATCH: usize = 4_096;

/// Bits asked of the store at once: a batch that fills before leaves the rest of the chunks unread.
const WINDOW_BITS: u64 = 1 << 23;

/// The last sample looked at, where it could be read.
#[derive(Debug, Clone, Copy)]
struct Last {
    item: u64,
    tick: i64,
    grid: Grid,
}

/// What is known behind the samples looked at.
#[derive(Debug, Clone, Copy)]
enum Known {
    /// The levels, those of this sample.
    From(Last),
    /// Nothing, from this tick on.
    Not { from: i64, cause: GapCause },
}

/// How far a read is.
#[derive(Debug)]
enum Place {
    /// Nothing told yet
    Begin,
    /// Samples before [Walk::next] are looked at
    In,
    /// All told
    Done,
}

/// The state of a read between two facts.
#[derive(Debug)]
struct Walk {
    known: Known,
    /// The levels of the last sample, where known
    level: Vec<u64>,
    /// Those of the sample looked at
    at: Vec<u64>,
    /// The first sample not looked at
    next: u64,
    /// The changes appended by this pull
    changes: usize,
}

/// The facts of a series of bits over a range.
#[derive(Debug)]
pub(crate) struct SampleFacts<'s> {
    signal: &'s SeriesSignal,
    /// The part of the range that is known
    range: TickSpan,
    /// One past the last sample to look at: the first one at the range's end or later says whether the levels held
    /// until there
    end: u64,
    place: Place,
    walk: Walk,
}

impl Walk {
    /// Nothing is known behind the last sample.
    fn lose(&mut self, cause: impl FnOnce(i64) -> GapCause) {
        if let Known::From(last) = self.known {
            let from = last.tick.saturating_add(1);
            self.known = Known::Not { from, cause: cause(from) };
        }
    }

    #[inline]
    fn push(&mut self, tick: i64, into: &mut FactBuf) {
        match self.level.as_slice() {
            [word] => into.changes.push_word(tick, *word),
            words => into.changes.push(tick, Levels::of_bits(words)),
        }
        self.changes += 1;
    }
}

impl<'s> SampleFacts<'s> {
    /// The facts of `signal` over what is known of `range`.
    pub(crate) fn new(signal: &'s SeriesSignal, range: TickSpan) -> Self {
        let part = known_part(signal, range);
        let words = signal.words();
        let mut facts = Self {
            signal,
            range: part.unwrap_or(range),
            end: 0,
            place: if part.is_some() { Place::Begin } else { Place::Done },
            walk: Walk {
                known: Known::Not { from: i64::MIN, cause: GapCause::NotStarted },
                level: vec![0; words],
                at: vec![0; words],
                next: 0,
                changes: 0,
            },
        };
        if part.is_some() {
            let limit = facts.range.end().0;
            let stretches = signal.stretches();
            let behind = stretches.first_from(limit);
            // a range that ends right behind a sample asks nothing of the next
            let is_told = stretches.before(behind).is_none_or(|(item, ruler)| ruler.tick(item).saturating_add(1) >= limit);
            facts.end = if is_told { behind } else { (behind + 1).min(stretches.end()) };
        }
        facts
    }

    /// The levels just before the range, by the last sample before it.
    fn begin(&mut self, into: &mut FactBuf) -> Result<Option<Fact>, ReadError> {
        let start = self.range.start().0;
        let stretches = self.signal.stretches();
        let behind = stretches.first_from(start);
        let Some((item, ruler)) = stretches.before(behind) else {
            self.walk.known = Known::Not { from: start, cause: self.signal.cause_before_first(start) };
            self.walk.next = stretches.first().unwrap_or(0);
            self.place = Place::In;
            return Ok(None);
        };
        let tick = ruler.tick(item);
        // the levels hold up to the next sample, if that one is there
        let holds = tick.saturating_add(1) >= start;
        let mut is_read = false;
        let mut is_followed = holds;
        let mut damaged = false;
        let end = if holds { item + 1 } else { (item + 2).min(stretches.end()) };
        let (signal, level) = (self.signal, &mut self.walk.level);
        signal.visit(item..end, &mut |part| {
            match part {
                BitsPart::Held { items, bytes, first_bit } => {
                    if items.contains(&item) {
                        let bits = Bits { bytes, first: first_bit, lanes: signal.lanes() };
                        // the part starts at the first sample asked
                        signal.channels().read(&bits, 0, level);
                        is_read = true;
                    }
                    if items.contains(&(item + 1)) {
                        is_followed = stretches.from(item + 1).first().is_some_and(|next| next.is_on(ruler.grid()));
                    }
                }
                BitsPart::Missing { items, damage } => damaged |= items.contains(&item) && damage.is_some(),
            }
            ControlFlow::Continue(())
        })?;
        self.walk.next = item + 1;
        self.place = Place::In;
        if !is_read {
            let cause = if damaged {
                GapCause::Damaged
            } else {
                signal.cause_of_missing(start)
            };
            self.walk.known = Known::Not { from: start, cause };
            return Ok(None);
        }
        self.walk.known = Known::From(Last { item, tick, grid: ruler.grid() });
        if !is_followed {
            return Ok(None);
        }
        into.level.set(Levels::of_bits(&self.walk.level));
        Ok(Some(Fact::Before))
    }

    /// Look at samples until there is a fact; None where the samples of the range end without one.
    fn walk(&mut self, into: &mut FactBuf) -> Result<Option<Fact>, ReadError> {
        self.walk.changes = 0;
        let window = (WINDOW_BITS / self.signal.lanes().max(1) as u64).max(1);
        let (signal, range, walk) = (self.signal, self.range, &mut self.walk);
        while walk.next < self.end {
            let to = walk.next.saturating_add(window).min(self.end);
            let mut fact = None;
            let read = signal.visit(walk.next..to, &mut |part| {
                match part {
                    BitsPart::Held { items, bytes, first_bit } => {
                        let bits = Bits { bytes, first: first_bit, lanes: signal.lanes() };
                        fact = look(signal, range, walk, (items.start, items.end, bits), into);
                    }
                    BitsPart::Missing { items, damage } => {
                        walk.lose(|from| {
                            if damage.is_some() {
                                GapCause::Damaged
                            } else {
                                signal.cause_of_missing(from)
                            }
                        });
                        walk.next = items.end;
                    }
                }
                if fact.is_some() {
                    ControlFlow::Break(())
                } else {
                    ControlFlow::Continue(())
                }
            });
            if fact.is_some() {
                return Ok(fact);
            }
            match read {
                Ok(()) => {}
                // told again when nothing lies before it
                Err(_) if walk.changes > 0 => return Ok(Some(Fact::Changes)),
                Err(e) => return Err(e),
            }
        }
        Ok((walk.changes > 0).then_some(Fact::Changes))
    }

    /// The fact behind the last sample.
    fn finish(&mut self) -> Fact {
        self.place = Place::Done;
        let end = self.range.end();
        match self.walk.known {
            Known::Not { from, cause } if from < end.0 => gap(self.range, (from, end.0), cause, false),
            _ => Fact::Done,
        }
    }
}

/// The gap from tick `from` to tick `to`, cut to `range`.
pub(crate) fn gap(range: TickSpan, (from, to): (i64, i64), cause: GapCause, is_stated: bool) -> Fact {
    let to = to.clamp(range.start().0, range.end().0);
    // samples closer than a tick: the gap begins and ends in one
    let from = from.max(range.start().0).min(to);
    let span = TickSpan::new(Tick(from), Tick(to)).expect("it starts at its end at the latest");
    Fact::Gap { span, cause, is_stated }
}

/// Look at the samples `first..end`, which `bits` begins with, from [Walk::next] on: the fact they end a pull with.
fn look(
    signal: &SeriesSignal,
    range: TickSpan,
    walk: &mut Walk,
    (first, end, bits): (u64, u64, Bits<'_>),
    into: &mut FactBuf,
) -> Option<Fact> {
    for ruler in signal.stretches().from(first) {
        let (from, to) = (first.max(ruler.first), end.min(ruler.end));
        if from >= to {
            break;
        }
        let skipped = usize::try_from(from - first).expect("samples of one part, which is in memory");
        let count = usize::try_from(to - from).expect("samples of one part, which is in memory");
        let own = Bits { first: bits.first + skipped * bits.lanes, ..bits };
        if let Some(fact) = look_on(signal, range, walk, (from, count, own), (ruler, into)) {
            return Some(fact);
        }
    }
    None
}

/// [look] at samples of one stretch, `count` of them from sample `from` on.
fn look_on(
    signal: &SeriesSignal,
    range: TickSpan,
    walk: &mut Walk,
    (from, count, bits): (u64, usize, Bits<'_>),
    (ruler, into): (&Ruler, &mut FactBuf),
) -> Option<Fact> {
    let limit = range.end().0;
    let tick = ruler.tick(from);
    if let Known::From(last) = walk.known {
        if last.item + 1 != from {
            walk.lose(|from| signal.cause_of_missing(from));
        } else if !ruler.is_on(last.grid) {
            walk.lose(|_| GapCause::NotRecorded);
        }
    }
    let channels = signal.channels();
    if let Known::Not { from: lost, cause } = walk.known {
        // the changes before the gap come first; the next pull looks at this sample again
        if walk.changes > 0 {
            walk.next = from;
            return Some(Fact::Changes);
        }
        channels.read(&bits, 0, &mut walk.level);
        walk.known = Known::From(Last { item: from, tick, grid: ruler.grid() });
        walk.next = from + 1;
        into.level.set(Levels::of_bits(&walk.level));
        return Some(gap(range, (lost, tick), cause, tick < limit));
    }
    channels.read(&bits, 0, &mut walk.at);
    if walk.at != walk.level {
        std::mem::swap(&mut walk.at, &mut walk.level);
        if tick < limit {
            walk.push(tick, into);
        }
    }
    let mut is_full = None;
    let is_one = channels.is_one();
    // only the last sample of a read may lie past its end: it says that the levels held
    let told = if ruler.tick(from + count as u64 - 1) >= limit {
        count - 1
    } else {
        count
    };
    channels.changes(&bits, told, &mut |sample| {
        let tick = ruler.tick(from + sample as u64);
        match walk.level.first_mut() {
            Some(level) if is_one => *level ^= 1,
            _ => channels.read(&bits, sample, &mut walk.level),
        }
        walk.push(tick, into);
        if walk.changes < BATCH {
            return ControlFlow::Continue(());
        }
        is_full = Some(from + sample as u64);
        ControlFlow::Break(())
    });
    let item = is_full.unwrap_or(from + count as u64 - 1);
    walk.known = Known::From(Last { item, tick: ruler.tick(item), grid: ruler.grid() });
    walk.next = item + 1;
    is_full.map(|_| Fact::Changes)
}

impl Facts for SampleFacts<'_> {
    fn next(&mut self, into: &mut FactBuf) -> Result<Fact, ReadError> {
        if matches!(self.place, Place::Begin)
            && let Some(before) = self.begin(into)?
        {
            return Ok(before);
        }
        if matches!(self.place, Place::Done) {
            return Ok(Fact::Done);
        }
        match self.walk(into)? {
            Some(fact) => Ok(fact),
            None => Ok(self.finish()),
        }
    }
}

/// `error` as a signal's reader sees it.
pub(crate) fn read_error(error: StoreError) -> ReadError {
    if error.is_away() {
        ReadError::Away(Box::new(error))
    } else {
        ReadError::Failed(Box::new(error))
    }
}
