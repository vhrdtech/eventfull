//! How a lane writes its numbers, over exact_units' [Field]: one SI prefix and one count of decimals for the whole
//! lane, a place for the sign and for every integer digit of its range, so that nothing moves as a value changes
//! (TL-45, TL-157).
//!
//! [LaneDigits] is a lane's form, made from its range. [Steady] is what a lane keeps from frame to frame: a range that
//! goes to and fro over a power of a thousand keeps its prefix.

use std::fmt::{self, Write as _};

use exact_units::format::{Decimals, FIGURE_SPACE, Field, FieldNumber, Held, SignPlace, Value};
use exact_units::{Fraction, Magnitude, Prefix};

use crate::digits::StackText;
use crate::lane_card::LaneNumber;
use crate::ruler::{MINUS, THIN_SPACE};
use crate::time_text::{HeldLength, duration, long_time, seconds_per};

use super::scale::{Digits, DigitsFrom, NumberWidth, Padding, Round, ValueRange};
use super::units::{DisplayUnit, UnitTree};

/// A number written exactly, however many decimals that takes.
const EXACT: Field = Field::still(Decimals::Places(30));

/// How a lane writes its values: a number field of exact_units over the lane's range (TL-45).
///
/// The whole lane has one SI prefix and a fixed count of decimals, each number as wide as the range's larger bound with
/// a place for the sign (TL-157).
///
/// exact_units chooses the prefix and the decimals from the larger magnitude of the range's bounds, with the
/// significant digits asked for there ([Digits]). A value read at the cursor then keeps its digits in place as it
/// changes: with 3 digits, on a range of ±1 m/s, " 0.70 m/s" and "−0.71 m/s"; on ±800 mm/s, " 700 mm/s". A value past
/// the range takes the room it needs. Thousands are grouped by a thin space. A number whose leading digit lies outside
/// 0.001 to under a million in that prefix, a unit's or none, carries a power of ten by thousands after its digits:
/// "0.561", "561e−9", "45.6e−9 °".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LaneDigits {
    field: Field,
    held: Held,
    /// The range's round numbers, written exactly in the same prefix.
    exact: Field,
    exact_held: Held,
    fill: Fill,
}

/// What stands in the integer digits a value does not use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Fill {
    Spaces,
    Zeros,
    /// Nothing: a value that stands alone.
    Nothing,
}

