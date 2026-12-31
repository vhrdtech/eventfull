//! Some wires of a signal as a signal of their own: [pick].

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;

use eventfull_time::{Tick, TickSpan};
use exact_units::{Count, Index};

use crate::bits::{Moves, Place};
use crate::joined::Joined;
use crate::{
    Fact, FactBuf, Facts, LevelsBuf, ReadError, Repeats, SIGNAL_WIDTH_MAX, SignalCursor, SignalInfo, SignalRead, Step, Steps, Wire,
};

/// Why wires can't be picked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PickError {
    /// No wire is named.
    Nothing,
    /// The signal has no such wire.
    NoSuchWire {
        /// The wire named.
        wire: Index<Wire, u32>,
        /// The wires the signal has.
        width: Count<Wire, u32>,
    },
    /// More wires are named than a signal may have.
    TooWide {
        /// How many.
        wires: Count<Wire, u64>,
    },
}

impl fmt::Display for PickError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Nothing => f.write_str("no wire is picked"),
            Self::NoSuchWire { wire, width } => write!(f, "wire {} of a signal of {} wires", wire.get(), width.get()),
            Self::TooWide { wires } => write!(f, "{} wires picked, more than {}", wires.get(), SIGNAL_WIDTH_MAX.get()),
        }
    }
}

impl Error for PickError {}

/// Wires `wires` of a signal as a signal of their own: its wire 0 is the first of them.
///
/// They may be in any order, and one may be named more than once. A change on no picked wire is no change. Of a joined
/// signal only the parts with a picked wire are left, with their gaps and what is known of them.
pub fn pick(of: Arc<dyn SignalRead>, wires: &[Index<Wire, u32>]) -> Result<Arc<dyn SignalRead>, PickError> {
    let width = of.info().width;
    if wires.is_empty() {
        return Err(PickError::Nothing);
    }
    if wires.len() > SIGNAL_WIDTH_MAX.get() as usize {
        return Err(PickError::TooWide { wires: Count::new(wires.len() as u64) });
    }
    if let Some(wire) = wires.iter().find(|w| w.get() >= width.get()) {
        return Err(PickError::NoSuchWire { wire: *wire, width });
    }
    if wires.len() == width.get() as usize && wires.iter().zip(0..).all(|(w, i)| w.get() == i) {
        return Ok(of);
    }
    if let Some(picked) = of.picked(wires) {
        return Ok(picked);
    }
    let wires = wires.iter().map(|w| w.get()).collect();
    Ok(Arc::new(Picked::new(of, wires)))
}

/// Wires `wires` of `parts` joined: the parts without one left out.
pub(crate) fn of_joined<'p>(
    parts: impl Iterator<Item = (&'p Arc<dyn SignalRead>, Place)>,
    wires: &[Index<Wire, u32>],
) -> Option<Arc<dyn SignalRead>> {
    let parts: Vec<_> = parts.collect();
    // wires of one part in a row are one pick of it
    let mut runs: Vec<(usize, Vec<Index<Wire, u32>>)> = Vec::new();
    for wire in wires {
        let index = parts.partition_point(|(_, p)| p.from() + p.width() <= wire.get());
        let (_, place) = parts.get(index)?;
        let own = Index::new(wire.get() - place.from());
        match runs.last_mut() {
            Some((last, run)) if *last == index => run.push(own),
            _ => runs.push((index, alloc::vec![own])),
        }
    }
    let mut order: Vec<usize> = runs.iter().map(|(index, _)| *index).collect();
    order.sort_unstable();
    order.dedup();
    let is_split = order.len() < runs.len();
    if !is_split {
        let picks = runs.into_iter().map(|(index, run)| pick(Arc::clone(parts.get(index)?.0), &run).ok());
        return join_all(picks.collect::<Option<_>>()?);
    }
    // a part read once though its wires lie apart: each part's wires together, then put in the order asked
    let mut places = Vec::with_capacity(wires.len());
    let mut picks = Vec::with_capacity(order.len());
    let mut taken = 0;
    for index in order {
        let mut own = Vec::new();
        let mut at = 0;
        for (part, run) in &runs {
            if *part == index {
                places.extend((0..run.len()).map(|i| (at + i, (taken + own.len() + i) as u32)));
                own.extend_from_slice(run);
            }
            at += run.len();
        }
        taken += own.len();
        picks.push(pick(Arc::clone(parts.get(index)?.0), &own).ok()?);
    }
    places.sort_unstable();
    let moves = places.into_iter().map(|(_, wire)| wire).collect();
    Some(Arc::new(Picked::new(join_all(picks)?, moves)))
}

