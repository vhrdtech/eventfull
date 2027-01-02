//! The speed of a play (IX-22, TL-397): an exact ratio of time in the data to time on the wall, either way, and the
//! ladder below real time.

use core::fmt;

use eventfull_time::{ExactTicks, FloatSecs, Moment, Ratio64, Ticks};

use crate::ruler::MINUS;
use crate::time_text::duration_of;

/// The highest top speed a transport takes, in times real time: the largest [Speed].
pub const SPEED_LIMIT: u8 = i8::MAX.unsigned_abs();

/// How many times slower than real time [Speed::SLOWEST] is: 1 ns of data a second.
const SLOWEST_PARTS: u64 = 1_000_000_000;

/// The largest number of a ratio written as a fraction, "1/100"; past it the data's time per second says more.
const FRACTION_MAX: u64 = 100;

/// The parts of a second the time played is counted in, as a power of two: about 0.23 ns.
const ELAPSED_PART_BITS: u32 = 32;

/// A play speed: an exact ratio to real time from [Speed::SLOWEST] to [SPEED_LIMIT], forward or in reverse (IX-22, TL-397).
///
/// Its text is what a person wants to know: "2×", "1/5×", and far below real time the data's time per second, "1 µs/s".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Speed {
    ratio: Ratio64,
    reverse: bool,
}

/// Why a ratio is no [Speed].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeedError {
    /// Past [SPEED_LIMIT] times real time.
    TooFast,
    /// Below [Speed::SLOWEST].
    TooSlow,
}

impl fmt::Display for SpeedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooFast => write!(f, "a speed is past {SPEED_LIMIT} times real time"),
            Self::TooSlow => f.write_str("a speed is below 1 ns of data per second"),
        }
    }
}

impl std::error::Error for SpeedError {}

impl Speed {
    /// Forward in real time.
    pub const FORWARD: Self = Self { ratio: Ratio64::ONE, reverse: false };
    /// Backward in real time.
    pub const REVERSE: Self = Self { ratio: Ratio64::ONE, reverse: true };
    /// The slowest forward: 1 ns of data per second.
    pub const SLOWEST: Self = Self {
        ratio: Ratio64::new(1, SLOWEST_PARTS).expect("neither part is 0"),
        reverse: false,
    };

    /// The speed `times` real time, negative in reverse; none for 0 and for `i8::MIN`, past [SPEED_LIMIT].
    pub fn new(times: i8) -> Option<Self> {
        let ratio = Ratio64::int(u64::from(times.unsigned_abs()))?;
        (times != i8::MIN).then_some(Self { ratio, reverse: times < 0 })
    }

    /// The speed of `ratio` seconds of data per second, backward where `reverse`.
    ///
    /// # Errors
    ///
    /// A ratio past [SPEED_LIMIT] or below [Self::SLOWEST].
    pub fn of(ratio: Ratio64, reverse: bool) -> Result<Self, SpeedError> {
        let (num, den) = wide(ratio);
        if num > den * u128::from(SPEED_LIMIT) {
            return Err(SpeedError::TooFast);
        }
        if num * u128::from(SLOWEST_PARTS) < den {
            return Err(SpeedError::TooSlow);
        }
        Ok(Self { ratio, reverse })
    }

    /// Seconds of data per second, either way.
    pub fn ratio(self) -> Ratio64 {
        self.ratio
    }

    /// Times real time, negative in reverse, where it is a whole number of them. None else: a player that knows whole speeds
    /// alone refuses it ([SlowPlay::Refused](crate::SlowPlay::Refused)).
    pub fn whole(self) -> Option<i8> {
        let (num, den) = self.ratio.parts();
        let times = i8::try_from(num).ok().filter(|_| den == 1)?;
        Some(if self.reverse { -times } else { times })
    }

    /// Times real time rounded to an `f64`, negative in reverse: for drawing, and for a clock that is a float itself.
    pub fn lossy(self) -> f64 {
        let (num, den) = self.ratio.parts();
        let times = num as f64 / den as f64;
        if self.reverse { -times } else { times }
    }

    /// Whether it plays backward.
    pub fn is_reverse(self) -> bool {
        self.reverse
    }

    /// The same speed the other way.
    #[must_use]
    pub fn turned(self) -> Self {
        Self { reverse: !self.reverse, ..self }
    }

