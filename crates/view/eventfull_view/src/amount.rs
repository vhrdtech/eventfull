//! Sizes in bytes and rates over exact_units' [Field]: [Size], [sample_rate] and [item_rate], the one writer of each
//! (TL-324).

use std::fmt;

use eventfull_time::{Clock, Period};
use exact_units::format::{Decimals, Field, Held, SignPlace, Value};
use exact_units::units::{Byte, Hertz};
use exact_units::{Fraction, Prefix, Unit as _};

use crate::series::DisplayUnit;

/// The significant digits of a size where no lane sets them.
const SIZE_DIGITS: u8 = 3;
/// The significant digits of a sample rate, which tell 44.1 from 44.12 kS/s.
const RATE_DIGITS: u8 = 4;
/// The first size that has a prefix.
const KILO: u64 = 1_000;

/// A size in bytes: "916 B", "~12.3 kB", "2 GB".
///
/// Its `Display` is a still text, a card's or an overview's: at most three significant digits, "~" before a size that has
/// more. A lane's label, a panel and a readout take [Self::label], [Self::within] and [Self::steady].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size(pub u64);

/// How a [SizeText] is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    /// To this many digits, a "~" where rounded.
    Still(u8),
    /// To this many digits, always all of them.
    Label(u8),
    /// In the prefix, decimals and width of this larger size.
    Within(u64),
    /// At one width for every size.
    Steady,
}

/// A [Size] in one of its forms: written whole by its `Display`, or its [value](Self::value) and [unit](Self::unit)
/// apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SizeText {
    bytes: u64,
    form: Form,
}

impl Size {
    /// The still text to `digits` significant digits, a lane's (TL-45): with 3 "~12.3 kB", with 5 "12.345 kB".
    pub fn to(self, digits: u8) -> SizeText {
        self.in_form(Form::Still(digits))
    }

    /// The text of a label or a list, to `digits` significant digits without a "~": "12.3 kB", "2.00 GB"; bytes whole.
    pub fn label(self, digits: u8) -> SizeText {
        self.in_form(Form::Label(digits))
    }

    /// The text of a size that changes up to `full`: in its prefix, to its decimals and at its width, so that nothing
    /// moves beside it: "\u{2007}9.0 GB" within 24.0 GB.
    pub fn within(self, full: Self) -> SizeText {
        self.in_form(Form::Within(full.0))
    }

    /// The text of a size that changes without a bound: two decimals at one width in every prefix, from kB up.
    pub fn steady(self) -> SizeText {
        self.in_form(Form::Steady)
    }

    fn in_form(self, form: Form) -> SizeText {
        SizeText { bytes: self.0, form }
    }
}

impl fmt::Display for Size {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.to(SIZE_DIGITS).fmt(f)
    }
}

impl SizeText {
    /// The number without its unit: "~12.3".
    pub fn value(self) -> impl fmt::Display {
        fmt::from_fn(move |f| self.write(|number, _| write!(f, "{number}")))
    }

    /// The unit with its prefix: "kB".
    pub fn unit(self) -> impl fmt::Display {
        fmt::from_fn(move |f| self.write(|_, unit| write!(f, "{unit}")))
    }

    fn write(self, out: impl FnOnce(&dyn fmt::Display, &dyn fmt::Display) -> fmt::Result) -> fmt::Result {
        // "123.45", and "1 000.00" never: a first value starts in its own prefix
        const STEADY: Field = Field::live(Decimals::Places(2)).sign(SignPlace::WhenNegative).room(6);
        let mut held = Held::new();
        let live = |full: u64, digits: u8| {
            let decimals = if full < KILO {
                Decimals::Places(0)
            } else {
                Decimals::significant(digits)
            };
            Field::live(decimals).sign(SignPlace::WhenNegative)
        };
        let field = match self.form {
            Form::Still(digits) => Field::still(Decimals::significant(digits)).prefix(prefix_of(self.bytes, digits)),
            Form::Label(digits) => {
                let field = live(self.bytes, digits).prefix(prefix_of(self.bytes, digits));
                field.range(&mut held, bytes(self.bytes), bytes(self.bytes), &Byte::EXPR);
                field
            }
            Form::Within(full) => {
                let field = live(full, SIZE_DIGITS);
                field.range(&mut held, bytes(0), bytes(full), &Byte::EXPR);
                field
            }
            Form::Steady if self.bytes < KILO => STEADY.prefix(Prefix::Kilo),
            Form::Steady => STEADY,
        };
        let text = field.show(&mut held, Some(bytes(self.bytes)), &Byte::EXPR);
        out(&text.number(), &text.unit())
    }
}

