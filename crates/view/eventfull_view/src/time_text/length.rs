//! Lengths of time over exact_units' [Field]: [TimeText] a still one, a card's, a table's or a menu's; [HeldLength] a
//! live one, a readout's, which keeps its digits and unit in place (TL-201).

use std::fmt::{self, Write as _};

use eventfull_time::{Clock, ExactTicks, FloatSecs};
use exact_units::format::{Decimals, FIGURE_SPACE, Field, Held, SignPlace, Value};
use exact_units::prefix::One;
use exact_units::units::{Hertz, Second};
use exact_units::{Fixed, Fraction, Prefix, Unit as _};

use super::{DAY_S, HOUR_S, MIN_S};
use crate::digits::StackText;
use crate::exact::{DIGITS_MAX, Grid, between_digits, gcd, group3, point_digits, pow10};
use crate::ruler::{APPROX, EXACT_DIGITS_MAX, MINUS, THIN_SPACE, exact_digits, scaled_round};

/// A count of whole seconds.
type WholeSecs = Fixed<Second, One, i64>;

const SECOND: WholeSecs = WholeSecs::new(1);
const MINUTE: WholeSecs = WholeSecs::new(60);
const HOUR: WholeSecs = WholeSecs::new(3_600);

/// The units of a length under a minute, finest first, each with its decimal exponent below a second.
const PREFIXES: [(Prefix, u32); 6] = [
    (Prefix::Femto, 15),
    (Prefix::Pico, 12),
    (Prefix::Nano, 9),
    (Prefix::Micro, 6),
    (Prefix::Milli, 3),
    (Prefix::Unit, 0),
];
/// The most decimals of a still length.
const STILL_DECIMALS: u8 = 2;
/// The most significant digits of a brief one.
const BRIEF_DIGITS: u8 = 3;
/// Bytes of the longest length written, its spaces three bytes each.
const TEXT_BYTES: usize = 256;

/// The seconds of a length: exactly, or as computed in floats.
#[derive(Debug, Clone, Copy)]
enum Secs {
    /// `units / per_s`, `per_s` above zero.
    Units {
        units: i128,
        per_s: i128,
    },
    Float(f64),
}

impl Secs {
    fn value(self) -> Value {
        match self {
            Self::Units { units, per_s } => Value::Exact(Fraction::new(units, per_s.unsigned_abs().max(1))),
            Self::Float(s) => s.into(),
        }
    }

    fn is_zero(self) -> bool {
        match self {
            Self::Units { units, .. } => units == 0,
            Self::Float(s) => s == 0.0,
        }
    }

    fn is_negative(self) -> bool {
        match self {
            Self::Units { units, .. } => units < 0,
            Self::Float(s) => s < 0.0,
        }
    }

    /// Its magnitude in steps of `1 / parts` of `one`, rounded half up, and whether that was exact; None past
    /// `i128`.
    fn steps(self, parts: i128, one: WholeSecs) -> Option<(i128, bool)> {
        match self {
            Self::Units { units, per_s } => scaled_round(units.checked_abs()?, per_s.checked_mul(i128::from(one.get()))?, parts),
            Self::Float(s) => {
                let x = s.abs() * parts as f64 / one.get() as f64;
                #[expect(clippy::cast_possible_truncation, reason = "bounded in the filter before")]
                (x < i128::MAX as f64).then(|| (x.round() as i128, x.round() == x))
            }
        }
    }

    fn as_f64(self) -> f64 {
        match self {
            Self::Units { units, per_s } => units as f64 / per_s as f64,
            Self::Float(s) => s,
        }
    }
}

/// `d` as a duration that stands still: "120 ms", "3.4 s", "~1.23 ms", "2 min 05 s", "1 h 02 min", "2 d 03 h".
///
/// Under a minute it has as many decimals as it needs in the largest unit that keeps a digit before the point, at most
/// two; from there the two largest units, the smaller one left out where it is zero. "~" stands before one that was
/// rounded, a minus before a negative one.
pub fn duration(d: FloatSecs) -> TimeText {
    TimeText::new(Secs::Float(d.get()))
}

/// The duration of `units / per_s` seconds, `per_s` above zero, as [duration] writes it, from the exact value.
pub fn duration_of(units: i128, per_s: i128) -> TimeText {
    TimeText::new(Secs::Units { units, per_s })
}

/// The duration of `ticks` of `clock`, as [duration] writes it, from the exact value; on a clock that counts places
/// how many: "5 places".
pub fn duration_on(clock: &Clock, ticks: i128) -> TimeText {
    let Some(rate) = clock.ticks_per_second() else {
        return TimeText { counts_places: true, ..duration_of(ticks, 1) };
    };
    let (num, den) = rate.parts();
    match ticks.checked_mul(i128::from(den)) {
        Some(units) => duration_of(units, i128::from(num)),
        None => duration(FloatSecs::of(ticks as f64 * den as f64 / num as f64)),
    }
}