impl LaneDigits {
    /// The digits of a lane over `range` writing `digits` significant digits, with `unit` or none: from its bound of
    /// the larger magnitude; a range of zeros as values near 1.
    pub fn of_range<'u>(range: ValueRange, digits: u8, unit: impl Into<DisplayUnit<'u>>) -> Self {
        Self::of_lane(range, (digits, DigitsFrom::Bound), unit)
    }

    /// The digits of a lane over `range` writing `digits` significant digits, with `unit` or none, counted as `from`
    /// says: the prefix of [Self::of_range]; its decimals, or those of `digits` over the range's span where they are
    /// more ([DigitsFrom::Span]).
    pub fn of_lane<'u>(range: ValueRange, digits: (u8, DigitsFrom), unit: impl Into<DisplayUnit<'u>>) -> Self {
        Self::of_lane_at(range, digits, unit, NumberWidth::Natural)
    }

    /// [Self::of_lane], the integer digits a value does not use filled as `width` says (TL-157).
    pub fn of_lane_at<'u>(range: ValueRange, digits: (u8, DigitsFrom), unit: impl Into<DisplayUnit<'u>>, width: NumberWidth) -> Self {
        Self::of_lane_held(&mut Held::new(), range, digits, (unit.into(), width))
    }

    /// [Self::of_lane_at] with what the lane held at its last range, for the same unit: the prefix stays while the
    /// larger bound is under 1 200 in it and from 0.8 up.
    pub(crate) fn of_lane_held(
        held: &mut Held,
        range: ValueRange,
        (digits, from): (u8, DigitsFrom),
        (unit, width): (DisplayUnit<'_>, NumberWidth),
    ) -> Self {
        let (lo, hi) = (range.lo.exact(), range.hi.exact());
        let most = range.lo.value().abs().max(range.hi.value().abs());
        let step = match (from, lo, hi) {
            (DigitsFrom::Bound, ..) => None,
            (_, Value::Exact(lo), Value::Exact(hi)) => hi.checked_sub(lo).map(Value::Exact),
            _ => None,
        };
        let decimals = Decimals::significant(digits);
        Self::over(held, (decimals, prefix_of(unit, most)), (lo, hi, step), (&unit.tree(), width))
    }

    /// The digits of values from `lo` to `hi` that tell two values `step` apart with `digits` significant digits, with
    /// `unit` or none; without a step, that many at the larger end.
    pub(crate) fn of_span((lo, hi): (f64, f64), step: Option<f64>, digits: u8, unit: DisplayUnit<'_>) -> Self {
        let form = (Decimals::significant(digits), prefix_of(unit, lo.abs().max(hi.abs())));
        let ends = (lo.into(), hi.into(), step.map(Value::from));
        Self::over(&mut Held::new(), form, ends, (&unit.tree(), NumberWidth::Natural))
    }

    /// The digits of a lane of counts over `range`: every digit of a count, in no prefix and without a power of ten.
    /// Values `between` two counts take the decimals of that many significant digits; None for counts alone.
    pub(crate) fn of_counts(range: ValueRange, between: Option<u8>, width: NumberWidth) -> Self {
        let ends = (range.lo.exact(), range.hi.exact(), None);
        let decimals = between.map_or(Decimals::Places(0), Decimals::significant);
        Self::over(&mut Held::new(), (decimals, Some(Prefix::Unit)), ends, (&UnitTree::None, width))
    }

    /// The digits over `ends`, a range's two and the step to tell apart, in the prefix given or the range's own.
    fn over(
        held: &mut Held,
        (decimals, prefix): (Decimals, Option<Prefix>),
        (lo, hi, step): (Value, Value, Option<Value>),
        (unit, width): (&UnitTree<'_>, NumberWidth),
    ) -> Self {
        let field = in_prefix(Field::live(decimals), prefix);
        match step {
            Some(step) => field.range_step(held, (lo, hi), step, unit),
            None => field.range(held, lo, hi, unit),
        }
        let exact = in_prefix(EXACT, prefix);
        let mut exact_held = *held;
        exact.range(&mut exact_held, lo, hi, unit);
        let fill = match width {
            NumberWidth::Fixed { padding: Padding::Zeros } => Fill::Zeros,
            _ => Fill::Spaces,
        };
        Self { field, held: *held, exact, exact_held, fill }
    }

    /// The digits of a readout whose values span decades, a log axis' cursor: three digits and more after the point in
    /// a prefix that follows the value `v` and stays while it is under 1 200 and from 0.8 up in it. `held` is what the
    /// readout held at its last value, for the same unit and digits.
    pub(crate) fn following(held: &mut Held, v: Option<f64>, digits: u8, unit: DisplayUnit<'_>) -> Self {
        // a sign, up to 1 199 with its space, a point and the decimals
        const AROUND: u8 = 6;
        let field = in_prefix(Field::live(Decimals::significant(digits)), prefix_of(unit, v.unwrap_or(0.0).abs()))
            .room(digits.saturating_add(AROUND));
        field.measure(held, v, &unit.tree());
        Self {
            field,
            held: *held,
            exact: EXACT,
            exact_held: *held,
            fill: Fill::Spaces,
        }
    }

    /// The digits of the one value `v` writing `digits` significant digits, with `unit` or none, as wide as it needs:
    /// for a value that stands alone; zero and a value that is not finite as values near 1.
    pub fn of_value<'u>(v: f64, digits: u8, unit: impl Into<DisplayUnit<'u>>) -> Self {
        Self::lone(v, Decimals::significant(digits), unit.into())
    }

    /// [Self::of_value]'s digits with no decimal finer than the leading digit of `step`, what the source of `v` can
    /// tell apart in `unit` (TL-173).
    pub fn of_value_to<'u>(v: f64, digits: u8, step: f64, unit: impl Into<DisplayUnit<'u>>) -> Self {
        let lead = decade(v, digits).unwrap_or(0);
        let place = decade(step, Digits::MAX).filter(|place| *place > lead + 1 - i32::from(digits));
        let decimals = place.and_then(|p| i8::try_from(p).ok());
        let decimals = decimals.map_or_else(|| Decimals::significant(digits), |step| Decimals::DownTo { step, most: u8::MAX });
        Self::lone(v, decimals, unit.into())
    }

    /// [Self::of_value]'s digits in the prefix that `usual` takes: for the numbers of a row under one unit, each with
    /// digits of its own.
    pub(crate) fn of_value_near<'u>(v: f64, usual: f64, digits: u8, unit: impl Into<DisplayUnit<'u>>) -> Self {
        let unit = unit.into();
        let near = Self::of_value(usual, digits, unit);
        let named = near.unit_alone(unit).to_string();
        // the number field does not say which prefix it took
        let prefix = Prefix::ALL.into_iter().find(|p| {
            let field = in_prefix(near.field, Some(*p));
            let mut held = Held::new();
            field.range(&mut held, usual, usual, &unit.tree());
            Self { field, held, ..near }.unit_alone(unit).to_string() == named
        });
        let field = in_prefix(Field::live(Decimals::significant(digits)).sign(SignPlace::WhenNegative), prefix);
        let mut held = near.held;
        field.range(&mut held, v, v, &unit.tree());
        Self { field, held, ..near }
    }

    fn lone(v: f64, decimals: Decimals, unit: DisplayUnit<'_>) -> Self {
        let field = in_prefix(Field::live(decimals).sign(SignPlace::WhenNegative), prefix_of(unit, v.abs()));
        let mut held = Held::new();
        field.range(&mut held, v, v, &unit.tree());
        Self { field, held, exact: EXACT, exact_held: held, fill: Fill::Nothing }
    }

    /// A zero without decimals, in the prefix that values near `usual` take with `digits` significant digits: "0 mm"
    /// (TL-173).
    pub(crate) fn zero_near<'u>(usual: f64, digits: u8, unit: impl Into<DisplayUnit<'u>>) -> Self {
        let unit = unit.into();
        let near = Self::of_value(usual, digits, unit);
        let field = in_prefix(Field::live(Decimals::Places(0)).sign(SignPlace::WhenNegative), prefix_of(unit, usual.abs()));
        let mut held = near.held;
        // a range of zeros keeps the prefix held
        field.range(&mut held, 0.0, 0.0, &unit.tree());
        Self { field, held, ..near }
    }

    /// `v` with `unit`, in the lane's prefix, decimals and power of ten, at its width: "\u{2007}700 mm/s", "−0.12 mm";
    /// without a unit "\u{2007}0.561", "\u{2007}561e−9"; a dash for NaN.
    pub fn value_text<'u>(self, v: f64, unit: impl Into<DisplayUnit<'u>>) -> String {
        self.value_shown(v, unit).to_string()
    }

    /// [Self::value_text], written straight into a formatter.
    pub fn value_shown<'u>(self, v: f64, unit: impl Into<DisplayUnit<'u>>) -> impl fmt::Display + 'u {
        self.maybe_shown(Some(v), unit.into())
    }

    /// `v` as [Self::value_shown] writes it; for no value a dash where its last digit stands, the unit in its place.
    pub(crate) fn maybe_shown(self, v: Option<f64>, unit: DisplayUnit<'_>) -> impl fmt::Display + '_ {
        fmt::from_fn(move |f| write!(f, "{}{}", self.at_width(v, unit), self.unit_shown(unit)))
    }

    /// `v` as [Self::value_text] writes it, without the unit: for a column under a head with the unit
    /// ([Self::unit_alone]).
    pub(crate) fn number_shown<'u>(self, v: f64, unit: impl Into<DisplayUnit<'u>>) -> impl fmt::Display + 'u {
        self.at_width(Some(v), unit.into())
    }

    fn at_width(self, v: Option<f64>, unit: DisplayUnit<'_>) -> impl fmt::Display + '_ {
        let t = unit.tree();
        fmt::from_fn(move |f| {
            let mut held = self.held;
            let text = self.field.show(&mut held, v, &t);
            match self.fill {
                Fill::Spaces => write!(f, "{}", text.number()),
                Fill::Zeros => write_zeros(f, text.number()),
                Fill::Nothing => write_bare(f, text.number()),
            }
        })
    }

    /// `v` with `unit` as [Self::value_text] writes it, without the spaces before it: a tick's text, which stands at its
    /// own place.
    pub(crate) fn tick_shown(self, v: f64, unit: DisplayUnit<'_>) -> impl fmt::Display + '_ {
        fmt::from_fn(move |f| {
            write_bare(f, self.at_width(Some(v), unit))?;
            write!(f, "{}", self.unit_shown(unit))
        })
    }

    /// `v` and its unit apart as a card writes them, without the spaces before the number; a dash for no value.
    pub(crate) fn number(self, v: Option<f64>, unit: DisplayUnit<'_>) -> LaneNumber {
        LaneNumber {
            value: self.at_width(v, unit).to_string().trim_start_matches(FILL).to_owned(),
            unit: self.unit_alone(unit).to_string(),
        }
    }

    /// The round number `r` in the lane's prefix, exactly, without a unit: on a lane in mm, 0.25 m is "250".
    pub(crate) fn round_shown<'u>(self, r: Round, unit: impl Into<DisplayUnit<'u>>) -> impl fmt::Display + 'u {
        let t = unit.into().tree();
        fmt::from_fn(move |f| {
            if r.mantissa == 0 {
                return f.write_char('0');
            }
            let mut held = self.exact_held;
            write!(f, "{}", self.exact.show(&mut held, Some(r.exact()), &t).number())
        })
    }

    /// `unit` with the lane's prefix after a space, as exact_units writes it: " mm/s"; nothing without a unit.
    pub(crate) fn unit_shown(self, unit: DisplayUnit<'_>) -> impl fmt::Display + '_ {
        fmt::from_fn(move |f| {
            if unit.is_empty() {
                Ok(())
            } else {
                write!(f, " {}", self.unit_alone(unit))
            }
        })
    }

    /// `unit` with the lane's prefix, without a space before it, as exact_units writes it: "mm²", for a column of
    /// numbers; nothing without a unit.
    pub(crate) fn unit_alone(self, unit: DisplayUnit<'_>) -> impl fmt::Display + '_ {
        let t = unit.tree();
        fmt::from_fn(move |f| {
            let mut held = self.held;
            write!(f, "{}", self.field.show(&mut held, None::<f64>, &t).unit())
        })
    }
}

/// Bytes of the longest number a lane writes, its spaces three bytes each.
const NUMBER_BYTES: usize = 256;

/// The spaces exact_units puts before a number; a point's width before a dash.
const FILL: [char; 3] = [FIGURE_SPACE, THIN_SPACE, '\u{2008}'];

/// Writes `number` without the spaces before it.
fn write_bare(f: &mut fmt::Formatter<'_>, number: impl fmt::Display) -> fmt::Result {
    let mut t = StackText::<NUMBER_BYTES>::new();
    write!(t, "{number}")?;
    f.write_str(t.as_str().trim_start_matches(FILL))
}

/// Writes `number` with zeros in the integer digits it does not use, after its sign: "\u{2007}05.00", "−05.00".
fn write_zeros(f: &mut fmt::Formatter<'_>, number: &FieldNumber) -> fmt::Result {
    let mut t = StackText::<NUMBER_BYTES>::new();
    if !number.is_number() || write!(t, "{number}").is_err() {
        return write!(f, "{number}");
    }
    let text = t.as_str();
    let digits = text.trim_start_matches(FILL);
    let fill = text.strip_suffix(digits).unwrap_or_default();
    // a number that is not negative has a space in the sign's place, before the others
    let (sign, digits, fill) = match digits.strip_prefix(MINUS) {
        Some(digits) => (MINUS, digits, fill),
        None => (FIGURE_SPACE, digits, fill.strip_prefix(FIGURE_SPACE).unwrap_or_default()),
    };
    f.write_char(sign)?;
    for c in fill.chars() {
        f.write_char(if c == THIN_SPACE { c } else { '0' })?;
    }
    f.write_str(digits)
}

const fn in_prefix(field: Field, prefix: Option<Prefix>) -> Field {
    match prefix {
        Some(p) => field.prefix(p),
        None => field,
    }
}

/// The prefix of numbers up to `most` of `unit`, where it is not the one the numbers ask for: seconds take none by
/// thousands, as nobody reads "3.6 ks".
fn prefix_of(unit: DisplayUnit<'_>, most: f64) -> Option<Prefix> {
    let long = most >= 1000.0 && seconds_per(unit.symbol()).is_some_and(|k| most * k >= 1.0);
    long.then_some(Prefix::Unit)
}

/// The power of ten of the first digit of `x` rounded to `digits` significant digits; None for zero and what is not
/// finite.
fn decade(x: f64, digits: u8) -> Option<i32> {
    if !x.is_finite() || x == 0.0 {
        return None;
    }
    let mut t = StackText::<48>::new();
    write!(t, "{x:.*e}", usize::from(digits.saturating_sub(1))).ok()?;
    t.as_str().rsplit_once('e')?.1.parse().ok()
}

/// `v` with `unit`, exactly, in the prefix given or the one it asks for.
fn exact_shown(v: Value, prefix: Option<Prefix>, unit: DisplayUnit<'_>) -> impl fmt::Display + '_ {
    let t = unit.tree();
    fmt::from_fn(move |f| write!(f, "{}", in_prefix(EXACT, prefix).show(&mut Held::new(), Some(v), &t)))
}

/// `v` exactly, without a unit, a prefix or a power of ten.
pub(super) fn plain_shown(v: Value) -> impl fmt::Display {
    exact_shown(v, Some(Prefix::Unit), DisplayUnit::new("", None))
}

/// The round number `r` with `unit`: a power of ten in the SI prefix exact_units chooses, "100 mA", another as it is,
/// "0.25 V"; a time of a minute and more as a [duration].
pub(crate) fn bound_shown(r: Round, unit: DisplayUnit<'_>) -> impl fmt::Display + '_ {
    let prefix = (r.mantissa.unsigned_abs() != 1).then_some(Prefix::Unit);
    fmt::from_fn(move |f| match long_time(r.value(), unit.symbol()) {
        Some(s) => write!(f, "{}", duration(s)),
        None => write!(f, "{}", exact_shown(r.exact(), prefix, unit)),
    })
}

/// Ten to `exp10` with `unit`, in the SI prefix exact_units chooses: "100 mA", "10 µA", "1 kV", "100 mm²".
///
/// Without a unit, or with one that takes no prefix ([super::takes_prefix], [DisplayUnit]), plain decimals from 0.001
/// to under a million, else a power of ten by thousands: "0.01 °", "1 000 °", "1e−6 °", "100e−6".
pub fn decade_text<'u>(exp10: i32, unit: impl Into<DisplayUnit<'u>>) -> String {
    decade_shown(exp10, unit).to_string()
}

/// [decade_text], written straight into a formatter.
pub(crate) fn decade_shown<'u>(exp10: i32, unit: impl Into<DisplayUnit<'u>>) -> impl fmt::Display + 'u {
    exact_shown(Value::Exact(Fraction::pow10(exp10)), None, unit.into())
}