    /// One step slower the same way: above real time the next whole number of times, from there down the ladder 1/2, 1/5,
    /// 1/10 and on. None at [Self::SLOWEST].
    pub fn slower(self) -> Option<Self> {
        let (num, den) = self.ratio.parts();
        let ratio = if num > den {
            Ratio64::int(num.div_ceil(den) - 1)
        } else {
            let (num, den) = wide(self.ratio);
            let below = rungs().find(|&d| num * u128::from(d) > den)?;
            Ratio64::new(1, below)
        };
        Some(Self { ratio: ratio?, ..self })
    }

    /// One step faster the same way, back up as [Self::slower] goes down, at most `top` times real time.
    fn faster(self, top: i8) -> Self {
        let (num, den) = self.ratio.parts();
        let ratio = if num >= den {
            Ratio64::int((num / den + 1).min(u64::from(top.unsigned_abs())))
        } else {
            let (num, den) = wide(self.ratio);
            // real time is the first rung, above every slower speed
            rungs().take_while(|&d| num * u128::from(d) < den).last().and_then(|d| Ratio64::new(1, d))
        };
        Self { ratio: ratio.unwrap_or(Ratio64::ONE), ..self }
    }

    /// One step from `from`, none being paused, toward backward (`reverse`) or forward: faster that way up to `top` times,
    /// above 0; slower the other way, and at real time and below it round at the same speed.
    pub(crate) fn toward(from: Option<Self>, reverse: bool, top: i8) -> Self {
        let Some(at) = from else {
            return Self { reverse, ..Self::FORWARD };
        };
        if at.reverse == reverse {
            return at.faster(top);
        }
        let (num, den) = at.ratio.parts();
        if num > den { at.slower().unwrap_or(at) } else { at.turned() }
    }

    /// The speed, or `top` times real time the same way where it is faster.
    pub(crate) fn at_most(self, top: i8) -> Self {
        let top = u64::from(top.unsigned_abs());
        let (num, den) = wide(self.ratio);
        match Ratio64::int(top) {
            Some(ratio) if num > den * u128::from(top) => Self { ratio, ..self },
            _ => self,
        }
    }

    /// Where a play from `from` stands after `elapsed`, on a clock of `per_second` ticks: the start and the time played times
    /// the ratio, exactly, the time played counted in 2^-32 s. None past the clock's ends, and where the numbers have no
    /// exact sum.
    pub fn reach(self, from: Moment, elapsed: FloatSecs, per_second: Ratio64) -> Option<Moment> {
        let parts = elapsed.get().max(0.0) * f64::from(ELAPSED_PART_BITS).exp2();
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "not below 0, and one past u128 overflows below"
        )]
        let parts = parts as u128;
        let ((num, den), (rate, rate_den)) = (wide(self.ratio), wide(per_second));
        let num = parts.checked_mul(num)?.checked_mul(rate)?;
        let den = den.checked_mul(rate_den)?.checked_mul(1 << ELAPSED_PART_BITS)?;
        let gone = ExactTicks::new(Ticks(i64::try_from(num / den).ok()?), num % den, den).ok()?;
        let at = if self.reverse {
            from.checked_sub(gone)
        } else {
            from.checked_add(gone)
        };
        at.ok()
    }
}

impl fmt::Display for Speed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.reverse {
            write!(f, "{MINUS}")?;
        }
        match self.ratio.parts() {
            (num, 1) => write!(f, "{num}×"),
            (num, den) if num.max(den) <= FRACTION_MAX => write!(f, "{num}/{den}×"),
            (num, den) => write!(f, "{}/s", duration_of(i128::from(num), i128::from(den)).brief()),
        }
    }
}

/// The parts of `r`, with room to multiply.
fn wide(r: Ratio64) -> (u128, u128) {
    let (num, den) = r.parts();
    (u128::from(num), u128::from(den))
}

/// The ladder from real time down: how many times slower each rung is, 1, 2, 5, 10 and on to [SLOWEST_PARTS].
fn rungs() -> impl Iterator<Item = u64> {
    let decades = core::iter::successors(Some(1_u64), |d| d.checked_mul(10)).take_while(|&d| d <= SLOWEST_PARTS);
    decades.flat_map(|d| [d, 2 * d, 5 * d]).take_while(|&d| d <= SLOWEST_PARTS)
}