/// The duration of `d` of `clock`, an exact difference of two points, in the unit that fits it: "1.2 ms" where it is
/// exactly that, "1.000\u{2009}000\u{2009}000\u{2009}001 ms" a femtosecond more.
///
/// `point` is the time one point of the screen covers: it is written to the groups of three decimals of a second that
/// tell two points apart, without it with every decimal. "~" stands before one that was rounded, as does one whose
/// decimals do not end, "~333.333 ps". On a clock that counts places, how many.
pub fn duration_exact(clock: &Clock, d: ExactTicks, point: Option<FloatSecs>) -> TimeText {
    let (num, den) = d.fraction();
    let Some(rate) = clock.ticks_per_second() else {
        let whole = TimeText { counts_places: true, ..duration_of(i128::from(d.floor().0), 1) };
        return TimeText { rounded: num != 0, ..whole };
    };
    let (rate_num, rate_den) = rate.parts();
    let (secs, rounded) = exact_secs((i128::from(d.floor().0), num, den), (rate_num, rate_den));
    let text = TimeText { rounded, ..TimeText::new(secs) }.in_full();
    let Some(point) = point.map(FloatSecs::get).filter(|p| p.is_finite() && *p > 0.0) else {
        return text;
    };
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "clamped to 0..=18 first")]
    let places = group3((-point.log10()).ceil().clamp(0.0, f64::from(DIGITS_MAX)) as u32);
    match text.secs.steps(pow10(places), SECOND) {
        Some((n, exact)) => {
            let units = if text.secs.is_negative() { -n } else { n };
            let secs = Secs::Units { units, per_s: pow10(places) };
            TimeText { secs, rounded: rounded || !exact, ..text }
        }
        None => text,
    }
}

/// An exact length as a live readout takes it: `units / per_s` seconds, written to `decimals` of a second.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Extent {
    pub(crate) units: i128,
    pub(crate) per_s: i128,
    pub(crate) decimals: u32,
    /// The value was rounded to those decimals.
    pub(crate) rounded: bool,
}

impl Extent {
    /// `d` ticks of the clock of `grid` where a point of the screen covers `point` seconds: the decimals the zoom tells
    /// apart, no fewer than the clock's and no more than write it exactly. None past `i128`.
    pub(crate) fn of(grid: &Grid, d: ExactTicks, point: Option<f64>) -> Option<Self> {
        let (num, den) = d.fraction();
        let rate = grid.rate();
        let rate = (u64::try_from(rate.0).ok()?, u64::try_from(rate.1).ok()?);
        let (secs, cut) = exact_secs((i128::from(d.floor().0), num, den), rate);
        let exact = match secs {
            Secs::Units { units, per_s } if !cut => exact_digits((units % per_s).abs(), per_s),
            Secs::Units { .. } | Secs::Float(_) => None,
        };
        let decimals = between_digits((exact, grid.tick_digits()), point_digits(point), grid.digits());
        let (n, whole) = secs.steps(pow10(decimals), SECOND)?;
        let units = if secs.is_negative() { -n } else { n };
        Some(Self { units, per_s: pow10(decimals), decimals, rounded: cut || !whole })
    }
}

/// `(whole + num / den)` ticks of a clock of `rate.0 / rate.1` ticks per second, as seconds, and whether they had to be
/// rounded: a fraction past what `i128` holds loses its last bits, far below an attosecond.
fn exact_secs((whole, num, den): (i128, u128, u128), (rate_num, rate_den): (u64, u64)) -> (Secs, bool) {
    let mut shift = 0;
    loop {
        let (num, den_cut) = (num >> shift, (den >> shift).max(1));
        let units = i128::try_from(den_cut).ok().and_then(|d| {
            let ticks = whole.checked_mul(d)?.checked_add(i128::try_from(num).ok()?)?;
            let units = ticks.checked_mul(i128::from(rate_den))?;
            let per_s = d.checked_mul(i128::from(rate_num))?;
            // the digits that split a second must still fit
            per_s.checked_mul(pow10(DIGITS_MAX))?;
            Some((units, per_s))
        });
        if let Some((units, per_s)) = units {
            let common = gcd(units, per_s).max(1);
            return (Secs::Units { units: units / common, per_s: per_s / common }, shift > 0);
        }
        if shift >= u128::BITS - 1 {
            return (Secs::Float(whole as f64 * rate_den as f64 / rate_num as f64), true);
        }
        shift += 1;
    }
}

