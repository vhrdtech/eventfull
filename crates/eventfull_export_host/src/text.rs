//! Values as text that reads back the same, and how a table words its cells.

use std::fmt::Write as _;

use eventfull_time::Tick;
use eventfull_view::civil_from_days;

use crate::{Column, DecimalMark, Fact, Head, Kind, LossKind, Options, TimeBase, TimeForm, Units, Value};

/// The cell of a value that was not recorded. A text of the same letters is written in quotes.
pub const NOT_RECORDED: &str = "n/a";
/// Digits a ratio is written with when its decimals never end: enough to name any double-precision number.
pub const RATIO_DIGITS: usize = 17;
/// Nanoseconds a second.
const NS_PER_S: i128 = 1_000_000_000;
/// Seconds a day.
const S_PER_DAY: i128 = 86_400;

/// Whether the decimals of every `n / den` end: `den` has no prime factor but 2 and 5.
pub fn ratio_ends(den: u64) -> bool {
    den != 0 && decimals_of(den).is_some()
}

/// Decimals that write every `n / den` in full; none when they never end.
fn decimals_of(mut den: u64) -> Option<usize> {
    let twos = den.trailing_zeros();
    den >>= twos;
    let mut fives = 0;
    while den.is_multiple_of(5) {
        den /= 5;
        fives += 1;
    }
    (den == 1).then_some(twos.max(fives) as usize)
}

/// `num / den` as text: in full where the decimals end, else to [RATIO_DIGITS] digits; rounded to `decimals` where
/// given. `den` is not 0.
fn ratio(num: i128, den: u64, decimals: Option<u8>) -> String {
    quotient(num < 0, num.unsigned_abs(), den, decimals)
}

/// [ratio] of a sign and a size, which holds a tick times a denominator of 64 bits each.
fn quotient(negative: bool, size: u128, den: u64, decimals: Option<u8>) -> String {
    let whole_den = u128::from(den);
    let (num_reduced, den) = {
        let g = gcd(size, whole_den);
        (size / g, whole_den / g)
    };
    let places = match decimals {
        Some(n) if den != 1 => usize::from(n),
        _ => u64::try_from(den).ok().and_then(decimals_of).unwrap_or_else(|| significant(num_reduced, den)),
    };
    let text = divide(num_reduced, den, places);
    signed(negative, if decimals.is_none() { trimmed(&text) } else { &text })
}

/// Decimals of `num / den` that make [RATIO_DIGITS] significant digits.
fn significant(num: u128, den: u128) -> usize {
    let whole = num / den;
    if whole > 0 {
        return RATIO_DIGITS.saturating_sub(whole.to_string().len());
    }
    let (mut rest, mut zeros) = (num, 0);
    while rest != 0 && rest * 10 < den {
        rest *= 10;
        zeros += 1;
    }
    RATIO_DIGITS + zeros
}

/// `num / den` to `places` decimals, half away from zero; `den` fits 64 bits, so no step overflows.
fn divide(num: u128, den: u128, places: usize) -> String {
    let (mut whole, mut rest) = (num / den, num % den);
    let mut digits = Vec::with_capacity(places);
    for _ in 0..places {
        rest *= 10;
        digits.push(b'0' + u8::try_from(rest / den).expect("a digit"));
        rest %= den;
    }
    if rest * 2 >= den && carry(&mut digits) {
        whole += 1;
    }
    joined(&whole.to_string(), &digits)
}

/// Adds one to the last of `digits`; whether the carry leaves the first.
fn carry(digits: &mut [u8]) -> bool {
    for digit in digits.iter_mut().rev() {
        if *digit < b'9' {
            *digit += 1;
            return false;
        }
        *digit = b'0';
    }
    true
}

/// `whole.digits`, or `whole` alone without digits.
fn joined(whole: &str, digits: &[u8]) -> String {
    let mut out = String::with_capacity(whole.len() + digits.len() + 1);
    out.push_str(whole);
    if !digits.is_empty() {
        out.push('.');
        out.extend(digits.iter().map(|b| char::from(*b)));
    }
    out
}

