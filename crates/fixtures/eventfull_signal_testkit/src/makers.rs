//! From a model to a signal: [Maker].

use std::sync::Arc;

use eventfull_signal::{Alphabet, GapCause, Level, Levels, LevelsBuf, MemorySignal, SignalRead, Strength, joined};
use eventfull_time::{Tick, Ticks};

use crate::{Model, Random, Shape, Slot, Value};

/// How a test makes the signal it checks.
pub trait Maker: Sync {
    /// The signal that `model` says, held as the maker holds signals.
    fn make(&self, model: &Model) -> Arc<dyn SignalRead>;

    /// The shapes of the random models it is given.
    fn shapes(&self) -> Vec<Shape>;

    /// The most levels its signals may have.
    fn alphabet(&self) -> Alphabet {
        Alphabet::Nine
    }

    /// The cause its signals give for a gap of cause `cause`; `is_last` for one that nothing known follows.
    fn cause(&self, cause: GapCause, is_last: bool) -> GapCause {
        let _ = is_last;
        cause
    }

    /// How late a change of the signal of `model` may be told.
    fn early(&self, model: &Model) -> Ticks {
        model.info.early
    }

    /// Whether a signal that still grows may end in a gap: else one that does has ended.
    fn may_grow_from_gap(&self) -> bool {
        true
    }

    /// `model` with the causes, the lateness and the end its signals have.
    fn as_held(&self, mut model: Model) -> Model {
        let mut is_last = true;
        for slot in model.slots.iter_mut().rev() {
            match slot {
                Slot::Gap { cause, .. } => {
                    *cause = if *cause == model.before {
                        *cause
                    } else {
                        self.cause(*cause, is_last)
                    }
                }
                Slot::Known(_) => is_last = false,
            }
        }
        model.info.early = self.early(&model);
        model.is_ended |= !self.may_grow_from_gap() && matches!(model.slots.last(), Some(Slot::Gap { .. }));
        model
    }

    /// Whether a gap is one of every wire, whichever are picked.
    fn has_whole_gaps(&self) -> bool {
        true
    }

    /// Random models of each shape.
    fn models_per_shape(&self) -> u64 {
        40
    }
}

/// Planes of words with the levels of `value`.
pub(crate) fn planes(value: &[Level]) -> [Vec<u64>; 4] {
    let mut planes = std::array::from_fn(|_| vec![0; value.len().div_ceil(64)]);
    for (wire, level) in value.iter().enumerate() {
        for (bit, plane) in planes.iter_mut().enumerate() {
            plane[wire / 64] |= u64::from(level.code() >> bit & 1) << (wire % 64);
        }
    }
    planes
}

/// `value` as the levels a signal takes.
pub(crate) fn levels_of(value: &[Level]) -> LevelsBuf {
    let [bits, other, weak, special] = planes(value);
    let mut out = LevelsBuf::default();
    out.set(Levels {
        value: &bits,
        other: Some(&other),
        strength: Some(Strength { weak: &weak, special: &special }),
    });
    out
}

/// `model` as a signal in memory.
///
/// # Panics
///
/// Where the model holds what no signal does.
pub fn memory(model: &Model) -> MemorySignal {
    let mut signal = MemorySignal::new(model.info).expect("a width a signal may have");
    let mut is_known = false;
    for (tick, slot) in model.slots.iter().enumerate() {
        let at = Tick(tick as i64);
        match slot {
            Slot::Gap { cause, .. } => {
                if is_known {
                    signal.lose(at, *cause).expect("a gap");
                }
                is_known = false;
            }
            Slot::Known(values) => {
                for value in values {
                    let level = levels_of(value);
                    if is_known {
                        signal.change(at, level.levels()).expect("a change");
                    } else {
                        signal.start(at, level.levels()).expect("a start");
                    }
                    is_known = true;
                }
            }
        }
    }
    let end = Tick(model.known_to());
    if model.is_ended { signal.end(end) } else { signal.hold_to(end) }.expect("the end lies last");
    signal
}

/// Signals held in memory.
#[derive(Debug, Clone, Copy, Default)]
pub struct MemoryMaker;

