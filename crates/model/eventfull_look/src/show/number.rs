//! Numbers and quantities as text, over exact_units' [Field].

use std::fmt::{self, Write};

use exact_units::format::{Decimals, FIGURE_SPACE, Field, Held, NoUnit, SignPlace, THIN_SPACE, Value};
use exact_units::tree::{Node, Tree};
use exact_units::{Prefix, SIExprOwned, Secs};
use ww_quantity::{DynQuantity, DynUnit};

use super::text::{How, Plain};

/// The spaces that exact_units puts in the place of a sign, a digit or a point.
const FILL: [char; 3] = [FIGURE_SPACE, THIN_SPACE, '\u{2008}'];
/// From here on a time stays in seconds: nobody reads "3.6 ks".
const LONG_MIN: Secs<u16> = Secs::new(1000);

/// The unit of a number, as exact_units writes it with a prefix.
#[derive(Clone, Copy)]
enum Unit<'a> {
    /// Known with its names, which say what prefixes it takes.
    Known(&'a SIExprOwned),
    /// Known by its symbol only, or the scale of a point (°C): it takes no prefix.
    Symbol(&'a str),
    /// None: a plain number.
    None,
}

impl<'a> Tree<'a> for Unit<'a> {
    fn node(&self) -> Option<Node<'a, Self>> {
        match *self {
            Self::Known(unit) => Some(unit.node()?.map(Self::Known)),
            Self::Symbol(symbol) => Some(Node::Named {
                crate_name: None,
                name: symbol,
                symbol,
                names: None,
                dim: None,
                scale: None,
            }),
            Self::None => Some(NoUnit.node()?.map(|NoUnit| Self::None)),
        }
    }
}

/// `x` alone in `unit`, in the prefix given or the one that suits `near`: the number, and the unit with the prefix.
fn lone(x: Value, near: Value, form: (Decimals, Option<Prefix>), unit: &Unit<'_>) -> (String, String) {
    let (decimals, prefix) = form;
    let in_prefix = |field: Field| match prefix {
        Some(prefix) => field.prefix(prefix),
        None => field,
    };
    let field = in_prefix(Field::live(decimals).sign(SignPlace::WhenNegative));
    let mut held = Held::new();
    field.range(&mut held, near, near, unit);
    // for a zero the prefix of what is near stays, its places do not
    field.range(&mut held, x, x, unit);
    let text = field.show(&mut held, Some(x), unit);
    let number = text.number().to_string().trim_start_matches(FILL).to_owned();
    let unit = text.unit().to_string().trim_end_matches(FILL).to_owned();
    (number, unit)
}

/// The power of ten of the first of `digits` digits of `x`, rounded to them. None for zero and what is not finite.
fn decade(x: f64, digits: u8) -> Option<i32> {
    if !x.is_finite() || x == 0.0 {
        return None;
    }
    let places = usize::from(digits.saturating_sub(1));
    format!("{x:.places$e}").rsplit_once('e')?.1.parse().ok()
}

/// What one of the stored numbers of `q` is worth in its unit, where whole numbers are stored.
fn step_of(q: &DynQuantity) -> Option<f64> {
    if q.value.is_float() {
        return None;
    }
    let step = q.prefix.scale_f64(1.0);
    let step = match &q.origin {
        Some(origin) => step / origin.step.checked_to_f64()?,
        None => step,
    };
    (step.is_finite() && step > 0.0).then_some(step)
}

/// The decimals of `x` for `digits` significant digits, none finer than `step`.
fn usual_decimals(x: f64, digits: u8, step: Option<f64>) -> Decimals {
    let finest = decade(x, digits).unwrap_or(0) + 1 - i32::from(digits);
    let place = step.and_then(|step| decade(step, 9)).filter(|place| *place > finest);
    match place.and_then(|place| i8::try_from(place).ok()) {
        Some(step) => Decimals::DownTo { step, most: u8::MAX },
        None => Decimals::significant(digits),
    }
}

/// Whether `unit` is the second.
fn is_second(unit: &DynUnit) -> bool {
    unit.symbol() == "s"
}

