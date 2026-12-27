//! A fast hash for what a layout looks up for every item it draws: the item's place and its bytes, both of the store read
//! here. It does not hold against keys chosen to collide.

use std::hash::Hasher;

/// Odd, its bits evenly spread: the fraction of the golden ratio.
const SPREAD: u64 = 0x9e37_79b9_7f4a_7c15;
/// The state before the first word: the fraction of pi.
const START: u64 = 0x243f_6a88_85a3_08d3;

/// Folds each word into its state by a multiplication, high half onto low half.
#[derive(Debug, Clone, Copy)]
pub(super) struct FoldHasher(u64);

impl Default for FoldHasher {
    fn default() -> Self {
        Self(START)
    }
}

impl FoldHasher {
    fn fold(&mut self, word: u64) {
        let wide = u128::from(self.0 ^ word) * u128::from(SPREAD);
        #[expect(clippy::cast_possible_truncation, reason = "both halves are folded together")]
        let folded = (wide as u64) ^ ((wide >> 64) as u64);
        // a state of zero would forget what came before
        self.0 = folded.wrapping_add(START);
    }
}

impl Hasher for FoldHasher {
    fn write(&mut self, bytes: &[u8]) {
        let (words, rest) = bytes.as_chunks::<8>();
        for word in words {
            self.fold(u64::from_le_bytes(*word));
        }
        if !rest.is_empty() {
            let mut last = [0; 8];
            last.iter_mut().zip(rest).for_each(|(to, from)| *to = *from);
            self.fold(u64::from_le_bytes(last));
        }
    }

    fn write_u32(&mut self, n: u32) {
        self.fold(n.into());
    }

    fn write_u64(&mut self, n: u64) {
        self.fold(n);
    }

    fn write_i64(&mut self, n: i64) {
        self.fold(n.cast_unsigned());
    }

    fn write_usize(&mut self, n: usize) {
        self.fold(n as u64);
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::hash::Hash;

    use super::*;

    fn hash(of: impl Hash) -> u64 {
        let mut h = FoldHasher::default();
        of.hash(&mut h);
        h.finish()
    }

    #[test]
    fn items_that_differ_in_one_bit_or_in_length_hash_apart() {
        let bytes: Vec<u8> = (0..40).collect();
        let mut seen = HashSet::from([
            hash((&bytes[..], 7_i64, 0_u32)),
            hash((&bytes[..], 8_i64, 0_u32)),
            hash((&bytes[..], 7_i64, 1_u32)),
        ]);
        assert_eq!(seen.len(), 3, "the start and the flags count");
        for (at, bit) in (0..bytes.len()).flat_map(|at| (0..8).map(move |bit| (at, bit))) {
            let mut other = bytes.clone();
            *other.get_mut(at).expect("a byte") ^= 1 << bit;
            assert!(seen.insert(hash((&other[..], 7_i64, 0_u32))), "bit {bit} of byte {at}");
        }
        for len in 0..bytes.len() {
            let short = bytes.get(..len).expect("a part");
            assert!(seen.insert(hash((short, 7_i64, 0_u32))), "{len} bytes");
        }
        assert!(
            seen.insert(hash((&[0_u8; 3][..], 7_i64, 0_u32))) && seen.insert(hash((&[0_u8; 4][..], 7_i64, 0_u32))),
            "zeros by their count"
        );
    }

    #[test]
    fn ordinals_in_a_row_spread_over_the_places_of_a_map() {
        // a map of the standard library takes the place from the low bits and a tag from the high ones
        let hashes: Vec<u64> = (0..1024_u64).map(|o| hash((0_usize, o))).collect();
        let low: HashSet<u64> = hashes.iter().map(|h| h % 1024).collect();
        let high: HashSet<u64> = hashes.iter().map(|h| h >> 57).collect();
        assert!(low.len() > 512 && high.len() > 100, "{} places, {} tags", low.len(), high.len());
    }
}