/// What one stored number is worth, with `unit`: a power of ten with its prefix ([decade_text]), else exactly in the
/// unit itself; rounded to a readout's digits after a "~" where its decimals do not end.
pub fn worth_text<'u>(scale: Magnitude, unit: impl Into<DisplayUnit<'u>>) -> String {
    worth_shown(scale, unit).to_string()
}

/// [worth_text], written straight into a formatter.
pub(crate) fn worth_shown<'u>(scale: Magnitude, unit: impl Into<DisplayUnit<'u>>) -> impl fmt::Display + 'u {
    let unit = unit.into();
    let t = unit.tree();
    let ratio = scale.to_ratio();
    let power = ratio.is_some_and(|(n, d)| (n == 1 && is_power_of_ten(d)) || (d == 1 && is_power_of_ten(n)));
    let most = if ratio.is_some_and(|(_, d)| ends(d)) {
        EXACT
    } else {
        Field::still(Decimals::significant(Digits::DEFAULT.readout()))
    };
    let field = in_prefix(most, (unit.is_empty() || !power).then_some(Prefix::Unit));
    let whole = ratio.and_then(|(n, d)| Some(Fraction::new(i128::try_from(n).ok()?, d)));
    let v = whole.map_or_else(|| Value::from(scale.to_f64()), Value::Exact);
    fmt::from_fn(move |f| write!(f, "{}", field.show(&mut Held::new(), Some(v), &t)))
}

