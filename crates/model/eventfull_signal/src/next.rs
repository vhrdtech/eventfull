//! Which of many comes next: [Next], a tree of the least.

use alloc::vec::Vec;

/// The key of a part with nothing left: behind every other.
pub(crate) const NOTHING: u128 = u128::MAX;

/// The next event of each part, the earliest at hand; a new one costs a step per doubling of the parts.
///
/// A key is, from the top: the tick, the round within the tick, the part. So no two are equal, and the part comes with
/// the least.
#[derive(Debug)]
pub(crate) struct Next {
    /// The least of each pair, the least of all at 1; the parts' own from `leaves` on
    keys: Vec<u128>,
    leaves: usize,
}

/// The key of part `part` whose next event is at `tick`, in round `round` of that tick.
pub(crate) fn key(tick: i64, round: u32, part: usize) -> u128 {
    let tick = tick.cast_unsigned() ^ 1 << 63;
    u128::from(tick) << 64 | u128::from(round) << 32 | part as u128
}

/// The tick of a key.
pub(crate) fn tick_of(key: u128) -> i64 {
    ((key >> 64) as u64 ^ 1 << 63).cast_signed()
}

/// The part of a key.
pub(crate) fn part_of(key: u128) -> usize {
    (key & u128::from(u32::MAX)) as usize
}

impl Next {
    /// `parts` parts, nothing next in any.
    pub(crate) fn new(parts: usize) -> Self {
        let leaves = parts.next_power_of_two();
        Self { keys: alloc::vec![NOTHING; leaves * 2], leaves }
    }

    /// The tick of the next of part `part`.
    pub(crate) fn tick(&self, part: usize) -> i64 {
        tick_of(self.keys.get(self.leaves + part).copied().unwrap_or(NOTHING))
    }

    /// The least key.
    #[inline]
    pub(crate) fn least(&self) -> u128 {
        self.keys.get(1).copied().unwrap_or(NOTHING)
    }

    /// Put `key` as the next of part `part`.
    #[inline]
    pub(crate) fn set(&mut self, part: usize, key: u128) {
        let mut at = self.leaves + part;
        let mut least = key;
        if let Some(k) = self.keys.get_mut(at) {
            *k = key;
        }
        while at > 1 {
            least = least.min(self.keys.get(at ^ 1).copied().unwrap_or(NOTHING));
            at /= 2;
            if let Some(k) = self.keys.get_mut(at) {
                *k = least;
            }
        }
    }
}
