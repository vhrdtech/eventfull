//! Bits looked at 64 at a time: [Bits] and the channels taken of them, [Channels].

use std::ops::ControlFlow;

/// The samples of a part, their channels' bits side by side.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Bits<'a> {
    pub(crate) bytes: &'a [u8],
    /// The bit of the first channel of the first sample
    pub(crate) first: usize,
    /// Bits of a sample
    pub(crate) lanes: usize,
}

impl Bits<'_> {
    /// The 64 bits from bit `at` on, those past the end 0.
    #[inline]
    fn word(&self, at: usize) -> u64 {
        let at = self.first + at;
        let (byte, shift) = (at / 8, at % 8);
        let rest = self.bytes.get(byte..).unwrap_or_default();
        if let Some((whole, more)) = rest.split_first_chunk::<8>() {
            let high = match (shift, more.first()) {
                (1.., Some(next)) => u64::from(*next) << (64 - shift),
                _ => 0,
            };
            return u64::from_le_bytes(*whole) >> shift | high;
        }
        let mut last = [0; 8];
        for (to, from) in last.iter_mut().zip(rest) {
            *to = *from;
        }
        u64::from_le_bytes(last) >> shift
    }
}

/// Which channels of a series are a signal's wires, the lowest wire first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Channels {
    /// The channel of each wire
    of: Vec<usize>,
    /// Whether they are all channels in order
    is_all: bool,
    /// Those of a sample's bits that are wires, repeated over 64 bits; None where a sample's bits don't repeat so
    mask: Option<u64>,
    /// Whether each channel is a wire
    is_wire: Vec<bool>,
}

impl Channels {
    /// The channels `of` of `lanes`, each below `lanes`.
    pub(crate) fn new(of: Vec<usize>, lanes: usize) -> Self {
        let is_all = of.len() == lanes && of.iter().enumerate().all(|(i, c)| i == *c);
        let mut is_wire = vec![false; lanes];
        for channel in &of {
            if let Some(is) = is_wire.get_mut(*channel) {
                *is = true;
            }
        }
        let mask = (64 % lanes.max(1) == 0).then(|| {
            let bits = is_wire.iter().cycle().take(64).enumerate();
            bits.fold(0, |mask, (i, is)| mask | u64::from(*is) << i)
        });
        Self { of, is_all, mask, is_wire }
    }

    /// The channel of each wire.
    pub(crate) fn of(&self) -> &[usize] {
        &self.of
    }

    /// The wires' levels at sample `i` of `bits` into `level`, a word per 64 wires.
    #[inline]
    pub(crate) fn read(&self, bits: &Bits<'_>, i: usize, level: &mut [u64]) {
        let at = i * bits.lanes;
        if self.is_all {
            let width = self.of.len();
            for (k, word) in level.iter_mut().enumerate() {
                let left = width.saturating_sub(k * 64);
                let mask = if left >= 64 { u64::MAX } else { (1 << left) - 1 };
                *word = bits.word(at + k * 64) & mask;
            }
            return;
        }
        for (word, wires) in level.iter_mut().zip(self.of.chunks(64)) {
            *word = wires.iter().enumerate().fold(0, |w, (i, c)| w | (bits.word(at + c) & 1) << i);
        }
    }

    /// Whether a series of one channel is one wire: each change turns its level over.
    pub(crate) fn is_one(&self) -> bool {
        self.is_all && self.of.len() == 1
    }

    /// The samples of `1..count` in which a wire differs from the sample before, in order, to `f` until it breaks.
    ///
    /// It looks at the samples 64 bits at a time: what differs in no wire is passed over whole.
    #[inline]
    pub(crate) fn changes(&self, bits: &Bits<'_>, count: usize, f: &mut impl FnMut(usize) -> ControlFlow<()>) {
        let lanes = bits.lanes;
        let total = count.saturating_sub(1) * lanes;
        if self.is_one() {
            for at in (0..total).step_by(64) {
                let mut differs = bits.word(at) ^ bits.word(at + 1);
                if total - at < 64 {
                    differs &= (1 << (total - at)) - 1;
                }
                while differs != 0 {
                    if f(at + differs.trailing_zeros() as usize + 1).is_break() {
                        return;
                    }
                    differs &= differs - 1;
                }
            }
            return;
        }
        // bits before it belong to samples given already
        let mut from = 0;
        let mut at = 0;
        while at < total {
            let mut differs = bits.word(at) ^ bits.word(at + lanes);
            if total - at < 64 {
                differs &= (1 << (total - at)) - 1;
            }
            if let Some(mask) = self.mask {
                differs &= mask;
            }
            if from > at {
                differs = if from - at < 64 { differs & u64::MAX << (from - at) } else { 0 };
            }
            while differs != 0 {
                let bit = at + differs.trailing_zeros() as usize;
                if self.mask.is_none() && self.is_wire.get(bit % lanes) != Some(&true) {
                    differs &= differs - 1;
                    continue;
                }
                let sample = bit / lanes + 1;
                from = sample * lanes;
                differs = if from - at < 64 { differs & u64::MAX << (from - at) } else { 0 };
                if f(sample).is_break() {
                    return;
                }
            }
            at += 64;
        }
    }
}

#[cfg(test)]
#[expect(clippy::indexing_slicing, reason = "a test indexes the bits it wrote")]
mod tests {
    use super::*;

    /// A level for bit `i` that repeats nowhere near.
    fn is_set(i: usize) -> bool {
        (i as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 61 == 0
    }

    #[test]
    fn changes_are_found_as_one_by_one() {
        for lanes in [1_usize, 2, 3, 5, 8, 31, 64, 65, 130] {
            for (first, samples) in [(0_usize, 1_usize), (0, 2), (3, 130), (7, 200), (64, 65)] {
                let mut bytes = vec![0u8; (first + samples * lanes).div_ceil(8)];
                for i in 0..samples * lanes {
                    bytes[(first + i) / 8] |= u8::from(is_set(i)) << ((first + i) % 8);
                }
                let bits = Bits { bytes: &bytes, first, lanes };
                for of in [(0..lanes).collect(), vec![lanes - 1], vec![lanes / 2, 0]] {
                    let channels = Channels::new(of.clone(), lanes);
                    let level = |s: usize| -> Vec<bool> { of.iter().map(|c| is_set(s * lanes + c)).collect() };
                    let expected: Vec<usize> = (1..samples).filter(|s| level(*s) != level(s - 1)).collect();
                    let mut found = Vec::new();
                    channels.changes(&bits, samples, &mut |s| {
                        found.push(s);
                        ControlFlow::Continue(())
                    });
                    assert_eq!(found, expected, "{lanes} lanes from bit {first}, wires {of:?}");
                    let mut words = vec![0; of.len().div_ceil(64)];
                    for s in 0..samples {
                        channels.read(&bits, s, &mut words);
                        let read: Vec<bool> = (0..of.len()).map(|w| words[w / 64] >> (w % 64) & 1 == 1).collect();
                        assert_eq!(read, level(s), "sample {s} of {lanes} lanes, wires {of:?}");
                    }
                }
            }
        }
    }
}