/// Whether the decimals of a whole number over `d` end: `d`, of a reduced ratio, holds only twos and fives.
const fn ends(mut d: u128) -> bool {
    while d > 0 && d.is_multiple_of(2) {
        d /= 2;
    }
    while d > 0 && d.is_multiple_of(5) {
        d /= 5;
    }
    d == 1
}

const fn is_power_of_ten(mut x: u128) -> bool {
    while x > 1 && x.is_multiple_of(10) {
        x /= 10;
    }
    x == 1
}

/// A readout's form and what it was made from beside its unit, so a layout over the same range makes it no second time.
#[derive(Debug, Clone, Copy)]
pub(super) struct Made {
    range: ValueRange,
    digits: (u8, DigitsFrom),
    width: NumberWidth,
    /// What was held before.
    held: Held,
    form: LaneDigits,
}

impl Made {
    /// [LaneDigits::of_lane_held], taken from `made` where that was made from the same.
    pub(super) fn of_lane_held(
        made: &mut Option<Self>,
        held: &mut Held,
        (range, digits): (ValueRange, (u8, DigitsFrom)),
        (unit, width): (DisplayUnit<'_>, NumberWidth),
    ) -> LaneDigits {
        let kept = made.filter(|m| (m.range, m.digits, m.width, m.held) == (range, digits, width, *held));
        if let Some(kept) = kept {
            *held = kept.form.held;
            return kept.form;
        }
        let before = *held;
        let form = LaneDigits::of_lane_held(held, range, digits, (unit, width));
        *made = Some(Self { range, digits, width, held: before, form });
        form
    }
}

/// What a lane's numbers keep from frame to frame: the prefix of each row's range and what each channel's readout
/// held, for one unit and one count of digits.
#[derive(Default)]
pub(super) struct Steady {
    unit: String,
    digits: u8,
    /// By row of the lane.
    pub(super) rows: Vec<Held>,
    /// By channel, at the cursor.
    pub(super) cursor: Vec<Held>,
    /// By channel, at the pointer.
    pub(super) pointer: Vec<Held>,
    /// The form last made.
    pub(super) made: Option<Made>,
    /// The age of the sample held at the cursor.
    pub(super) cursor_age: HeldLength,
    /// The age of the sample held at the pointer.
    pub(super) pointer_age: HeldLength,
}

impl Steady {
    /// Makes room for `rows` rows and `channels` channels, forgetting what was held for another unit or other digits.
    pub(super) fn start(&mut self, (unit, digits): (&str, u8), rows: usize, channels: usize) {
        if self.unit != unit || self.digits != digits {
            unit.clone_into(&mut self.unit);
            self.digits = digits;
            self.rows.clear();
            self.cursor.clear();
            self.pointer.clear();
            self.made = None;
        }
        self.rows.resize(rows, Held::new());
        self.cursor.resize(channels, Held::new());
        self.pointer.resize(channels, Held::new());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::series::FIGURE_SPACE as F;

    #[test]
    fn a_form_kept_is_the_one_made_anew() {
        let unit = DisplayUnit::new("A", None);
        let (mut made, mut held, mut anew) = (None, Held::new(), Held::new());
        let digits = (4, DigitsFrom::Span);
        // to and fro over a power of a thousand, each twice, where what is held decides the prefix
        for hi in [0.3, 0.3, 1.1, 1.1, 0.9, 0.9, 1.3, 1.3, 0.3] {
            let range = ValueRange::tight(0.0, hi);
            let kept = Made::of_lane_held(&mut made, &mut held, (range, digits), (unit, NumberWidth::Natural));
            let fresh = LaneDigits::of_lane_held(&mut anew, range, digits, (unit, NumberWidth::Natural));
            assert_eq!((kept, held), (fresh, anew), "up to {hi} A");
        }
    }

    /// The text of a value without the spaces before it: what it says, not where it stands.
    trait Said: Copy {
        fn said<'u>(self, v: f64, unit: impl Into<DisplayUnit<'u>>) -> String;
    }

