//! The grid the frames of an export stand on.

use crate::Ratio;

/// Where frame 0 stands and how far apart the frames are. The side that counts the frames and the one that writes them
/// place each stretch of samples by the same rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameGrid {
    /// The tick of frame 0.
    first: i64,
    /// The ticks from a frame to the next, as a fraction in lowest terms.
    num: i128,
    den: i128,
}

impl FrameGrid {
    /// The grid of `rate` frames per second on a clock of `clock` ticks per second, frame 0 at tick `first`. None where a
    /// part is 0 or the numbers are too large to count with.
    pub fn new(clock: Ratio, rate: Ratio, first: i64) -> Option<Self> {
        let num = u128::from(clock.num).checked_mul(rate.den.into())?;
        let den = u128::from(clock.den).checked_mul(rate.num.into())?;
        if num == 0 || den == 0 {
            return None;
        }
        let common = gcd(num, den);
        let part = |n: u128| i128::try_from(n / common).ok();
        Some(Self { first, num: part(num)?, den: part(den)? })
    }

    /// The same through the sample at `tick`, with frame 0 the first one at or after `start`, else at `tick`.
    pub fn through(clock: Ratio, rate: Ratio, start: Option<i64>, tick: i64) -> Option<Self> {
        let grid = Self::new(clock, rate, tick)?;
        let Some(start) = start else { return Some(grid) };
        // a sample's tick is its place rounded down: it stands before `tick + 1`
        let room = i128::from(tick) + 1 - i128::from(start);
        let before = room.checked_mul(grid.den)?.checked_sub(1)?.div_euclid(grid.num);
        let first = i128::from(tick).checked_sub(before.checked_mul(grid.num)?.div_euclid(grid.den))?;
        Some(Self { first: i64::try_from(first).ok()?, ..grid })
    }

    /// The tick of frame 0.
    pub const fn first(&self) -> i64 {
        self.first
    }

    /// The tick of frame `frame`, rounded down. None where the numbers are too large.
    pub fn tick(&self, frame: u64) -> Option<i64> {
        let ticks = i128::from(frame).checked_mul(self.num)?.div_euclid(self.den);
        i64::try_from(i128::from(self.first).checked_add(ticks)?).ok()
    }

    /// The frame of an unbroken stretch of samples whose first is at `tick`: the nearest one, and none before `end`, the
    /// frame after the stretch before. So a grid that drifted by under a frame never takes a sample's place from another.
    /// None where the numbers are too large.
    pub fn place(&self, tick: i64, end: u64) -> Option<u64> {
        let ticks = i128::from(tick) - i128::from(self.first);
        let nearest = ticks.checked_mul(self.den)?.checked_mul(2)?.checked_add(self.num)?;
        let nearest = nearest.div_euclid(self.num.checked_mul(2)?);
        Some(u64::try_from(nearest.max(0)).ok()?.max(end))
    }

    /// How many frames stand before `tick`, each at its place rounded down, as a sample's tick is. None where the numbers
    /// are too large.
    pub fn frames_before(&self, tick: i64) -> Option<u64> {
        let ticks = (i128::from(tick) - i128::from(self.first)).max(0);
        // frame `n` stands at `n * num / den` rounded down, which is before `ticks` where the exact place is
        u64::try_from(ticks.checked_mul(self.den)?.checked_add(self.num - 1)?.div_euclid(self.num)).ok()
    }
}

/// The greatest common divisor.
const fn gcd(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    const NANOS: Ratio = Ratio { num: 1_000_000_000, den: 1 };

    #[test]
    fn frames_stand_where_their_samples_were_taken() {
        // 3 frames a second: a period of no whole number of ticks
        let grid = FrameGrid::new(NANOS, Ratio { num: 3, den: 1 }, 100).expect("a grid");
        assert_eq!(grid.place(100, 0), Some(0));
        assert_eq!(grid.place(100 + 333_333_333, 0), Some(1));
        assert_eq!(grid.place(100 + 2_000_000_000, 0), Some(6));
        assert_eq!([0, 1, 6].map(|frame| grid.tick(frame)), [100, 333_333_433, 2_000_000_100].map(Some));
        assert_eq!(grid.place(0, 0), Some(0), "never before frame 0");
        assert_eq!(grid.place(100, 4), Some(4), "never over the stretch before");
        assert_eq!([100, 101, 333_333_433, 333_333_434].map(|tick| grid.frames_before(tick)), [0, 1, 1, 2].map(Some));
    }

    #[test]
    fn a_span_begins_with_the_first_frame_in_it() {
        let rate = Ratio { num: 1_000, den: 1 };
        let of = |start, tick| FrameGrid::through(NANOS, rate, start, tick).map(|grid| grid.first());
        assert_eq!(of(None, 5_000_000), Some(5_000_000));
        assert_eq!(of(Some(2_500_000), 5_000_000), Some(3_000_000));
        assert_eq!(of(Some(3_000_000), 5_000_000), Some(3_000_000));
    }

    #[test]
    fn numbers_too_large_are_no_grid() {
        assert_eq!(FrameGrid::new(NANOS, Ratio { num: 0, den: 1 }, 0), None);
        let most = Ratio { num: u64::MAX, den: 1 };
        let least = Ratio { num: 1, den: u64::MAX - 1 };
        assert_eq!(FrameGrid::new(most, least, 0), None);
    }
}
