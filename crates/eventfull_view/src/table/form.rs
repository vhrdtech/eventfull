//! How a table writes a column of numbers: one prefix down the column, the decimal marks under each other (AX-1).

use std::fmt;

use exact_units::Prefix;
use exact_units::format::{Decimals, Field as NumberField, Format, Held, Value as Exact};

use super::Value;
use crate::series::{DisplayUnit, UnitTree};
use crate::time_text::seconds_per;

/// The most cells of a column measured for its width, spread over its rows. A longer number between them still reads
/// whole, only wider than its neighbours.
const MEASURED_MAX: usize = 4096;
/// The largest number of a column over its smallest, up to which they share a prefix. Past it each has its own, for
/// one prefix would write the small ones as rows of zeros.
const SHARED_PREFIX_SPAN: f64 = 1e6;
/// An integer: every digit, no prefix.
const WHOLE: NumberField = NumberField::still(Decimals::Places(0)).prefix(Prefix::Unit);

/// How the numbers of one column are written, taken from all of them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Form {
    number: NumberField,
    /// The width of the numbers either side of the decimal mark.
    held: Held,
}

impl Form {
    /// The form of a column without a number.
    pub(super) const EMPTY: Self = Self { number: WHOLE, held: Held::new() };

    /// The form of the numbers in `values` of `unit`, to `digits` significant digits.
    pub(super) fn of(values: &[Value], unit: &str, digits: u8) -> Self {
        let unit = DisplayUnit::from(unit);
        let tree = unit.tree();
        let ends = Ends::of(values);
        let number = NumberField::still(Decimals::significant(digits));
        let number = ends.prefix(unit).map_or(number, |p| number.prefix(p));
        let mut form = Self { number, held: Held::new() };
        let stride = values.len().div_ceil(MEASURED_MAX).max(1);
        for v in values.iter().step_by(stride).chain(&ends.extremes()) {
            match *v {
                Value::Int(x) => WHOLE.measure(&mut form.held, Some(x), &UnitTree::None),
                Value::Number(x) => form.number.measure(&mut form.held, Some(exact(x)), &tree),
                Value::Missing | Value::Flag(_) | Value::Text(_) => {}
            }
        }
        form
    }

    /// Writes the integer `x` into `out`.
    pub(super) fn write_int(&self, x: i64, out: &mut impl fmt::Write) -> fmt::Result {
        let mut held = self.held;
        write!(out, "{}", WHOLE.show(&mut held, Some(x), &UnitTree::None).number())
    }

    /// Writes `x` of `unit` into `out`, a `~` before it where the digits do not hold it.
    pub(super) fn write_number(&self, x: f64, unit: &str, out: &mut impl fmt::Write) -> fmt::Result {
        let (tree, mut held) = (DisplayUnit::from(unit).tree(), self.held);
        write!(out, "{}", self.number.show(&mut held, Some(exact(x)), &tree))
    }
}

/// The ends of a column's numbers.
#[derive(Debug, Clone, Copy)]
struct Ends {
    /// The least and the greatest integer.
    ints: Option<(i64, i64)>,
    /// The least and the greatest finite number.
    numbers: Option<(f64, f64)>,
    /// The finite number nearest zero and the one farthest from it, without their signs, zeros left out.
    sizes: Option<(f64, f64)>,
}

impl Ends {
    fn of(values: &[Value]) -> Self {
        let mut ends = Self { ints: None, numbers: None, sizes: None };
        let wider = |ends: Option<(f64, f64)>, x: f64| Some(ends.map_or((x, x), |(a, b)| (a.min(x), b.max(x))));
        for v in values {
            match *v {
                Value::Int(x) => ends.ints = Some(ends.ints.map_or((x, x), |(a, b)| (a.min(x), b.max(x)))),
                Value::Number(x) if x.is_finite() => {
                    ends.numbers = wider(ends.numbers, x);
                    if x != 0.0 {
                        ends.sizes = wider(ends.sizes, x.abs());
                    }
                }
                Value::Number(_) | Value::Missing | Value::Flag(_) | Value::Text(_) => {}
            }
        }
        ends
    }

    /// The ends as cells: the widest numbers of the column.
    fn extremes(&self) -> [Value; 4] {
        let (a, b) = self.ints.map_or((Value::Missing, Value::Missing), |(a, b)| (Value::Int(a), Value::Int(b)));
        let (c, d) = self.numbers.map_or((Value::Missing, Value::Missing), |(a, b)| (Value::Number(a), Value::Number(b)));
        [a, b, c, d]
    }

    /// The one prefix of the column in `unit`: that of its largest number. None where the numbers lie too far apart, or
    /// where that number takes a power of ten.
    fn prefix(&self, unit: DisplayUnit<'_>) -> Option<Prefix> {
        let (least, most) = self.sizes?;
        if most / least > SHARED_PREFIX_SPAN {
            return None;
        }
        // seconds have no kilo
        if most >= 1000.0 && seconds_per(unit.symbol()).is_some() {
            return Some(Prefix::Unit);
        }
        let (format, tree) = (Format::new(), unit.tree());
        (format.exponent_for(exact(most), &tree) == 0).then(|| format.prefix_for(exact(most), &tree))
    }
}

/// `x` as it was given: the digits of an `f32` where it was one, not those of its `f64`.
fn exact(x: f64) -> Exact {
    #[expect(clippy::cast_possible_truncation, reason = "taken only where nothing is lost")]
    let short = x as f32;
    if f64::from(short).to_bits() == x.to_bits() {
        Exact::from(short)
    } else {
        Exact::from(x)
    }
}