impl Maker for MemoryMaker {
    fn make(&self, model: &Model) -> Arc<dyn SignalRead> {
        Arc::new(memory(model))
    }

    fn shapes(&self) -> Vec<Shape> {
        let base = Shape {
            width: 1,
            alphabet: Alphabet::Two,
            ticks: 40,
            several: 1,
            step: 1,
            gap_every: 12,
        };
        vec![
            base,
            Shape { width: 5, alphabet: Alphabet::Nine, several: 3, ..base },
            Shape {
                width: 70,
                alphabet: Alphabet::Four,
                several: 2,
                ticks: 30,
                ..base
            },
            Shape { width: 128, gap_every: 0, ticks: 30, ..base },
        ]
    }
}

/// Signals joined from parts another maker holds: each model is cut into parts by its wires, and of each gap only some
/// parts know.
#[derive(Debug, Clone, Copy, Default)]
pub struct JoinedMaker<M>(pub M);

/// The parts of `model`, and what each does while only others are in a gap.
fn split(model: &Model, random: &mut Random) -> Vec<Model> {
    let width = model.info.width.get() as usize;
    let cut = 1 + random.below(width - 1);
    let mut ranges = vec![0..cut, cut..width];
    if width - cut > 1 && random.one_in(2) {
        let second = cut + 1 + random.below(width - cut - 1);
        ranges = vec![0..cut, cut..second, second..width];
    }
    let mut parts: Vec<Model> = ranges.iter().map(|r| model.pick(&r.clone().collect::<Vec<_>>())).collect();
    let mut at = 0;
    while at < model.slots.len() {
        if model.is_known(at as i64) {
            at += 1;
            continue;
        }
        let end = (at..model.slots.len()).find(|t| model.is_known(*t as i64)).unwrap_or(model.slots.len());
        // what comes before the start is every part's gap
        if at > 0 {
            let keeper = random.below(parts.len());
            fill(&mut parts[keeper], at, end);
        }
        at = end;
    }
    parts
}

/// Let `part` be known over the gap `[at, end)` of the whole: it goes at once to the level it has behind it.
fn fill(part: &mut Model, at: usize, end: usize) {
    let before = part.level_before(at as i64).expect("known before the gap");
    let behind: Value = match part.slots.get(end) {
        Some(Slot::Known(values)) => values[0].clone(),
        _ => before.clone(),
    };
    for slot in &mut part.slots[at..end] {
        *slot = Slot::Known(Vec::new());
    }
    if behind != before {
        // where a sample may lie
        let within = at + part.step as usize - 1;
        assert!(within < end, "a gap of a model holds a step");
        part.slots[within] = Slot::Known(vec![behind]);
    }
    if let Some(Slot::Known(values)) = part.slots.get_mut(end) {
        values.remove(0);
    }
}

impl<M: Maker> Maker for JoinedMaker<M> {
    fn make(&self, model: &Model) -> Arc<dyn SignalRead> {
        assert!(model.info.width.get() > 1, "a joined signal has two wires at least");
        let mut random = Random::new(model.slots.len() as u64 ^ u64::from(model.info.width.get()) << 32);
        let parts: Vec<_> = split(model, &mut random).iter().map(|part| self.0.make(part)).collect();
        joined(&parts).expect("parts of one clock")
    }

    fn shapes(&self) -> Vec<Shape> {
        // which part changed first within a tick is not known: a model of several changes a tick is not told apart
        let wide = |s: Shape| Shape { width: s.width.max(2), several: 1, ..s };
        self.0.shapes().into_iter().map(wide).collect()
    }

    fn alphabet(&self) -> Alphabet {
        self.0.alphabet()
    }

    fn cause(&self, cause: GapCause, is_last: bool) -> GapCause {
        self.0.cause(cause, is_last)
    }

    fn early(&self, model: &Model) -> Ticks {
        self.0.early(model)
    }

    fn may_grow_from_gap(&self) -> bool {
        self.0.may_grow_from_gap()
    }

    fn has_whole_gaps(&self) -> bool {
        false
    }

    fn models_per_shape(&self) -> u64 {
        self.0.models_per_shape()
    }
}