    impl Said for LaneDigits {
        fn said<'u>(self, v: f64, unit: impl Into<DisplayUnit<'u>>) -> String {
            self.value_text(v, unit).trim_start_matches(FILL).to_owned()
        }
    }

    /// A range from the round numbers `lo` and `hi`, each digits and a power of ten.
    fn range(lo: (i64, i32), hi: (i64, i32)) -> ValueRange {
        ValueRange {
            lo: Round { mantissa: lo.0, exp10: lo.1 },
            hi: Round { mantissa: hi.0, exp10: hi.1 },
        }
    }

    /// TL-45: a lane picks one prefix from its larger bound and writes its digits there, 3 by default.
    #[test]
    fn a_lane_writes_values_in_one_prefix_and_steady_digits() {
        let three = Digits::DEFAULT.get();
        // ±800 mm/s: millimetres, no decimals
        let mm = LaneDigits::of_range(range((-8, -1), (8, -1)), three, "m/s");
        assert_eq!(mm.unit_alone("m/s".into()).to_string(), "mm/s");
        assert_eq!(mm.said(0.7, "m/s"), "700 mm/s");
        assert_eq!(mm.said(0.701_234, "m/s"), "701 mm/s");
        assert_eq!(mm.said(-0.000_2, "m/s"), "0 mm/s", "a zero has no sign");
        assert_eq!(mm.said(-0.0123, "m/s"), "\u{2212}12 mm/s");
        assert_eq!(mm.said(f64::NAN, "m/s"), "\u{2013} mm/s", "a dash, its unit in place");
        // ±1 m/s: no prefix, two decimals
        let one = LaneDigits::of_range(range((-10, -1), (10, -1)), three, "m/s");
        assert_eq!(one.said(0.7, "m/s"), "0.70 m/s");
        assert_eq!(one.said(0.712_9, "m/s"), "0.71 m/s");
        // the readout, one digit more
        let readout = LaneDigits::of_range(range((-10, -1), (10, -1)), Digits::DEFAULT.readout(), "m/s");
        assert_eq!(readout.said(0.712_9, "m/s"), "0.713 m/s");
    }

    /// TL-45: the digits are a lane's setting: from [Digits::MIN] to [Digits::MAX], 3 unless set, the readout one
    /// more.
    #[test]
    fn the_digits_default_to_three_and_the_readout_to_four() {
        assert_eq!((Digits::default().get(), Digits::default().readout()), (3, 4));
        assert_eq!(Digits::new(0), None);
        assert_eq!(Digits::new(Digits::MAX + 1), None);
        assert_eq!(Digits::new(1).and_then(Digits::fewer), None);
        assert_eq!(Digits::new(Digits::MAX).and_then(Digits::more), None);
        assert_eq!(Digits::DEFAULT.more().map(Digits::get), Some(4));
        // ±12 A with 5 digits: 0.001 A steps, the readout 0.0001 A
        let five = Digits::new(5).expect("in range");
        let d = LaneDigits::of_range(range((-12, 0), (12, 0)), five.get(), "A");
        assert_eq!(d.said(4.371_234, "A"), "4.371 A");
        let r = LaneDigits::of_range(range((-12, 0), (12, 0)), five.readout(), "A");
        assert_eq!(r.said(4.371_234, "A"), "4.3712 A");
    }

    /// TL-45: a lane without a unit writes plain decimals from 0.001 to under a million, else a power of ten by
    /// thousands, with as many digits as one with a unit.
    #[test]
    fn a_lane_without_a_unit_rounds_its_values_too() {
        let unit = LaneDigits::of_range(range((0, 0), (1, 0)), 4, "");
        assert_eq!(unit.said(0.561_033_4, ""), "0.561");
        assert_eq!(unit.said(-0.000_02, ""), "0.000", "a zero has no sign");
        assert_eq!(unit.said(f64::INFINITY, ""), "\u{221e}");
        let tiny = LaneDigits::of_range(range((-5, -7), (5, -7)), 4, "");
        assert_eq!(tiny.said(-4.012_3e-7, ""), "\u{2212}401.2e\u{2212}9");
        assert_eq!(LaneDigits::of_range(range((0, 0), (25, 5)), 3, "").said(1_234_567.0, ""), "1.23e6");
        assert_eq!(LaneDigits::of_range(range((0, 0), (25, 3)), 3, "").said(1234.6, ""), "1\u{2009}235");
        assert_eq!(LaneDigits::of_value(0.012_345, 3, "").said(0.012_345, ""), "0.0123");
    }

