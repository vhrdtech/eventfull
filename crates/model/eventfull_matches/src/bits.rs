//! A set of the ordinals of one block, in the smallest of four forms.

use alloc::boxed::Box;
use alloc::vec::Vec;

/// The shift of a block's ordinals: a block holds `1 << BLOCK_SHIFT` of them.
pub(crate) const BLOCK_SHIFT: u32 = 12;
/// The ordinals of a block.
pub(crate) const BLOCK: u32 = 1 << BLOCK_SHIFT;
/// The words of a block's bits.
const WORDS: usize = (BLOCK / u64::BITS) as usize;
/// Up to this many ordinals are kept as a list, past it as bits: where the two take the same bytes.
const FEW_MAX: usize = WORDS * size_of::<u64>() / size_of::<u16>();

/// The bits of a block, one an ordinal.
pub(crate) type Words = [u64; WORDS];

/// The bits of `from..to`, ordinals of a block.
fn mask(word: usize, (from, to): (u32, u32)) -> u64 {
    let first = u32::try_from(word).unwrap_or(BLOCK) * u64::BITS;
    let lo = from.saturating_sub(first).min(u64::BITS);
    let hi = to.saturating_sub(first).min(u64::BITS);
    if lo >= hi {
        return 0;
    }
    (u64::MAX >> (u64::BITS - (hi - lo))) << lo
}

/// Puts `on` at each ordinal of `from..to` of `words`.
pub(crate) fn put(words: &mut Words, range: (u32, u32), on: bool) {
    for (i, w) in words.iter_mut().enumerate() {
        let m = mask(i, range);
        if on { *w |= m } else { *w &= !m }
    }
}

/// Puts ordinal `o` of a block into `words`.
pub(crate) fn put_one(words: &mut Words, o: u32) {
    if let Some(w) = words.get_mut((o / u64::BITS) as usize) {
        *w |= 1 << (o % u64::BITS);
    }
}

/// Some ordinals of a block.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) enum BlockSet {
    /// None of them.
    #[default]
    None,
    /// Every one.
    All,
    /// Up to [FEW_MAX], ascending.
    Few(Box<[u16]>),
    /// A bit each, and how many are set.
    Bits(u16, Box<Words>),
}

impl BlockSet {
    /// The set of `words`.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "ordinals of a block and their count, at most 4095 here"
    )]
    pub(crate) fn of(words: &Words) -> Self {
        let n: u32 = words.iter().map(|w| w.count_ones()).sum();
        if n == 0 {
            return Self::None;
        }
        if n == BLOCK {
            return Self::All;
        }
        if n as usize > FEW_MAX {
            return Self::Bits(n as u16, Box::new(*words));
        }
        let mut few = Vec::with_capacity(n as usize);
        for (first, w) in (0_u32..).step_by(u64::BITS as usize).zip(words) {
            let mut left = *w;
            while left != 0 {
                few.push((first + left.trailing_zeros()) as u16);
                left &= left - 1;
            }
        }
        Self::Few(few.into())
    }

    /// Its bits.
    pub(crate) fn words(&self) -> Words {
        let mut out = [0; WORDS];
        match self {
            Self::None => {}
            Self::All => out = [u64::MAX; WORDS],
            Self::Few(few) => few.iter().for_each(|o| put_one(&mut out, u32::from(*o))),
            Self::Bits(_, words) => out = **words,
        }
        out
    }

    /// How many it holds.
    #[expect(clippy::cast_possible_truncation, reason = "at most the ordinals of a block")]
    pub(crate) fn count(&self) -> u32 {
        match self {
            Self::None => 0,
            Self::All => BLOCK,
            Self::Few(few) => few.len() as u32,
            Self::Bits(n, _) => u32::from(*n),
        }
    }

    /// How many of `from..to` it holds.
    #[expect(clippy::cast_possible_truncation, reason = "at most the ordinals of a block")]
    pub(crate) fn count_in(&self, (from, to): (u32, u32)) -> u32 {
        match self {
            Self::None => 0,
            Self::All => to.saturating_sub(from),
            Self::Few(few) => {
                let at = |o: u32| few.partition_point(|x| u32::from(*x) < o) as u32;
                at(to).saturating_sub(at(from))
            }
            Self::Bits(_, words) => words.iter().enumerate().map(|(i, w)| (w & mask(i, (from, to))).count_ones()).sum(),
        }
    }

    /// The first it holds at or after `from`.
    pub(crate) fn at_or_after(&self, from: u32) -> Option<u32> {
        match self {
            Self::None => None,
            Self::All => (from < BLOCK).then_some(from),
            Self::Few(few) => few.get(few.partition_point(|x| u32::from(*x) < from)).map(|o| u32::from(*o)),
            Self::Bits(_, words) => (0_u32..)
                .step_by(u64::BITS as usize)
                .zip(words.iter().enumerate())
                .skip((from / u64::BITS) as usize)
                .map(|(first, (i, w))| (first, w & mask(i, (from, BLOCK))))
                .find(|(_, w)| *w != 0)
                .map(|(first, w)| first + w.trailing_zeros()),
        }
    }

    /// The last it holds before `to`.
    pub(crate) fn before(&self, to: u32) -> Option<u32> {
        match self {
            Self::None => None,
            Self::All => to.min(BLOCK).checked_sub(1),
            Self::Few(few) => few
                .partition_point(|x| u32::from(*x) < to)
                .checked_sub(1)
                .and_then(|i| few.get(i))
                .map(|o| u32::from(*o)),
            Self::Bits(_, words) => {
                let bits = words.iter().enumerate().map(|(i, w)| (i, w & mask(i, (0, to))));
                let (i, w) = bits.rev().find(|(_, w)| *w != 0)?;
                Some(u32::try_from(i).ok()? * u64::BITS + (u64::BITS - 1 - w.leading_zeros()))
            }
        }
    }

    /// Its bytes on the heap.
    pub(crate) fn heap_bytes(&self) -> usize {
        match self {
            Self::None | Self::All => 0,
            Self::Few(few) => size_of_val(&**few),
            Self::Bits(_, words) => size_of_val(&**words),
        }
    }
}
