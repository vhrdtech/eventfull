//! Bits moved between the planes of signals: [Place], [Moves].

use alloc::vec::Vec;

use crate::{Levels, LevelsBuf};

/// Where the wires of a part lie in a wider signal.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Place {
    from: u32,
    width: u32,
    /// The part's bits in the only word of a signal of at most 64 wires
    mask: Option<u64>,
}

/// The lowest `n` bits, up to 64.
fn low(n: u32) -> u64 {
    if n >= 64 { u64::MAX } else { (1 << n) - 1 }
}

impl Place {
    /// `width` wires from wire `from` on, of a signal of `of` wires.
    pub(crate) fn new(from: u32, width: u32, of: u32) -> Self {
        let mask = (of <= 64).then(|| low(width) << from);
        Self { from, width, mask }
    }

    /// The first wire of the part.
    pub(crate) fn from(&self) -> u32 {
        self.from
    }

    /// The wires of the part.
    pub(crate) fn width(&self) -> u32 {
        self.width
    }

    /// `word` with value `at` of `value`, a word each, at this place; None in a signal of more words.
    #[inline]
    pub(crate) fn in_word(&self, value: &[u64], at: usize, word: u64) -> Option<u64> {
        let mask = self.mask?;
        Some(word & !mask | value.get(at)? << self.from)
    }

    /// Put `levels` at this place of `into`.
    pub(crate) fn put(&self, levels: Levels<'_>, into: &mut LevelsBuf) {
        let planes = [
            Some(levels.value),
            levels.other,
            levels.strength.map(|s| s.weak),
            levels.strength.map(|s| s.special),
        ];
        for (into, plane) in into.planes_mut().iter_mut().zip(planes) {
            put_bits(plane, self.width, into, self.from);
        }
    }
}

/// Put the first `width` bits of `plane`, zeros where there is none, into `into` from bit `from` on.
fn put_bits(plane: Option<&[u64]>, width: u32, into: &mut [u64], from: u32) {
    let shift = from % 64;
    for i in 0..width.div_ceil(64) {
        let mask = low(width - i * 64);
        let word = plane.and_then(|p| p.get(i as usize)).copied().unwrap_or(0) & mask;
        let at = (from / 64 + i) as usize;
        if let Some(w) = into.get_mut(at) {
            *w = *w & !(mask << shift) | word << shift;
        }
        if shift > 0
            && let Some(w) = into.get_mut(at + 1)
        {
            *w = *w & !(mask >> (64 - shift)) | word >> (64 - shift);
        }
    }
}

/// Wires taken out of a signal, each to a place of its own.
#[derive(Debug, Clone)]
pub(crate) struct Moves {
    /// The wire each place takes
    wires: Vec<u32>,
}

impl Moves {
    /// Place `i` takes wire `wires[i]`.
    pub(crate) fn new(wires: Vec<u32>) -> Self {
        Self { wires }
    }

    /// The wire place `place` takes.
    pub(crate) fn wire(&self, place: u32) -> Option<u32> {
        self.wires.get(place as usize).copied()
    }

    /// The wires of `levels` at their places, into `into`.
    pub(crate) fn take(&self, levels: Levels<'_>, into: &mut LevelsBuf) {
        let planes = [
            Some(levels.value),
            levels.other,
            levels.strength.map(|s| s.weak),
            levels.strength.map(|s| s.special),
        ];
        for (into, plane) in into.planes_mut().iter_mut().zip(planes) {
            into.fill(0);
            let Some(plane) = plane else { continue };
            for (to, wire) in self.wires.iter().enumerate() {
                let bit = plane.get((wire / 64) as usize).map_or(0, |w| w >> (wire % 64) & 1);
                if let Some(w) = into.get_mut(to / 64) {
                    *w |= bit << (to % 64);
                }
            }
        }
    }

    /// The wires of `value`, the one plane of a signal of at most 64 wires, at their places; for at most 64 of them.
    pub(crate) fn take_word(&self, value: u64) -> u64 {
        self.wires.iter().rev().fold(0, |out, wire| out << 1 | value >> (wire % 64) & 1)
    }
}