    /// TL-45: a narrow range far from zero counts its decimals over its span unless the lane counts them at the bound;
    /// a range through zero, or wider than its bounds, reads the same either way. The prefix stays the bound's.
    #[test]
    fn a_narrow_range_counts_its_digits_over_its_span() {
        let offset = range((10_001, -1), (10_003, -1));
        let of = |r, from, unit| LaneDigits::of_lane(r, (3, from), unit);
        assert_eq!(of(offset, DigitsFrom::Bound, "").said(1000.2344, ""), "1\u{2009}000");
        assert_eq!(of(offset, DigitsFrom::Span, "").said(1000.2344, ""), "1\u{2009}000.234");
        assert_eq!(of(offset, DigitsFrom::Span, "V").said(1000.2344, "V"), "1.000234 kV", "kilovolts from the bound");
        assert_eq!(DigitsFrom::default(), DigitsFrom::Span);
        for wide in [
            range((-12, 0), (12, 0)),
            range((0, 0), (5, 0)),
            range((-8, -1), (8, -1)),
            range((0, 0), (0, 0)),
        ] {
            assert_eq!(of(wide, DigitsFrom::Span, "A"), of(wide, DigitsFrom::Bound, "A"), "{wide:?}");
        }
        let point = range((5, 0), (5, 0));
        assert_eq!(of(point, DigitsFrom::Span, ""), of(point, DigitsFrom::Bound, ""), "no span");
    }

    /// TL-45: the larger bound picks the prefix, angles and every other unit alike; a range of zeros reads as near 1.
    #[test]
    fn the_larger_bound_picks_the_prefix() {
        let of = |lo, hi, unit| LaneDigits::of_range(range(lo, hi), 3, unit);
        assert_eq!(of((0, 0), (1, -3), "m").said(0.000_123, "m"), "0.12 mm");
        assert_eq!(of((-25, -3), (25, -3), "rad").said(0.012_34, "rad"), "12.3 mrad");
        assert_eq!(of((0, 0), (15, 2), "Hz").said(1234.0, "Hz"), "1.23 kHz");
        assert_eq!(of((0, 0), (0, 0), "V").said(0.5, "V"), "0.50 V");
        // a log axis: each value in its own prefix
        assert_eq!(LaneDigits::of_value(0.000_045_6, 3, "A").said(0.000_045_6, "A"), "45.6 \u{b5}A");
        assert_eq!(LaneDigits::of_value(0.0, 3, "A").said(0.0, "A"), "0.00 A");
    }

    /// TL-45: degrees, standard gravity and percent take no prefix, never "−23.9 n°" or "242 mg": a lane writes plain
    /// decimals from 0.001 to under a million, else a power of ten by thousands after the digits, as without a unit.
    #[test]
    fn a_unit_without_prefixes_writes_plain_decimals() {
        let of = |lo, hi, digits, unit| LaneDigits::of_range(range(lo, hi), digits, unit);
        // a slip angle of noise: ±100 n° in thousandths of a millionth of a degree
        let noise = of((-1, -7), (1, -7), 4, "\u{b0}");
        assert_eq!(noise.said(-23.9e-9, "\u{b0}"), "\u{2212}23.9e\u{2212}9 \u{b0}");
        assert_eq!(noise.said(-0.000_012_34, "\u{b0}"), "\u{2212}12\u{2009}340.0e\u{2212}9 \u{b0}");
        assert_eq!(of((-25, 0), (25, 0), 4, "\u{b0}").said(-23.94, "\u{b0}"), "\u{2212}23.94 \u{b0}");
        assert_eq!(of((-5, -1), (5, -1), 3, "g").said(0.2424, "g"), "0.242 g");
        assert_eq!(of((0, 0), (15, 2), 3, "%").said(1234.0, "%"), "1\u{2009}234 %");
        assert_eq!(of((0, 0), (1, 0), 3, "\u{b0}/s").said(0.5, "\u{b0}/s"), "0.50 \u{b0}/s");
        // over a narrow span too
        let span = LaneDigits::of_lane(range((10_000_001, -7), (10_000_002, -7)), (3, DigitsFrom::Span), "\u{b0}");
        assert_eq!(span.said(1.000_000_15, "\u{b0}"), "1.000000150 \u{b0}");
        assert_eq!(LaneDigits::of_value(4.56e-8, 3, "\u{b0}").said(4.56e-8, "\u{b0}"), "45.6e\u{2212}9 \u{b0}");
        // ticks and ranges: exact, without a prefix
        assert_eq!(decade_text(-9, "\u{b0}"), "1e\u{2212}9 \u{b0}");
        assert_eq!(decade_text(-2, "g"), "0.01 g");
        assert_eq!(decade_text(3, "\u{b0}"), "1\u{2009}000 \u{b0}");
        assert_eq!(range((-1, -7), (1, -7)).text("\u{b0}"), "\u{b1}100e\u{2212}9 \u{b0}");
        // a unit that takes them still does
        assert_eq!(of((-5, -1), (5, -1), 3, "m/s\u{b2}").said(0.2424, "m/s\u{b2}"), "242 mm/s\u{b2}");
    }

    /// TL-157: every number takes the integer digits of the range's larger bound in the lane's prefix and a place for its
    /// sign, filled with figure spaces before the sign or zeros after it.
    #[test]
    fn a_number_keeps_its_digits_in_place() {
        // ±50 V with 4 digits: two decimals, two integer digits
        let r = range((-5, 1), (5, 1));
        let at = |width| LaneDigits::of_lane_at(r, (4, DigitsFrom::Bound), "V", width);
        let (spaces, zeros) = (at(NumberWidth::Natural), at(NumberWidth::Fixed { padding: Padding::Zeros }));
        assert_eq!(spaces, at(NumberWidth::Fixed { padding: Padding::FigureSpace }), "spaces either way");
        let t = |v, w: LaneDigits| w.value_text(v, "V");
        assert_eq!(t(5.0, spaces), format!("{F}{F}5.00 V"));
        assert_eq!(t(-5.0, spaces), format!("{F}\u{2212}5.00 V"));
        assert_eq!(t(12.3, spaces), format!("{F}12.30 V"));
        assert_eq!(t(-12.3, spaces), "\u{2212}12.30 V");
        assert_eq!(t(-0.001, spaces), format!("{F}{F}0.00 V"), "a zero has no sign, its place kept");
        assert_eq!(t(5.0, zeros), format!("{F}05.00 V"));
        assert_eq!(t(-5.0, zeros), "\u{2212}05.00 V");
        assert_eq!(t(0.0, zeros), format!("{F}00.00 V"));
        for v in [-50.0, -9.99, -0.004, 0.0, 3.0, 49.99, f64::NAN, f64::INFINITY] {
            assert_eq!(t(v, spaces).chars().count(), 8, "one width within the bound: {v}");
            assert_eq!(t(v, zeros).chars().count(), 8, "one width within the bound: {v}");
        }
        assert_eq!(t(f64::INFINITY, zeros).trim_start_matches(FILL), "\u{221e} V", "no zeros before a sign for it");
        let thousands =
            LaneDigits::of_lane_at(range((0, 0), (5, 3)), (1, DigitsFrom::Bound), "%", NumberWidth::Fixed { padding: Padding::Zeros });
        assert_eq!(thousands.value_text(12.0, "%"), format!("{F}0\u{2009}012 %"), "the thousands' space stays");
    }

