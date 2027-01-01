//! The levels in force of every signal of a bank at one tick: [Force], over the places [Places] gives each signal.

use std::sync::Arc;

use ww_tape::levels::{BankShape, Planes, Signal, Strength};

/// Whether two levels are the same, a plane left out being 0.
pub(crate) fn is_equal(a: Planes<'_>, b: Planes<'_>) -> bool {
    let same = |(a, b): (Option<&[u64]>, Option<&[u64]>)| match (a, b) {
        (Some(a), Some(b)) => a == b,
        (Some(p), None) | (None, Some(p)) => p.iter().all(|w| *w == 0),
        (None, None) => true,
    };
    a.by_number().into_iter().zip(b.by_number()).all(same)
}

/// The planes `other`, `weak` and `special`, one after the other.
pub(crate) fn upper(levels: Planes<'_>) -> [Option<&[u64]>; 3] {
    let [_, other, weak, special] = levels.by_number();
    [other, weak, special]
}

/// A plane without a bit set as none.
pub(crate) fn used(plane: &[u64]) -> Option<&[u64]> {
    plane.iter().any(|w| *w != 0).then_some(plane)
}

/// The signals of a bank, and where the words of each lie in a plane of all.
#[derive(Debug)]
pub(crate) struct Places {
    pub shape: Arc<BankShape>,
    /// The words before each signal, then all of them. A bank has at most 16 Mi wires, so they fit
    starts: Vec<u32>,
}

impl Places {
    pub fn new(shape: Arc<BankShape>) -> Self {
        let mut starts = Vec::with_capacity(shape.signals().len() + 1);
        let mut words = 0u32;
        starts.push(words);
        for signal in shape.signals() {
            words += u32::try_from(signal.width.words()).expect("a signal has at most 1024 words");
            starts.push(words);
        }
        Self { shape, starts }
    }

    pub fn signal(&self, signal: u32) -> Option<Signal> {
        self.shape.signal(signal)
    }

    fn of(&self, signal: usize) -> std::ops::Range<usize> {
        let at = |i: usize| self.starts.get(i).copied().expect("a signal of the bank") as usize;
        at(signal)..at(signal + 1)
    }

    fn words(&self) -> usize {
        self.starts.last().copied().unwrap_or(0) as usize
    }
}

/// A bit per signal.
#[derive(Debug, Clone, Default)]
pub(crate) struct Bits(Vec<u64>);

impl Bits {
    pub fn new(signals: usize) -> Self {
        Self(vec![0; signals.div_ceil(64)])
    }

    pub fn has(&self, signal: usize) -> bool {
        self.0.get(signal / 64).is_some_and(|w| w >> (signal % 64) & 1 == 1)
    }

    pub fn set(&mut self, signal: usize, on: bool) {
        let word = self.0.get_mut(signal / 64).expect("a signal of the bank");
        let bit = 1 << (signal % 64);
        if on { *word |= bit } else { *word &= !bit }
    }

    pub fn is_empty(&self) -> bool {
        self.0.iter().all(|w| *w == 0)
    }

    pub fn clear(&mut self) {
        self.0.fill(0);
    }

    /// The signals whose bit is set, in order.
    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.0.iter().enumerate().flat_map(|(i, word)| {
            let mut left = *word;
            std::iter::from_fn(move || {
                let bit = (left != 0).then(|| left.trailing_zeros() as usize)?;
                left &= left - 1;
                Some(i * 64 + bit)
            })
        })
    }
}

/// The levels of each signal of a bank at one tick, where they are known.
#[derive(Debug, Clone)]
pub(crate) struct Force {
    places: Arc<Places>,
    value: Vec<u64>,
    /// Each empty until a signal has a level that needs it
    upper: [Vec<u64>; 3],
    known: Bits,
}

impl Force {
    /// No level known.
    pub fn new(places: Arc<Places>) -> Self {
        Self {
            value: vec![0; places.words()],
            upper: Default::default(),
            known: Bits::new(places.shape.signals().len()),
            places,
        }
    }

    pub fn is_known(&self, signal: usize) -> bool {
        self.known.has(signal)
    }

    /// The signals whose level is known, in order.
    pub fn known(&self) -> impl Iterator<Item = usize> + '_ {
        self.known.iter()
    }

    /// The level of signal `signal`; None where it is not known.
    pub fn level(&self, signal: usize) -> Option<Planes<'_>> {
        if !self.is_known(signal) {
            return None;
        }
        let at = self.places.of(signal);
        let [other, weak, special] = self.upper.each_ref().map(|p| p.get(at.clone()));
        Some(Planes {
            value: self.value.get(at)?,
            other,
            strength: weak.zip(special).map(|(weak, special)| Strength { weak, special }),
        })
    }

    /// The level of signal `signal` is `level` from here on, None for not known.
    pub fn set(&mut self, signal: usize, level: Option<Planes<'_>>) {
        self.known.set(signal, level.is_some());
        let Some(level) = level else { return };
        let at = self.places.of(signal);
        self.value.get_mut(at.clone()).expect("words of the bank").copy_from_slice(level.value);
        let from = upper(level);
        // the strength planes come and go together
        let is_strong = from.iter().skip(1).flatten().any(|p| used(p).is_some());
        for (i, (held, from)) in self.upper.iter_mut().zip(from).enumerate() {
            let needed = if i == 0 { from.and_then(used).is_some() } else { is_strong };
            if held.is_empty() {
                if !needed {
                    continue;
                }
                held.resize(self.value.len(), 0);
            }
            let held = held.get_mut(at.clone()).expect("words of the bank");
            match from {
                Some(from) => held.copy_from_slice(from),
                None => held.fill(0),
            }
        }
    }
}