impl fmt::Display for SizeText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.write(|number, unit| write!(f, "{number} {unit}"))
    }
}

/// The prefix of `n` once rounded to `digits` significant digits: 999 960 to three is 1.00 MB, never 1 000 kB.
fn prefix_of(n: u64, digits: u8) -> Prefix {
    const PREFIXES: [Prefix; 7] = [
        Prefix::Unit,
        Prefix::Kilo,
        Prefix::Mega,
        Prefix::Giga,
        Prefix::Tera,
        Prefix::Peta,
        Prefix::Exa,
    ];
    let of = |n: u64| n.checked_ilog10().unwrap_or(0);
    let cut = 10u64.pow((of(n) + 1).saturating_sub(u32::from(digits.max(1))));
    let lead = of((n / cut + u64::from(n % cut >= cut.div_ceil(2) && cut > 1)).saturating_mul(cut));
    PREFIXES.get(lead as usize / 3).copied().unwrap_or(Prefix::Exa)
}

fn bytes(n: u64) -> Value {
    Value::Exact(Fraction::new(i128::from(n), 1))
}

/// The rate of samples `period` ticks of `clock` apart, a still text to four digits: "48 kS/s", "~44.12 kS/s", "0.5 S/s".
/// None on a clock that counts places.
pub fn sample_rate(clock: &Clock, period: Period) -> Option<String> {
    let ((ticks, per), (num, den)) = (clock.ticks_per_second()?.parts(), period.ticks_per_sample().parts());
    let above = i128::from(ticks).checked_mul(i128::from(den));
    let below = u128::from(per).checked_mul(u128::from(num)).filter(|b| *b > 0);
    let rate = match (above, below) {
        (Some(above), Some(below)) => Value::Exact(Fraction::new(above, below)),
        _ => (ticks as f64 / per as f64 / (num as f64 / den as f64)).into(),
    };
    let field = Field::still(Decimals::significant(RATE_DIGITS));
    // under one a second it has no prefix: "mS" reads as a thousandth of a siemens
    let slow = above.zip(below).is_some_and(|(above, below)| above.unsigned_abs() < below);
    let field = if slow { field.prefix(Prefix::Unit) } else { field };
    Some(field.show(&mut Held::new(), Some(rate), &DisplayUnit::from("S/s").tree()).to_string())
}

/// The rate of `intervals` items over `ticks` of `clock`, a still text to four digits: "~29.41 kHz", "50 Hz", "0.5 Hz".
/// None over no time, and on a clock that counts places.
pub fn item_rate(clock: &Clock, intervals: u64, ticks: i128) -> Option<String> {
    let ticks = u128::try_from(ticks).ok().filter(|t| *t > 0)?;
    let (per_s, per) = clock.ticks_per_second()?.parts();
    let above = i128::from(intervals).checked_mul(i128::from(per_s));
    let below = ticks.checked_mul(u128::from(per));
    let rate = match (above, below) {
        (Some(above), Some(below)) => Value::Exact(Fraction::new(above, below)),
        _ => (intervals as f64 * (per_s as f64 / per as f64) / ticks as f64).into(),
    };
    let field = Field::still(Decimals::significant(RATE_DIGITS));
    // under one a second it has no prefix: "0.5 Hz" is plainer than "500 mHz"
    let slow = above.zip(below).is_some_and(|(above, below)| above.unsigned_abs() < below);
    let field = if slow { field.prefix(Prefix::Unit) } else { field };
    Some(field.show(&mut Held::new(), Some(rate), &Hertz::EXPR).to_string())
}

#[cfg(test)]
mod tests {
    use eventfull_time::{ClockKey, ClockOrigin, Rate, Ratio64};
    use exact_units::Magnitude;

    use super::*;