    /// TL-157: past its bound a number takes the room it needs; a small value keeps the bound's prefix; the value ticks'
    /// round bounds stand at their own width.
    #[test]
    fn a_number_past_its_bound_takes_its_room() {
        let r = range((-5, 1), (5, 1));
        let at = |padding| LaneDigits::of_lane_at(r, (4, DigitsFrom::Bound), "V", NumberWidth::Fixed { padding });
        let (spaces, zeros) = (at(Padding::FigureSpace), at(Padding::Zeros));
        assert_eq!(spaces.value_text(123.4, "V"), format!("{F}123.40 V"));
        assert_eq!(zeros.value_text(-123.4, "V"), "\u{2212}123.40 V");
        // one prefix from the bound: ±800 mm/s keeps millimetres for a small value
        let mm = LaneDigits::of_range(range((-8, -1), (8, -1)), 3, "m/s");
        assert_eq!(mm.value_text(0.007, "m/s"), format!("{F}{F}{F}7 mm/s"));
        for d in [spaces, zeros] {
            assert_eq!(d.round_shown(r.lo, "V").to_string(), "\u{2212}50");
            assert_eq!(d.round_shown(Round { mantissa: 5, exp10: 0 }, "V").to_string(), "5");
            assert_eq!(d.round_shown(Round::ZERO, "V").to_string(), "0");
        }
    }

    /// TL-157: a range that goes to and fro over a power of a thousand keeps the prefix it had, up to 1 200 and down to
    /// 0.8; another unit or other digits start anew.
    #[test]
    fn a_range_around_a_thousand_keeps_its_prefix() {
        let mut held = Held::new();
        let mut unit_at = |ma: i64| {
            let form = ((4, DigitsFrom::Bound), ("A".into(), NumberWidth::Natural));
            let d = LaneDigits::of_lane_held(&mut held, range((0, 0), (ma, -3)), form.0, form.1);
            (d.said(0.5, "A"), d.round_shown(Round { mantissa: ma, exp10: -3 }, "A").to_string())
        };
        assert_eq!(unit_at(900), ("500.0 mA".to_owned(), "900".to_owned()));
        assert_eq!(unit_at(1100), ("500 mA".to_owned(), "1\u{2009}100".to_owned()), "under 1 200");
        assert_eq!(unit_at(1200), ("0.500 A".to_owned(), "1.2".to_owned()));
        assert_eq!(unit_at(900), ("0.5000 A".to_owned(), "0.9".to_owned()), "from 0.8 up");
        assert_eq!(unit_at(700), ("500.0 mA".to_owned(), "700".to_owned()));
    }

    /// TL-157: a readout on a log axis follows its value over the decades: one width in every prefix, which changes with
    /// a margin.
    #[test]
    fn a_readout_over_decades_keeps_its_width() {
        let mut held = Held::new();
        let mut text = |a: Option<f64>| LaneDigits::following(&mut held, a, 4, "A".into()).maybe_shown(a, "A".into()).to_string();
        let texts = [
            Some(0.98),
            Some(1.1),
            Some(-0.9),
            None,
            Some(0.7),
            Some(1.1),
            Some(3.0),
            Some(4e-6),
            Some(-1.1e-3),
        ]
        .map(&mut text);
        let units: Vec<_> = texts.iter().filter_map(|t| t.split_once(' ')).map(|(_, u)| u.trim_end_matches(F)).collect();
        assert_eq!(units, ["mA", "mA", "mA", "mA", "mA", "mA", "A", "\u{b5}A", "\u{b5}A"], "{texts:?}");
        for t in &texts {
            assert_eq!(t.chars().count(), texts[0].chars().count(), "one width: {texts:?}");
        }
    }

    /// TL-173: a value takes no decimal finer than what its source tells apart, a zero none finer either.
    #[test]
    fn a_value_is_no_finer_than_its_step() {
        let of = |v, step| LaneDigits::of_value_to(v, 4, step, "m").value_text(v, "m");
        assert_eq!(of(0.012_345, 1e-3), "12 mm");
        assert_eq!(of(0.012_345, 1e-4), "12.3 mm");
        assert_eq!(of(0.012_345, 1e-9), "12.35 mm");
        assert_eq!(of(0.0, 0.1), "0.0 m");
        assert_eq!(of(0.012_345, f64::NAN), "12.35 mm", "no step to go by");
    }

    /// TL-45: what one stored number is worth is exact, or marked where its decimals do not end.
    #[test]
    fn a_stored_number_is_worth_an_exact_value() {
        let of = |n, d, unit| worth_text(Magnitude::ratio(n, d), unit);
        assert_eq!(of(1, 1000, "A"), "1 mA");
        assert_eq!(of(1, 1000, ""), "0.001");
        assert_eq!(of(3, 2000, "A"), "0.0015 A");
        assert_eq!(of(1, 1024, ""), "0.000\u{2009}976\u{2009}562\u{2009}5".replace('\u{2009}', ""));
        assert_eq!(of(1, 3, "V"), "~0.3333 V");
    }