/// A length of time that stands still, written by its `Display`: see [duration].
#[derive(Debug, Clone, Copy)]
pub struct TimeText {
    secs: Secs,
    sign: SignPlace,
    form: Form,
    /// Its seconds are places of a clock that counts no time
    counts_places: bool,
    /// Its seconds are not the value itself: "~" stands before it
    rounded: bool,
}

/// How finely a [TimeText] is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    /// At most two decimals.
    Card,
    /// At most three significant digits.
    Brief,
    /// Every decimal.
    Full,
    /// In seconds under a minute, always with this many decimals.
    Places(u32),
    /// Minutes and whole seconds with a colon, "+1:05", where it is a minute or more and under an hour.
    Colon,
}

impl TimeText {
    fn new(secs: Secs) -> Self {
        Self {
            secs,
            sign: SignPlace::WhenNegative,
            form: Form::Card,
            counts_places: false,
            rounded: false,
        }
    }

    /// The length as a distance: a plus before one above zero, "+20 ms", "−1.5 µs", "0 s".
    #[must_use]
    pub fn distance(self) -> Self {
        Self { sign: SignPlace::Plus, ..self }
    }

    /// The length in full: every decimal it has, by threes, "30.517 578 125 µs", and seconds after the minutes, "3 min
    /// 20.000 000 001 s"; three decimals after a "~" where they do not end.
    #[must_use]
    pub fn in_full(self) -> Self {
        Self { form: Form::Full, ..self }
    }

    /// The length to `decimals` of a second whatever it is, by threes: "8.750 s", "0.001 500 s", "3 min 20.000 s". Its
    /// width holds while it grows by steps of the last one.
    #[must_use]
    pub(crate) fn in_seconds(self, decimals: u32) -> Self {
        Self { form: Form::Places(decimals), ..self }
    }

    /// The length for a row of labels with little room: "+1:05" from a minute to an hour, as it is otherwise.
    #[must_use]
    pub(crate) fn with_colon(self) -> Self {
        Self { form: Form::Colon, ..self }
    }

    /// The length for a narrow column: at most three significant digits under a minute, "~435 µs", "~1.05 ms".
    #[must_use]
    pub fn brief(self) -> Self {
        Self { form: Form::Brief, ..self }
    }

    /// The place of the sign in a field: a zero has no sign and no place for one.
    fn sign_place(self) -> SignPlace {
        if self.secs.is_zero() { SignPlace::WhenNegative } else { self.sign }
    }

    /// The sign of a length written by hand, after a "~" where it was rounded.
    fn write_sign(self, f: &mut impl fmt::Write, exact: bool) -> fmt::Result {
        if !exact || self.rounded {
            f.write_char(APPROX)?;
        }
        match (self.secs.is_negative(), self.sign) {
            (true, _) => f.write_char(MINUS),
            (false, SignPlace::Plus) => f.write_char('+'),
            (false, _) => Ok(()),
        }
    }

    /// The unit of a length under a minute, once rounded to its decimals: 999 999 999 ns is "~1.00 s".
    fn small_prefix(self) -> Option<Prefix> {
        if self.secs.is_zero() {
            return Some(Prefix::Unit);
        }
        let hundredths = 10_i128.pow(u32::from(STILL_DECIMALS));
        PREFIXES.into_iter().find_map(|(prefix, e)| {
            // a brief length has no decimals left where it is about to change its unit
            let (below, parts) = match (e, self.form) {
                (0, _) => (MIN_S, hundredths),
                (_, Form::Brief) => (1000, 1),
                (_, Form::Card | Form::Full | Form::Places(_) | Form::Colon) => (1000, hundredths),
            };
            let (n, _) = self.secs.steps(parts * pow10(e), SECOND)?;
            (n < below * parts).then_some(prefix)
        })
    }

    /// A minute and more, in its two largest units.
    fn write_long(self, f: &mut impl fmt::Write) -> fmt::Result {
        let units = [(MIN_S, SECOND, "min", "s"), (HOUR_S, MINUTE, "h", "min"), (DAY_S, HOUR, "d", "h")];
        for (large, small, large_name, small_name) in units {
            let Some((n, exact)) = self.secs.steps(1, small) else { continue };
            let small = i128::from(small.get());
            let next = if large == MIN_S { HOUR_S } else { DAY_S };
            if n * small >= next && large != DAY_S {
                continue;
            }
            self.write_sign(f, exact)?;
            write!(f, "{} {large_name}", n * small / large)?;
            return match n * small % large / small {
                0 => Ok(()),
                rest => write!(f, " {rest:02} {small_name}"),
            };
        }
        write!(f, "{}{:e} s", APPROX, self.secs.as_f64())
    }