    #[test]
    fn a_still_size_has_the_digits_it_needs() {
        let of = |n: u64| Size(n).to_string();
        assert_eq!([of(0), of(5), of(916), of(2_000_000_000)], ["0 B", "5 B", "916 B", "2 GB"]);
        assert_eq!([of(12_345), of(4_199_999), of(1_500)], ["~12.3 kB", "~4.20 MB", "1.5 kB"]);
        assert_eq!(of(999_960), "~1.00 MB", "rounded before its prefix is chosen, never 1000.0 kB");
        assert_eq!(of(2_000_398_934_016), "~2.00 TB");
        let row = Size(12_345).to(5);
        assert_eq!((row.value().to_string(), row.unit().to_string()), ("12.345".to_owned(), "kB".to_owned()));
    }

    #[test]
    fn a_label_has_a_lanes_digits_and_no_mark() {
        let of = |n: u64, digits| Size(n).label(digits).to_string();
        assert_eq!([of(5, 3), of(916, 3), of(12_345, 3), of(2_000_000_000, 3)], ["5 B", "916 B", "12.3 kB", "2.00 GB"]);
        assert_eq!([of(12_345, 4), of(999_960, 3)], ["12.34 kB", "1.00 MB"]);
    }

    /// TL-324: a size that grows to its bound keeps its unit, its decimals and its width.
    #[test]
    fn a_size_within_a_bound_stays_in_place() {
        let full = Size(24_000_000_000);
        let texts = [0, 4_000, 999_999_999, 1_200_000_000, 9_960_000_000, 24_000_000_000].map(|n| Size(n).within(full).to_string());
        assert_eq!(texts.last().map(String::as_str), Some("24.0 GB"));
        assert_eq!(texts[4], "10.0 GB");
        for t in &texts {
            assert!(t.ends_with(" GB") && t.chars().count() == "24.0 GB".len(), "in place: {texts:?}");
        }
        assert_eq!(Size(7).within(Size(500)).to_string(), "\u{2007}\u{2007}7 B", "bytes are whole");
    }

    /// TL-324: a size without a bound keeps its width and its decimal mark in every prefix.
    #[test]
    fn a_steady_size_has_one_width() {
        let texts = [0, 564, 1_000, 12_345, 999_949, 1_000_000, 123_456_789, 4_000_000_000].map(|n| Size(n).steady().to_string());
        let mark = |t: &str| t.chars().position(|c| c == '.');
        for t in &texts {
            assert_eq!((t.chars().count(), mark(t)), (texts[0].chars().count(), mark(&texts[0])), "{texts:?}");
        }
        assert!(texts[1].ends_with("0.56 kB") && texts[6].ends_with("123.46 MB"), "{texts:?}");
    }

    #[test]
    fn a_sample_rate_has_up_to_four_digits() {
        let of = |hz: u64, period: (u64, u64)| {
            let rate = Rate::new(Magnitude::ratio(hz, 1));
            let clock = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Free, rate, "c".to_owned()).expect("a valid clock");
            sample_rate(&clock, Period::new(Ratio64::new(period.0, period.1).expect("a ratio above zero"))).expect("a clock of time")
        };
        assert_eq!([of(48_000, (1, 1)), of(1_000_000_000, (8, 1))], ["48 kS/s", "125 MS/s"]);
        assert_eq!([of(44_117, (1, 1)), of(44_100, (1, 1))], ["~44.12 kS/s", "44.1 kS/s"]);
        assert_eq!([of(1, (2, 1)), of(100, (1, 1)), of(1, (3, 1))], ["0.5 S/s", "100 S/s", "~0.3333 S/s"]);
    }
    /// TL-55: a group's rate counts the intervals between its items; none over no time.
    #[test]
    fn an_item_rate_is_in_hertz() {
        let rate = Rate::new(Magnitude::ratio(1_000_000, 1));
        let clock = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Free, rate, "c".to_owned()).expect("a valid clock");
        let of = |intervals, ticks| item_rate(&clock, intervals, ticks);
        assert_eq!([of(50, 1_000_000), of(29_400, 1_000_000)].map(Option::unwrap), ["50 Hz", "29.4 kHz"]);
        assert_eq!([of(1, 2_000_000), of(1, 34)].map(Option::unwrap), ["0.5 Hz", "~29.41 kHz"]);
        assert_eq!([of(3, 0), of(3, -5)], [None, None]);
    }
}