    /// TL-45: a range's bounds are written exactly, in its prefix; without a unit as plain decimals.
    #[test]
    fn a_range_is_written_in_its_prefix() {
        assert_eq!(range((-25, -5), (25, -5)).text("m"), "\u{b1}250 \u{b5}m");
        assert_eq!(range((0, 0), (15, -4)).text("m"), "0 to 1.5 mm");
        assert_eq!(range((-12, 0), (12, 0)).text("A"), "\u{b1}12 A");
        assert_eq!(range((-3, 0), (9, 0)).text(""), "\u{2212}3 to 9");
    }

    /// TL-45: a prefix on a unit with a power takes the power too: 6.13e−5 m³ is "61.30 cm³", not "61.30 µm³", and
    /// 7.401e−4 m² "740.1 mm²", not "740.1 µm²". Of two prefixes that put the leading digit from 1 to 999, the one
    /// by thousands; where none does, the closest, and on a tie the fraction.
    #[test]
    fn a_prefix_on_a_power_takes_the_power() {
        let cases: [(f64, &str, &str, &str); 23] = [
            (61.3e-6, "m\u{b3}", "61.30 cm\u{b3}", "not µm³"),
            (740.1e-6, "m\u{b2}", "740.1 mm\u{b2}", "not µm²"),
            (-740.1e-6, "m\u{b2}", "\u{2212}740.1 mm\u{b2}", "negative"),
            (-61.3e-6, "m\u{b3}", "\u{2212}61.30 cm\u{b3}", "negative"),
            (0.0, "m\u{b3}", "0.000 m\u{b3}", "zero"),
            (0.0, "m\u{b2}", "0.000 m\u{b2}", "zero"),
            (2.5e-3, "m\u{b2}", "25.00 cm\u{b2}", "centi where no prefix by thousands fits"),
            (4.2e-9, "m\u{b3}", "4.200 mm\u{b3}", ""),
            (3.2e6, "m\u{b2}", "3.200 km\u{b2}", ""),
            (0.5, "m\u{b2}", "0.5000 m\u{b2}", "the fraction, not 5000 cm²"),
            (5e-3, "m\u{b3}", "5\u{2009}000 cm\u{b3}", "closer than 0.005 m³"),
            (3e-12, "m^2", "3.000 \u{b5}m\u{b2}", "an ASCII power, written as exact_units writes it"),
            (2000.0, "m\u{207b}\u{b9}", "2.000 mm\u{207b}\u{b9}", "(mm)⁻¹ is 1000 m⁻¹"),
            // a power of a unit other than the metre takes the prefixes by thousands only: (µV)² is 1e−12 V²
            (4e-12, "V\u{b2}/Hz", "4.000 \u{b5}V\u{b2}/Hz", ""),
            (4e-4, "V\u{b2}", "400.0 mV\u{b2}", ""),
            // compound units: the prefix on the first factor, its power applied
            (3e-6, "m\u{b2}/s", "3.000 mm\u{b2}/s", ""),
            (61.3e-6, "m\u{b3}/s", "61.30 cm\u{b3}/s", ""),
            (0.0125, "m/s\u{b2}", "12.50 mm/s\u{b2}", "a power after the first factor changes nothing"),
            (0.0125, "N\u{b7}m", "12.50 mN\u{b7}m", ""),
            (0.0125, "kg\u{b7}m\u{b2}", "0.01250 kg\u{b7}m\u{b2}", "a kilogram takes no second prefix"),
            (0.7, "m/s", "700.0 mm/s", "a power of 1 as before"),
            (0.07, "m", "70.00 mm", "no centi on the metre itself"),
            (1.5e-5, "m", "15.00 \u{b5}m", ""),
        ];
        for (v, unit, want, why) in cases {
            let got = LaneDigits::of_value(v, Digits::DEFAULT.readout(), unit).said(v, unit);
            assert_eq!(got, want, "{v} {unit}: {why}");
        }
    }

    /// TL-45: the round numbers of a log axis' ticks and of what a stored number is worth take the power the same way.
    #[test]
    fn a_round_number_on_a_power_takes_the_power() {
        let cases: [(i32, &str, &str); 10] = [
            (-6, "m\u{b2}", "1 mm\u{b2}"),
            (-4, "m\u{b2}", "100 mm\u{b2}"),
            (-3, "m\u{b2}", "10 cm\u{b2}"),
            (6, "m\u{b2}", "1 km\u{b2}"),
            (-6, "m\u{b3}", "1 cm\u{b3}"),
            (-9, "m\u{b3}", "1 mm\u{b3}"),
            (-5, "m\u{b3}", "10 cm\u{b3}"),
            (-1, "m\u{b2}", "0.1 m\u{b2}"),
            (-3, "m", "1 mm"),
            (-2, "m", "10 mm"),
        ];
        for (e, unit, want) in cases {
            assert_eq!(decade_text(e, unit), want, "10^{e} {unit}");
        }
    }

    /// TL-45, TL-157: a lane in a unit with a power picks one prefix the same way, from its larger bound; its range
    /// text and its numbers take it.
    #[test]
    fn a_lane_in_a_power_picks_its_prefix_by_the_power() {
        let r = range((-5, -4), (5, -4));
        assert_eq!(r.text("m\u{b2}"), "\u{b1}500 mm\u{b2}");
        assert_eq!(range((0, 0), (8, -5)).text("m\u{b3}"), "0 to 80 cm\u{b3}");
        let d = LaneDigits::of_range(r, 3, "m\u{b2}");
        assert_eq!(d.unit_alone("m\u{b2}".into()).to_string(), "mm\u{b2}");
        assert_eq!(d.value_text(-7.4e-5, "m\u{b2}"), format!("{F}\u{2212}74 mm\u{b2}"), "three integer digits");
        assert_eq!(d.value_text(4.0e-4, "m\u{b2}"), format!("{F}400 mm\u{b2}"));
        assert_eq!(d.round_shown(r.hi, "m\u{b2}").to_string(), "500");
    }
}