    fn write_full(self, f: &mut impl fmt::Write) -> fmt::Result {
        // decimals of a second that hold it; three past the ones of its unit where they do not end
        let decimals = match self.secs {
            Secs::Units { units, per_s } => exact_digits((units % per_s).abs(), per_s),
            Secs::Float(_) => None,
        };
        if self.secs.steps(1, SECOND).is_some_and(|(s, _)| s < MIN_S) {
            let field = match decimals {
                Some(_) => Field::still(Decimals::Places(30)),
                None => Field::still(Decimals::Places(3)),
            };
            let mut t = StackText::<TEXT_BYTES>::new();
            write!(
                t,
                "{}",
                field.sign(self.sign_place()).show(&mut Held::new(), Some(self.secs.value()), &Second::EXPR)
            )?;
            if self.rounded && !t.as_str().starts_with(APPROX) {
                f.write_char(APPROX)?;
            }
            return write_by_threes(f, t.as_str());
        }
        let decimals = decimals.unwrap_or(3);
        let Some((n, exact)) = self.secs.steps(pow10(decimals), SECOND) else {
            return self.write_long(f);
        };
        self.write_sign(f, exact)?;
        write_parts(f, n, decimals, Parts::of(n / pow10(decimals)))
    }

    /// A count of places, exactly, whatever the form.
    fn write_places(self, f: &mut impl fmt::Write) -> fmt::Result {
        let Secs::Units { units, .. } = self.secs else { return Ok(()) };
        self.write_sign(f, true)?;
        let places = units.unsigned_abs();
        let mut t = StackText::<TEXT_BYTES>::new();
        write!(t, "{places}")?;
        write_by_threes(f, t.as_str())?;
        f.write_str(if places == 1 { " place" } else { " places" })
    }

    fn write_seconds(self, f: &mut impl fmt::Write, decimals: u32) -> fmt::Result {
        let Some((n, exact)) = self.secs.steps(pow10(decimals), SECOND) else {
            return self.write_long(f);
        };
        self.write_sign(f, exact)?;
        let ten = pow10(decimals);
        if n / ten >= MIN_S {
            return write_parts(f, n, decimals, Parts::of(n / ten));
        }
        let mut t = StackText::<64>::new();
        write!(t, "{}", n / ten)?;
        if decimals > 0 {
            write!(t, ".{:0w$}", n % ten, w = decimals as usize)?;
        }
        write_by_threes(f, t.as_str())?;
        f.write_str(" s")
    }
}

impl fmt::Display for TimeText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.counts_places {
            return self.write_places(f);
        }
        if let Secs::Float(s) = self.secs
            && !s.is_finite()
        {
            return write!(f, "{}", Field::still(Decimals::Places(0)).show(&mut Held::new(), Some(s), &Second::EXPR));
        }
        match self.form {
            Form::Full => return self.write_full(f),
            Form::Places(decimals) => return self.write_seconds(f, decimals),
            Form::Colon => {
                if let Some((s, true)) = self.secs.steps(1, SECOND)
                    && (MIN_S..HOUR_S).contains(&s)
                {
                    self.write_sign(f, true)?;
                    return write!(f, "{}:{:02}", s / MIN_S, s % MIN_S);
                }
            }
            Form::Card | Form::Brief => {}
        }
        match self.small_prefix() {
            Some(prefix) => {
                let decimals = match self.form {
                    Form::Brief => Decimals::significant(BRIEF_DIGITS),
                    Form::Card | Form::Full | Form::Places(_) | Form::Colon => Decimals::Places(STILL_DECIMALS),
                };
                let field = Field::still(decimals).prefix(prefix).sign(self.sign_place());
                write!(f, "{}", field.show(&mut Held::new(), Some(self.secs.value()), &Second::EXPR))
            }
            None => self.write_long(f),
        }
    }
}

/// Which units a long length is written in, the largest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
enum Parts {
    /// A number with an SI prefix.
    #[default]
    Small,
    Minutes,
    Hours,
    Days,
}

impl Parts {
    const ALL: [Self; 4] = [Self::Small, Self::Minutes, Self::Hours, Self::Days];

    /// Those of a length of `s` whole seconds.
    fn of(s: i128) -> Self {
        match s {
            ..MIN_S => Self::Small,
            MIN_S..HOUR_S => Self::Minutes,
            HOUR_S..DAY_S => Self::Hours,
            DAY_S.. => Self::Days,
        }
    }

    /// Those of a live length of `s` seconds written in `self` before: larger ones from 1.2 of their unit up, smaller
    /// ones under 0.8 of the unit written.
    fn follow(self, s: f64) -> Self {
        let mut at = self;
        for (part, one) in Self::ALL.into_iter().skip(1).zip([MIN_S, HOUR_S, DAY_S]) {
            let one = one as f64;
            if part > self && s >= one * 1.2 {
                at = part;
            }
        }
        for (k, one) in [MIN_S, HOUR_S, DAY_S].into_iter().enumerate().rev() {
            if Self::ALL.get(k + 1).is_some_and(|p| *p == at) && s < one as f64 * 0.8 {
                at = Self::ALL.get(k).copied().unwrap_or_default();
            }
        }
        at
    }
}