/// `text` without the zeros that end its decimals.
fn trimmed(text: &str) -> &str {
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.')
    } else {
        text
    }
}

/// `text` behind a minus where `negative`, but no negative zero.
fn signed(negative: bool, text: &str) -> String {
    let zero = text.bytes().all(|b| b == b'0' || b == b'.');
    let sign = if negative && !zero { "-" } else { "" };
    format!("{sign}{text}")
}

/// `mantissa · 10^exponent` in full, or rounded to `decimals`.
fn decimal(mantissa: i128, exponent: i8, decimals: Option<u8>) -> String {
    let mut digits = mantissa.unsigned_abs().to_string();
    if exponent >= 0 {
        if mantissa != 0 {
            digits.extend(core::iter::repeat_n('0', usize::from(exponent.unsigned_abs())));
        }
        return signed(mantissa < 0, &digits);
    }
    let places = usize::from(exponent.unsigned_abs());
    if digits.len() <= places {
        digits.insert_str(0, &"0".repeat(places + 1 - digits.len()));
    }
    let (whole, part) = digits.split_at(digits.len() - places);
    let Some(keep) = decimals.map(usize::from).filter(|keep| *keep < places) else {
        return signed(mantissa < 0, &joined(whole, part.as_bytes()));
    };
    let (kept, cut) = part.split_at(keep);
    // Whole and kept digits as one number, so that a carry runs through the mark.
    let mut all = [whole.as_bytes(), kept.as_bytes()].concat();
    let more = cut.as_bytes().first().is_some_and(|b| *b >= b'5') && carry(&mut all);
    let (whole, kept) = all.split_at(whole.len());
    let whole = format!("{}{}", if more { "1" } else { "" }, String::from_utf8_lossy(whole));
    signed(mantissa < 0, &joined(&whole, kept))
}

/// A float in the fewest digits that read back the same bits, or to `decimals`.
macro_rules! float {
    ($name:ident, $t:ty) => {
        fn $name(value: $t, decimals: Option<u8>) -> String {
            if value.is_nan() {
                return "NaN".to_owned();
            }
            if value.is_infinite() {
                return if value > 0.0 { "inf" } else { "-inf" }.to_owned();
            }
            if let Some(places) = decimals {
                return format!("{value:.places$}", places = usize::from(places));
            }
            if value == 0.0 || (1e-5..1e16).contains(&value.abs()) {
                format!("{value}")
            } else {
                format!("{value:e}")
            }
        }
    };
}
float!(single, f32);
float!(double, f64);

/// `at` on `base` as `form` has it.
fn time(at: Tick, base: Option<&TimeBase>, form: TimeForm, decimals: Option<u8>) -> String {
    let Some(base) = base else { return at.0.to_string() };
    match (form, base.wall_zero) {
        (TimeForm::Absolute, Some(zero)) => utc(at, base, zero),
        (TimeForm::Ticks, _) => at.0.to_string(),
        _ => {
            let (num, den) = base.rate.parts();
            let size = u128::from(at.0.abs_diff(base.start.0)) * u128::from(den);
            quotient(at.0 < base.start.0, size, num, decimals)
        }
    }
}

/// Whether a tick of `base` is a whole number of nanoseconds.
fn whole_nanoseconds(base: &TimeBase) -> bool {
    let (num, den) = base.rate.parts();
    (i128::from(den) * NS_PER_S) % i128::from(num) == 0
}

/// `at` as a UTC date and time to the nanosecond, `2026-12-04T10:00:00.25Z`; tick 0 lies `zero` nanoseconds past
/// the Unix epoch.
fn utc(at: Tick, base: &TimeBase, zero: i64) -> String {
    let (num, den) = base.rate.parts();
    let (num, scaled) = (i128::from(num), i128::from(at.0) * i128::from(den));
    let (seconds, rest) = (scaled.div_euclid(num), scaled.rem_euclid(num));
    let past = (rest * NS_PER_S * 2 + num) / (num * 2) + i128::from(zero);
    let (s, part) = (seconds + past.div_euclid(NS_PER_S), past.rem_euclid(NS_PER_S));
    let (days, of_day) = (s.div_euclid(S_PER_DAY), s.rem_euclid(S_PER_DAY));
    let (y, m, d) = civil_from_days(days);
    let mut out = format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}", of_day / 3600, of_day / 60 % 60, of_day % 60);
    if part != 0 {
        let digits = format!("{part:09}");
        out.push('.');
        out.push_str(digits.trim_end_matches('0'));
    }
    out.push('Z');
    out
}