/// Writes `q` with its unit: to `digits` significant digits and no finer than it is stored, or to the decimals asked for.
///
/// In hex, in binary and for a key it is the stored number, without a unit: 9C4 for 2500 stored millivolts.
pub(super) fn write_quantity(w: &mut dyn Write, q: &DynQuantity, how: How, digits: u8) -> fmt::Result {
    let whole = q.value.to_i128();
    if how == How::Stored || (matches!(how, How::Hex | How::Binary) && whole.is_some()) {
        return write_number(w, (whole, q.value.to_f64()), how, digits);
    }
    let (x, digits) = (q.to_f64(), digits.max(1));
    let symbol = q.symbol();
    let known = if q.origin.is_none() { q.unit.to_si_expr() } else { None };
    let unit = match &known {
        _ if symbol.is_empty() => Unit::None,
        Some(unit) => Unit::Known(unit),
        None => Unit::Symbol(&symbol),
    };
    let prefix = (x.abs() >= f64::from(LONG_MIN.get()) && is_second(&q.unit)).then_some(Prefix::Unit);
    let step = step_of(q);
    let (about, (number, unit)) = match (how, step) {
        (How::Places(places), _) => ("", lone(x.into(), x.into(), (Decimals::Places(places), prefix), &unit)),
        // under half a step: no digit of it is known
        (_, Some(step)) if x.abs() < step / 2.0 => {
            let about = if x == 0.0 { "" } else { "\u{2248}" };
            (about, lone(Value::from(0.0_f64), step.into(), (Decimals::Places(0), prefix), &unit))
        }
        _ => ("", lone(x.into(), x.into(), (usual_decimals(x, digits, step), prefix), &unit)),
    };
    write!(w, "{about}{number}")?;
    if unit.is_empty() { Ok(()) } else { write!(w, " {}", Plain(&unit)) }
}

/// Writes a number without a unit, `whole` where it is one: every digit of a whole one with a thin space between
/// thousands, another to `digits` significant digits.
pub(super) fn write_number(w: &mut dyn Write, (whole, x): (Option<i128>, f64), how: How, digits: u8) -> fmt::Result {
    match (how, whole) {
        (How::Hex, Some(whole)) => write!(w, "{}{:X}", minus(whole), whole.unsigned_abs()),
        (How::Binary, Some(whole)) => write!(w, "{}{:b}", minus(whole), whole.unsigned_abs()),
        (How::Places(places), whole) => write_places(w, (whole, x), places),
        (How::Stored, Some(whole)) => write!(w, "{whole}"),
        // the shortest digits that read back as the same number
        (How::Stored, None) => write!(w, "{x:?}"),
        (_, Some(whole)) => write_places(w, (Some(whole), x), 0),
        (_, None) => {
            let (number, _) = lone(x.into(), x.into(), (Decimals::significant(digits), None), &Unit::None);
            let (number, power) = number.split_at(number.find('e').unwrap_or(number.len()));
            let number = if number.contains('.') {
                number.trim_end_matches('0').trim_end_matches('.')
            } else {
                number
            };
            write!(w, "{number}{power}")
        }
    }
}

fn minus(whole: i128) -> &'static str {
    if whole < 0 { "\u{2212}" } else { "" }
}

/// Writes a number with `places` decimals and no power of ten.
fn write_places(w: &mut dyn Write, (whole, x): (Option<i128>, f64), places: u8) -> fmt::Result {
    let exact = whole.map(|whole| (i64::try_from(whole), u64::try_from(whole)));
    let value: Value = match (exact, whole) {
        (Some((Ok(whole), _)), _) => whole.into(),
        (Some((_, Ok(whole))), _) => whole.into(),
        // more digits than exact_units holds
        (_, Some(whole)) => return write!(w, "{}{}", minus(whole), whole.unsigned_abs()),
        (_, None) => x.into(),
    };
    let (number, _) = lone(value, value, (Decimals::Places(places), Some(Prefix::Unit)), &Unit::None);
    w.write_str(&number)
}