/// Writes `n` steps of `10^-decimals` seconds in `parts` down to the seconds: "3 min 20.000 s", "2 d 01 h 00 min 05 s".
fn write_parts(f: &mut impl fmt::Write, n: i128, decimals: u32, parts: Parts) -> fmt::Result {
    let ten = pow10(decimals);
    let (s, frac) = (n / ten, n % ten);
    match parts {
        Parts::Small | Parts::Minutes => write!(f, "{} min ", s / MIN_S)?,
        Parts::Hours => write!(f, "{} h {:02} min ", s / HOUR_S, s % HOUR_S / MIN_S)?,
        Parts::Days => write!(f, "{} d {:02} h {:02} min ", s / DAY_S, s % DAY_S / HOUR_S, s % HOUR_S / MIN_S)?,
    }
    let mut t = StackText::<64>::new();
    write!(t, "{:02}", s % MIN_S)?;
    if decimals > 0 {
        write!(t, ".{frac:0w$}", w = decimals as usize)?;
    }
    write_by_threes(f, t.as_str())?;
    f.write_str(" s")
}

/// Writes `text` with a thin space between each three decimals of its number.
fn write_by_threes(f: &mut impl fmt::Write, text: &str) -> fmt::Result {
    let mut decimals: Option<u32> = None;
    for c in text.chars() {
        decimals = match (decimals, c) {
            (None, '.') => Some(0),
            (Some(n), '0'..='9') => {
                if n > 0 && n % 3 == 0 {
                    f.write_char(THIN_SPACE)?;
                }
                Some(n + 1)
            }
            _ => None,
        };
        f.write_char(c)?;
    }
    Ok(())
}

/// The thin spaces between `decimals` decimals.
const fn separators(decimals: usize) -> usize {
    decimals.saturating_sub(1) / 3
}

/// How finely a live length is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fineness {
    /// To this many digits of a number of one integer digit; a minute and more in two units, "2 min 05 s".
    Digits(u8),
    /// As [Self::Digits], and three decimals of a second in minutes as well: "1 min 03.450 s".
    Thousandths(u8),
    /// Down to this many decimals of a second: a clock's tick.
    Decimals(u8),
}

/// What a live readout of a length of time keeps from one value to the next: its unit, which changes up from 1 200 and
/// down under 0.8 of the larger one, and its width.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(crate) struct HeldLength {
    held: Held,
    /// None before the first value.
    parts: Option<Parts>,
    /// The most characters a text had so far.
    cells: usize,
}

impl HeldLength {
    /// The length `d` at the readout's width: "\u{2007}\u{2007}998 µs", "1 001 µs", "1.200 ms".
    pub(crate) fn show(&mut self, d: FloatSecs, fine: Fineness) -> impl fmt::Display + use<> {
        self.lay_out(Secs::Float(d.get()), fine, false)
    }

    /// The length of `units / per_s` seconds, `per_s` above zero, as [Self::show].
    pub(crate) fn show_units(&mut self, units: i128, per_s: i128, fine: Fineness) -> impl fmt::Display + use<> {
        self.lay_out(Secs::Units { units, per_s }, fine, false)
    }

    /// As [Self::show_units], with a "~" before it where `rounded`.
    fn show_marked(&mut self, units: i128, per_s: i128, fine: Fineness, rounded: bool) -> impl fmt::Display + use<> {
        self.lay_out(Secs::Units { units, per_s }, fine, rounded)
    }

    fn lay_out(&mut self, secs: Secs, fine: Fineness, rounded: bool) -> impl fmt::Display + use<> {
        let parts = match self.parts {
            Some(parts) => parts.follow(secs.as_f64().abs()),
            None => secs.steps(1, SECOND).map_or(Parts::Days, |(s, _)| Parts::of(s)),
        };
        self.parts = Some(parts);
        let mut t = StackText::<TEXT_BYTES>::new();
        // the text is far shorter than its room; one that did not fit would be cut, not lost
        if rounded {
            t.write_char(APPROX).ok();
        }
        self.write(&mut t, (secs, parts), fine).ok();
        let count = t.as_str().chars().count();
        self.cells = self.cells.max(count);
        let fill = self.cells - count;
        fmt::from_fn(move |f| {
            for _ in 0..fill {
                f.write_char(FIGURE_SPACE)?;
            }
            f.write_str(t.as_str())
        })
    }