/// `bytes` as hexadecimal digits.
fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(out, "{byte:02x}").expect("a String takes every write");
    }
    out
}

/// How the cells of a table are worded: shared by every format that writes text.
#[derive(Debug, Clone, Copy)]
pub struct Wording<'a> {
    head: &'a Head,
    options: Options,
    form: TimeForm,
}

impl<'a> Wording<'a> {
    /// The wording of a table under `head`, as `options` say and its clock allows.
    pub fn new(head: &'a Head, options: Options) -> Self {
        let form = match (options.time, head.time()) {
            (_, None) => TimeForm::Ticks,
            (TimeForm::Absolute, Some(base)) if base.wall_zero.is_none() => TimeForm::Relative,
            (form, Some(_)) => form,
        };
        Self { head, options, form }
    }

    /// The table's head.
    pub fn head(&self) -> &'a Head {
        self.head
    }

    /// The options.
    pub fn options(&self) -> &Options {
        &self.options
    }

    /// How times are written: absolute ones fall back to relative where the clock has no date, and any to ticks in a
    /// table without a clock.
    pub fn time_form(&self) -> TimeForm {
        self.form
    }

    /// The same wording with every digit kept and a point before the decimals.
    pub fn exact(mut self) -> Self {
        self.options.decimals = None;
        self.options.decimal = DecimalMark::Point;
        self
    }

    /// The unit of `column`; a time column's follows from how times are written.
    pub fn unit(&self, column: &'a Column) -> &'a str {
        match column.kind {
            Kind::Time => self.time_unit(),
            _ => &column.unit,
        }
    }

    /// The unit of `fact`; a time's follows from how times are written.
    pub fn fact_unit(&self, fact: &'a Fact) -> &'a str {
        match fact.value {
            Value::Time(_) => self.time_unit(),
            _ => &fact.unit,
        }
    }

    /// The unit of a time as it is written.
    fn time_unit(&self) -> &'static str {
        match self.form {
            TimeForm::Relative => "s",
            TimeForm::Absolute => "UTC",
            TimeForm::Ticks => "ticks",
        }
    }

    /// The name over `column`, with its unit where the options put it there.
    pub fn name(&self, column: &Column) -> String {
        match self.unit(column) {
            unit if self.options.units == Units::Header && !unit.is_empty() => format!("{} ({unit})", column.name),
            _ => column.name.clone(),
        }
    }

    /// The text of `value`; `None` for one not recorded or not a number, such as a ratio over 0.
    pub fn text(&self, value: &Value) -> Option<String> {
        let decimals = self.options.decimals;
        let text = match value {
            Value::NotRecorded | Value::Ratio { den: 0, .. } => return None,
            Value::Empty => String::new(),
            Value::Bool(yes) => yes.to_string(),
            Value::Text(text) => text.clone(),
            Value::Bytes(bytes) => hex(bytes),
            Value::Int(n) => n.to_string(),
            // A date is ISO 8601 text, not a number: it keeps its point.
            Value::Time(at) if self.form == TimeForm::Absolute => time(*at, self.head.time(), self.form, None),
            Value::Time(at) => self.marked(time(*at, self.head.time(), self.form, decimals)),
            Value::Decimal { mantissa, exponent } => self.marked(decimal(*mantissa, *exponent, decimals)),
            Value::Ratio { num, den } => self.marked(ratio(*num, *den, decimals)),
            Value::F32(v) => self.marked(single(*v, decimals)),
            Value::F64(v) => self.marked(double(*v, decimals)),
        };
        Some(text)
    }

    /// What a time loses as it is written; `None` for nothing.
    pub fn time_loss(&self) -> Option<LossKind> {
        let base = self.head.time()?;
        match self.form {
            TimeForm::Relative if self.options.time == TimeForm::Absolute => Some(LossKind::NoDate),
            TimeForm::Relative => {
                let rounded = self.options.decimals.map(LossKind::Decimals);
                rounded.or_else(|| (!ratio_ends(base.rate.parts().0)).then_some(LossKind::RatioRounded))
            }
            TimeForm::Absolute => (!whole_nanoseconds(base)).then_some(LossKind::TimeRounded),
            TimeForm::Ticks => None,
        }
    }

    /// `number` with the decimal mark of the options.
    fn marked(&self, number: String) -> String {
        match self.options.decimal {
            DecimalMark::Point => number,
            DecimalMark::Comma => number.replace('.', ","),
        }
    }
}

