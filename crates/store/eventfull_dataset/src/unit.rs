//! A column's unit, known by its symbol.

use std::fmt;
use std::sync::Arc;

use exact_units::registry::ParsedUnit;
use exact_units::{Registry, UnitExpr};

/// The unit tables a symbol is read from.
static TABLES: [&[&UnitExpr]; 1] = [exact_units::units::ALL];
/// The registry of [TABLES].
static REGISTRY: Registry<'static> = Registry::new(&TABLES);

/// The unit of a column, a condition or an axis: its symbol as a person writes it, `mA`, `°C`, `dB`, or none.
///
/// Any text is a unit. One that `exact_units` reads also converts into its relatives ([Self::factor_to]); any other,
/// such as `°C`, `LSB` or `dBm`, goes only with itself.
///
/// ```
/// use eventfull_dataset::Unit;
///
/// let (ma, a) = (Unit::from("mA"), Unit::from("A"));
/// assert_eq!(ma.factor_to(&a), Some(0.001));
/// assert_eq!(ma.factor_to(&Unit::from("V")), None);
/// // an offset lies between them, so no factor converts one into the other
/// assert_eq!(Unit::from("°C").factor_to(&Unit::from("K")), None);
/// assert!(Unit::none().is_none());
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Unit(Arc<str>);

impl Unit {
    /// No unit: a plain number, a code, a count.
    pub fn none() -> Self {
        Self(Arc::from(""))
    }

    /// The symbol, `mA`; empty for none.
    pub fn symbol(&self) -> &str {
        &self.0
    }

    /// Whether there is no unit.
    pub fn is_none(&self) -> bool {
        self.0.is_empty()
    }

    /// What a value in this unit is multiplied by to be in `other`: `Some(0.001)` from `mA` to `A`, `Some(1.0)` into
    /// itself.
    ///
    /// None where the two do not go together: another kind of quantity (`V` and `A`, `N·m` and `J`), a unit against
    /// none, or an offset between them (`°C` and `K`). Two units with a factor may share an axis.
    pub fn factor_to(&self, other: &Self) -> Option<f64> {
        if self == other {
            return Some(1.0);
        }
        let (from, to) = (self.read()?, other.read()?);
        if !from.dim()?.same(to.dim()?) {
            return None;
        }
        let same = |a: &ParsedUnit<'_>, b: &ParsedUnit<'_>| Some(a.quantity()?.converts(b.quantity()?, &()) == Some(true));
        if !(same(&from, &to)? && same(&to, &from)?) {
            return None;
        }
        from.scale()?.checked_div(to.scale()?).ok()?.checked_to_f64()
    }

    /// The unit `exact_units` reads from the symbol; None for none, and for a symbol it does not know.
    fn read(&self) -> Option<ParsedUnit<'static>> {
        if self.is_none() {
            None
        } else {
            REGISTRY.parse_unit(&self.0, None).ok()
        }
    }
}

/// No unit.
impl Default for Unit {
    fn default() -> Self {
        Self::none()
    }
}

/// The unit a person wrote, the spaces around it left out.
impl From<&str> for Unit {
    fn from(symbol: &str) -> Self {
        Self(Arc::from(symbol.trim()))
    }
}

/// The symbol.
impl fmt::Display for Unit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::Unit;

    fn factor(from: &str, to: &str) -> Option<f64> {
        Unit::from(from).factor_to(&Unit::from(to))
    }

    #[test]
    fn relatives_convert_and_others_do_not() {
        for (from, to, by) in [
            ("mV", "V", 1e-3),
            ("kHz", "Hz", 1e3),
            ("V", "V", 1.0),
            ("km/h", "m/s", 1.0 / 3.6),
            ("", "", 1.0),
        ] {
            let got = factor(from, to).unwrap_or_else(|| panic!("{from} into {to}"));
            assert!((got - by).abs() < 1e-12 * by, "{from} into {to}: {got}");
        }
        for (from, to) in [
            ("V", "A"),
            ("N·m", "J"),
            ("dB", "%"),
            ("dB", ""),
            ("%", "V"),
            ("°C", "K"),
            ("°", ""),
            ("LSB", "V"),
            ("dBm", "dB"),
        ] {
            assert_eq!(factor(from, to), None, "{from} into {to}");
            assert_eq!(factor(to, from), None, "{to} into {from}");
        }
    }

    #[test]
    fn a_unit_nobody_knows_goes_with_itself() {
        assert_eq!(factor("parrots", "parrots"), Some(1.0));
        assert_eq!(factor("parrots", "V"), None);
    }
}