    fn write(&mut self, f: &mut impl fmt::Write, (secs, parts): (Secs, Parts), fine: Fineness) -> fmt::Result {
        let text = TimeText::new(secs);
        match (parts, fine) {
            (Parts::Small, _) => self.write_small(f, secs, fine),
            (parts @ Parts::Minutes, Fineness::Thousandths(_)) | (parts, Fineness::Decimals(_)) => {
                let d = match fine {
                    Fineness::Decimals(d) => u32::from(d).min(EXACT_DIGITS_MAX),
                    Fineness::Digits(_) | Fineness::Thousandths(_) => 3,
                };
                let Some((n, _)) = secs.steps(pow10(d), SECOND) else {
                    return text.write_long(f);
                };
                text.write_sign(f, true)?;
                write_parts(f, n, d, parts)
            }
            (parts, Fineness::Digits(_) | Fineness::Thousandths(_)) => {
                let (large, small, names) = match parts {
                    Parts::Small | Parts::Minutes => (MIN_S, SECOND, ("min", "s")),
                    Parts::Hours => (HOUR_S, MINUTE, ("h", "min")),
                    Parts::Days => (DAY_S, HOUR, ("d", "h")),
                };
                let Some((n, _)) = secs.steps(1, small) else {
                    return text.write_long(f);
                };
                text.write_sign(f, true)?;
                let per = large / i128::from(small.get());
                write!(f, "{} {} {:02} {}", n / per, names.0, n % per, names.1)
            }
        }
    }

    /// A length in an SI prefix, as wide in each as the widest: up to 1 199 with its space, a point and the decimals.
    fn write_small(&mut self, f: &mut impl fmt::Write, secs: Secs, fine: Fineness) -> fmt::Result {
        let (decimals, room, most) = match fine {
            Fineness::Digits(n) | Fineness::Thousandths(n) => (Decimals::significant(n), n.saturating_add(5), 0),
            Fineness::Decimals(d) => {
                let step = i8::try_from(d).unwrap_or(i8::MAX);
                (Decimals::DownTo { step: -step, most: d }, d.saturating_add(3).max(5), usize::from(d))
            }
        };
        let field = Field::live(decimals).sign(SignPlace::WhenNegative).room(room);
        let text = field.show(&mut self.held, Some(secs.value()), &Second::EXPR);
        let mut t = StackText::<TEXT_BYTES>::new();
        write!(t, "{}", text.number())?;
        let written = t.as_str().split_once('.').map_or(0, |(_, d)| d.chars().count());
        for _ in separators(written)..separators(most) {
            f.write_char(THIN_SPACE)?;
        }
        write_by_threes(f, t.as_str())?;
        write!(f, " {}", text.unit())
    }
}

/// What the readouts of a selected range keep while an end of it is dragged: its extent and its rate (TL-201).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct HeldExtent {
    length: HeldLength,
    /// The length to three decimals, the ruler's.
    short: HeldLength,
    rate: Held,
}

impl HeldExtent {
    /// The extent of `units / per_s` seconds down to `decimals` of a second: "\u{2007}23.500 000 ms".
    #[cfg(test)]
    pub(crate) fn length(&mut self, units: i128, per_s: i128, decimals: u32) -> impl fmt::Display + use<> {
        let decimals = u8::try_from(decimals).unwrap_or(u8::MAX);
        self.length.show_units(units, per_s, Fineness::Decimals(decimals))
    }

    /// As [Self::length] of an exact length, "~" before one that was rounded.
    pub(crate) fn exact_length(&mut self, e: Extent) -> impl fmt::Display + use<> {
        let decimals = u8::try_from(e.decimals).unwrap_or(u8::MAX);
        self.length.show_marked(e.units, e.per_s, Fineness::Decimals(decimals), e.rounded)
    }

    /// Takes in the exact extent `e`, as [Self::measure].
    pub(crate) fn measure_exact(&mut self, e: Extent) {
        let _ = (self.exact_length(e), self.short(e.units, e.per_s), self.rate(e.units, e.per_s));
    }

    /// The extent to three decimals of its unit, for the ruler, which has no room for all: "\u{2007}\u{2007}\u{2007}23.500 ms",
    /// "1 min 03.450 s"; from an hour up its two largest units.
    pub(crate) fn short(&mut self, units: i128, per_s: i128) -> impl fmt::Display + use<> {
        self.short.show_units(units, per_s, Fineness::Thousandths(4))
    }

    /// The rate of one event over `units / per_s` seconds, "\u{2007}\u{2007}\u{2007}42.55 Hz"; None past a second.
    pub(crate) fn rate(&mut self, units: i128, per_s: i128) -> Option<impl fmt::Display + use<>> {
        let v = (units > 0 && units <= per_s).then(|| Value::Exact(Fraction::new(per_s, units.unsigned_abs())))?;
        RATE.measure(&mut self.rate, Some(v), &Hertz::EXPR);
        let held = self.rate;
        Some(fmt::from_fn(move |f| {
            let mut held = held;
            write!(f, "{}", RATE.show(&mut held, Some(v), &Hertz::EXPR))
        }))
    }