fn gcd(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

#[cfg(test)]
mod tests {
    use exact_units::Ratio64;

    use super::*;

    #[test]
    fn a_ratio_is_written_in_full_where_its_decimals_end() {
        assert_eq!(ratio(48_000, 4096, None), "11.71875");
        assert_eq!(ratio(-48_000, 4096, None), "-11.71875");
        assert_eq!(ratio(0, 7, None), "0");
        assert_eq!(ratio(96_000, 48, None), "2000");
        assert_eq!(ratio(44_100, 8_388_608, None), "0.005257129669189453125", "every digit of a small step");
        assert!(ratio_ends(1 << 63) && ratio_ends(1000) && !ratio_ends(3) && !ratio_ends(0));
    }

    #[test]
    fn a_ratio_without_an_end_has_seventeen_digits() {
        assert_eq!(ratio(1, 3, None), "0.33333333333333333");
        assert_eq!(ratio(2, 3000, None), "0.00066666666666666667");
        assert_eq!(ratio(200, 3, None), "66.666666666666667");
        assert_eq!(ratio(i128::from(u64::MAX), 7, None), "2635249153387078802");
    }

    #[test]
    fn decimals_round_half_away_from_zero() {
        assert_eq!(ratio(1, 8, Some(2)), "0.13");
        assert_eq!(ratio(-999, 1000, Some(2)), "-1.00");
        assert_eq!(ratio(-1, 1000, Some(1)), "0.0", "no negative zero");
        assert_eq!(ratio(5, 1, Some(3)), "5", "a whole number has no decimals to round");
        assert_eq!(decimal(9_995, -3, Some(2)), "10.00");
        assert_eq!(decimal(-12_345, -3, Some(1)), "-12.3");
        assert_eq!(decimal(12, -3, Some(9)), "0.012", "no digit is made up");
    }

    #[test]
    fn a_decimal_keeps_every_digit() {
        assert_eq!(decimal(i128::MAX, -10, None), "17014118346046923173168730371.5884105727");
        assert_eq!(decimal(-5, -3, None), "-0.005");
        assert_eq!(decimal(1500, -3, None), "1.500", "the zeros say how fine it was measured");
        assert_eq!(decimal(12, 3, None), "12000");
        assert_eq!(decimal(0, 5, None), "0");
    }

    #[test]
    fn times_are_relative_absolute_or_ticks() {
        let base = TimeBase {
            rate: Ratio64::int(1_000_000).expect("a rate"),
            start: Tick(1_500_000),
            wall_zero: Some(1_763_200_000_250_000_000),
        };
        let at = Tick(2_750_001);
        assert_eq!(time(at, Some(&base), TimeForm::Relative, None), "1.250001");
        assert_eq!(time(at, Some(&base), TimeForm::Absolute, None), "2025-11-15T09:46:43.000001Z");
        assert_eq!(time(at, Some(&base), TimeForm::Ticks, None), "2750001");
        assert_eq!(time(Tick(-1), Some(&base), TimeForm::Absolute, None), "2025-11-15T09:46:40.249999Z");
        assert_eq!(time(Tick(i64::MIN), Some(&base), TimeForm::Relative, None), "-9223372036856.275808");
        assert!(whole_nanoseconds(&base));
    }
}