/// `signals` as one, a single one as it is.
fn join_all(mut signals: Vec<Arc<dyn SignalRead>>) -> Option<Arc<dyn SignalRead>> {
    if signals.len() == 1 {
        return signals.pop();
    }
    Some(Arc::new(Joined::new(signals).ok()?))
}

/// Wires left out of what another signal reads.
struct Picked {
    of: Arc<dyn SignalRead>,
    info: SignalInfo,
    moves: Moves,
}

impl Picked {
    /// Wires `wires` of `of`, each one it has.
    fn new(of: Arc<dyn SignalRead>, wires: Vec<u32>) -> Self {
        let info = SignalInfo { width: Count::new(wires.len() as u32), ..*of.info() };
        Self { of, info, moves: Moves::new(wires) }
    }
}

impl SignalRead for Picked {
    fn info(&self) -> &SignalInfo {
        &self.info
    }

    fn known_to(&self) -> Tick {
        self.of.known_to()
    }

    fn is_ended(&self) -> bool {
        self.of.is_ended()
    }

    fn changes(&self, range: TickSpan, repeats: Repeats) -> Result<Box<dyn SignalCursor + '_>, ReadError> {
        let facts = PickedFacts {
            cursor: self.of.changes(range, repeats)?,
            moves: &self.moves,
            level: LevelsBuf::zeros(self.info.words()),
            is_narrow: self.info.words() == 1 && self.of.info().words() == 1,
        };
        Ok(Box::new(Steps::new(self, range, repeats, facts)))
    }

    fn picked(&self, wires: &[Index<Wire, u32>]) -> Option<Arc<dyn SignalRead>> {
        let own: Option<Vec<_>> = wires.iter().map(|w| self.moves.wire(w.get()).map(Index::new)).collect();
        pick(Arc::clone(&self.of), &own?).ok()
    }
}

/// The steps of a signal as facts of some of its wires.
struct PickedFacts<'s> {
    cursor: Box<dyn SignalCursor + 's>,
    moves: &'s Moves,
    level: LevelsBuf,
    /// Whether values are a word both before and after
    is_narrow: bool,
}

impl Facts for PickedFacts<'_> {
    fn next(&mut self, into: &mut FactBuf) -> Result<Fact, ReadError> {
        loop {
            return Ok(match self.cursor.next()? {
                Step::Start { level: None, .. } => continue,
                Step::Start { level: Some(level), .. } => {
                    self.moves.take(level, &mut into.level);
                    Fact::Before
                }
                Step::Gap { span, cause, then } => {
                    if let Some(level) = then {
                        self.moves.take(level, &mut into.level);
                    }
                    Fact::Gap { span, cause, is_stated: then.is_some() }
                }
                Step::Changes(changes) => {
                    if self.is_narrow && changes.other.is_none() && changes.strength.is_none() {
                        for (tick, value) in changes.ticks.iter().zip(changes.value) {
                            into.changes.push_word(*tick, self.moves.take_word(*value));
                        }
                    } else {
                        for (tick, level) in changes.iter() {
                            self.moves.take(level, &mut self.level);
                            into.changes.push(tick, self.level.levels());
                        }
                    }
                    Fact::Changes
                }
                Step::Held(_) | Step::End(_) => Fact::Done,
            });
        }
    }
}