    /// The characters of the rates shown so far with their unit, 0 before the first.
    pub(crate) fn rate_cells(&self) -> usize {
        match self.rate.number_cells() {
            0 => 0,
            n => usize::from(n) + 1 + usize::from(self.rate.unit_cells()),
        }
    }
}

/// A rate read live: two decimals in every prefix, up to 1 199.
const RATE: Field = Field::live(Decimals::Places(2)).sign(SignPlace::WhenNegative).room(8);

/// Seconds in one of the unit `symbol`, where it is the second or a part of it.
pub(crate) fn seconds_per(symbol: &str) -> Option<f64> {
    match symbol {
        "s" => Some(1.0),
        "ms" => Some(1e-3),
        "\u{b5}s" | "us" => Some(1e-6),
        "ns" => Some(1e-9),
        _ => None,
    }
}

/// `v` of the unit `symbol` as a time, where it is a minute or more: what is written as a [duration].
pub(crate) fn long_time(v: f64, symbol: &str) -> Option<FloatSecs> {
    let s = v * seconds_per(symbol)?;
    let long = s.is_finite() && Secs::Float(s).steps(100, SECOND).is_some_and(|(n, _)| n >= MIN_S * 100);
    long.then_some(FloatSecs::of(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NS: i128 = 1_000_000_000;
    const F: char = FIGURE_SPACE;

    /// Without the spaces between groups of three digits.
    fn plain(s: &str) -> String {
        s.replace(THIN_SPACE, "")
    }

    /// A clock of a table's rows has no seconds: its lengths are counts, in every form.
    #[test]
    fn a_clock_of_places_counts_them() {
        let rows = Clock::places(eventfull_time::ClockKey(1), "rows".to_owned());
        let of = |ticks| plain(&duration_on(&rows, ticks).to_string());
        assert_eq!([of(1), of(5), of(-2), of(12_345)], ["1 place", "5 places", "−2 places", "12345 places"]);
        assert_eq!(duration_on(&rows, 3).in_full().to_string(), "3 places");
        assert_eq!(duration_on(&rows, 3).brief().distance().to_string(), "+3 places");
        assert_eq!(super::super::clock_time(&rows, eventfull_time::Tick(4), None).to_string(), "tick 4");
    }

    #[test]
    fn durations_from_femtoseconds_to_days() {
        let cases = [
            (0.0, "0 s"),
            (40e-15, "40 fs"),
            (12e-9, "12 ns"),
            (310e-6, "310 µs"),
            (0.12, "120 ms"),
            (1.5e-3, "1.5 ms"),
            (1.234_5e-3, "~1.23 ms"),
            (3.4, "3.4 s"),
            (59.97, "59.97 s"),
            (59.999, "~1 min"),
            (60.0, "1 min"),
            (90.0, "1 min 30 s"),
            (125.0, "2 min 05 s"),
            (3599.7, "~1 h"),
            (3720.0, "1 h 02 min"),
            (3725.0, "~1 h 02 min"),
            (86_400.0, "1 d"),
            (183_600.0, "2 d 03 h"),
            (-125.0, "\u{2212}2 min 05 s"),
            (f64::NAN, "\u{2013} s"),
        ];
        for (s, want) in cases {
            assert_eq!(duration(FloatSecs::of(s)).to_string(), want, "{s} s");
        }
    }

    /// The value is rounded before its unit is picked: 999 999 999 ns is "~1.00 s", never "1000 ms".
    #[test]
    fn exact_durations_round_at_unit_edges() {
        let of = |n| duration_of(n, NS).to_string();
        assert_eq!(of(999_999_999), "~1.00 s");
        assert_eq!(of(999_994_000), "~999.99 ms");
        assert_eq!(of(119_999_999_999), "~2 min");
        assert_eq!(of(7_199_000_000_000), "~2 h");
        assert_eq!(of(172_799_000_000_000), "~2 d");
        assert_eq!(duration_of(1, 3).to_string(), "~333.33 ms", "a clock of thirds");
    }

    /// A narrow column's length has three digits at most and changes its unit before a fourth.
    #[test]
    fn a_brief_length_has_three_digits() {
        let said = [434_660, 999_400, 999_600, 1_050_000, 0].map(|ns| duration_of(ns, 1_000_000_000).distance().brief().to_string());
        assert_eq!(said, ["~+435 \u{b5}s", "~+999 \u{b5}s", "~+1.00 ms", "+1.05 ms", "0 s"], "rounded to three digits");
    }

    #[test]
    fn a_distance_has_its_sign() {
        let of = |n| duration_of(n, NS).distance().to_string();
        assert_eq!(of(20_000_000), "+20 ms");
        assert_eq!(of(10_999_999), "~+11.00 ms");
        assert_eq!(of(-1_500), "\u{2212}1.5 µs");
        assert_eq!(of(270_000_000_000), "+4 min 30 s");
        assert_eq!(of(0), "0 s");
    }

    #[test]
    fn a_duration_in_full_has_every_digit() {
        let of = |n, per_s| duration_of(n, per_s).in_full().to_string();
        assert_eq!(of(3_990, NS), "3.99 µs");
        assert_eq!(of(1, 32_768), "30.517\u{2009}578\u{2009}125 µs");
        assert_eq!(of(1, 3), "~333.333 ms", "its decimals do not end");
        assert_eq!(of(-2_750_550_000, NS), "\u{2212}2.750\u{2009}55 s");
        assert_eq!(of(200_000_000_001, NS), "3 min 20.000\u{2009}000\u{2009}001 s");
        assert_eq!(of(3_605_000_000_000, NS), "1 h 00 min 05 s");
        assert_eq!(of(90_061_500_000_000, NS), "1 d 01 h 01 min 01.500 s");
    }

    /// A live length that goes to and fro over a unit's edge keeps its unit, and every text is as wide as the last.
    #[test]
    fn a_live_length_keeps_its_unit_and_width() {
        let mut held = HeldLength::default();
        let mut at = |us: i128| held.show_units(us, 1_000_000, Fineness::Decimals(6)).to_string();
        let texts = [998, 1001, 999, 1199, 1200, 1312, 850, 790, 45].map(&mut at);
        let units: Vec<_> = texts.iter().filter_map(|t| t.rsplit_once(' ')).map(|(_, u)| u.trim_end_matches(F)).collect();
        assert_eq!(units, ["µs", "µs", "µs", "µs", "ms", "ms", "ms", "µs", "µs"], "{texts:?}");
        assert_eq!(texts[4].trim_start_matches([F, THIN_SPACE]), "1.200 ms");
        for t in &texts {
            assert_eq!(t.chars().count(), texts[0].chars().count(), "one width: {texts:?}");
        }
    }

    /// Past a minute the units change with the same margin: up from 72 s, down under 48 s; a first value starts in its
    /// own.
    #[test]
    fn a_live_length_keeps_its_minutes() {
        let mut held = HeldLength::default();
        let mut at = |s: i128| plain(&held.show_units(s, 1, Fineness::Digits(3)).to_string()).trim_matches(F).to_owned();
        assert_eq!(at(59), "59.00 s");
        assert_eq!(at(61), "61.00 s", "under 72 s");
        assert_eq!(at(72), "1 min 12 s");
        assert_eq!(at(59), "0 min 59 s", "from 48 s up");
        assert_eq!(at(47), "47.00 s");
        assert_eq!(at(100_000), "27 h 47 min", "to days from 28.8 h");
        assert_eq!(at(110_000), "1 d 07 h");
        let first = HeldLength::default().show_units(61, 1, Fineness::Digits(3)).to_string();
        assert_eq!(first.trim_matches(F), "1 min 01 s");
    }

    /// A drag from a nanosecond to an hour and back never narrows, and a step inside a unit moves nothing.
    #[test]
    fn a_dragged_extent_never_narrows() {
        let mut held = HeldExtent::default();
        let mut width = 0;
        let up = (0..42).map(|k| (1.5_f64.powi(k) * 40.0) as i128);
        for n in up.clone().chain(up.rev()) {
            let t = held.length(n, NS, 9).to_string();
            assert!(t.chars().count() >= width, "{t:?} after {width} characters");
            width = t.chars().count();
        }
    }

    #[test]
    fn a_rate_keeps_its_place_and_leaves_its_room() {
        let mut held = HeldExtent::default();
        assert_eq!(held.rate_cells(), 0, "none shown yet");
        let texts =
            [23_500_000, 11_000_000, 1_000_000, 850_000, 3_995].map(|n| held.rate(n, NS).map(|r| r.to_string()).expect("within a second"));
        assert_eq!(texts[0].trim_matches([F, THIN_SPACE]), "42.55 Hz", "{texts:?}");
        assert!(texts[2].contains("1\u{2009}000.00 Hz") && texts[3].contains("1\u{2009}176.47 Hz"), "{texts:?}");
        assert!(texts[4].contains("250.31 kHz"), "{texts:?}");
        assert!(held.rate(2 * NS, NS).is_none(), "past a second");
        assert_eq!(held.rate_cells(), texts[4].chars().count(), "the room it leaves");
    }
}
