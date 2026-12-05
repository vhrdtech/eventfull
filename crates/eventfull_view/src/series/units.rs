//! Which display units take an SI prefix (TL-45): "mm/s" and "kV" read well, "n°", "mg" for milli-g and "k%" do not.
//!
//! A unit takes a prefix by its first factor, the text before a `/`, `·`, space, exponent or digit: "°/s" takes none,
//! "m/s²" does. A factor in [UNPREFIXED] takes none; else a factor exact_units names takes what its table says
//! ([PrefixPolicy]); else a factor that is already a prefix on a unit exact_units knows ("mm", "km", "µs") takes none;
//! any other takes one.
//!
//! A symbol of more than one kind of quantity decides by the kind when it is known (TL-160, [DisplayUnit::new]): "g" of
//! a mass is a gram and takes prefixes ("mg", "kg"), "g" of an acceleration is standard gravity and takes none. Without
//! a kind such a symbol takes none, since a prefix would read as the other unit.

use exact_units::{Dim, PrefixPolicy, UnitExpr};

/// Display units that take no prefix, whatever exact_units says of the same symbol: angles in degrees, `g` as standard
/// gravity (an acceleration lane's unit, never grams), ratios, levels and revolutions.
pub const UNPREFIXED: [&str; 20] = [
    "°", "deg", "g", "gₙ", "g0", "%", "‰", "ppm", "ppb", "°C", "°F", "dB", "dBm", "dBV", "dBu", "dBFS", "dBc", "LUFS", "rpm", "rev",
];

/// Kinds a symbol names beside the ones exact_units defines with it, and whether the unit takes a prefix there:
/// standard gravity, an acceleration written "g", takes none.
const OTHER_KINDS: [(&str, Dim<'static>, bool); 1] = [("g", <exact_units::units::Acceleration as exact_units::Unit>::DIM, false)];

/// A unit as a lane or a field writes it: its symbol, and whether it takes an SI prefix there ([takes_prefix], or the
/// kind of quantity it is of where the symbol names several).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct DisplayUnit<'a> {
    symbol: &'a str,
    prefixes: bool,
}

impl<'a> DisplayUnit<'a> {
    /// `symbol` of a quantity of dimension `kind`, where it is known: a unit of a single factor exact_units defines
    /// with that symbol and dimension takes the prefixes its table gives it ("g" of a mass, decimal), one in
    /// the table of other kinds what that says ("g" of an acceleration, none); any other as [takes_prefix] says.
    pub fn new(symbol: &'a str, kind: Option<Dim<'_>>) -> Self {
        let single = first_factor(symbol) == symbol;
        let by_kind = kind.filter(|_| single && !symbol.is_empty()).and_then(|kind| {
            let other = OTHER_KINDS.iter().find(|(s, d, _)| *s == symbol && *d == kind).map(|(.., p)| *p);
            other.or_else(|| policy_of_kind(symbol, kind).map(|p| !matches!(p, PrefixPolicy::None)))
        });
        Self {
            symbol,
            prefixes: by_kind.unwrap_or_else(|| takes_prefix(symbol)),
        }
    }

    /// The symbol: "mm/s", "g", or empty.
    pub fn symbol(self) -> &'a str {
        self.symbol
    }

    /// Whether it takes an SI prefix.
    pub fn takes_prefix(self) -> bool {
        self.prefixes
    }

    /// Whether there is no unit.
    pub fn is_empty(self) -> bool {
        self.symbol.is_empty()
    }
}

/// A unit of no known kind: as [takes_prefix] says.
impl<'a> From<&'a str> for DisplayUnit<'a> {
    fn from(symbol: &'a str) -> Self {
        Self::new(symbol, None)
    }
}

/// SI prefix symbols, longest first where one starts another ("da" before "d").
const PREFIX_SYMBOLS: [&str; 21] = [
    "da", "q", "r", "y", "z", "a", "f", "p", "n", "\u{b5}", "u", "m", "c", "d", "h", "k", "M", "G", "T", "P", "E",
];

/// Whether `unit` takes an SI prefix in a lane's texts: "mm/s" from "m/s", never "n°" from "°". An empty unit takes none.
pub fn takes_prefix(unit: &str) -> bool {
    let factor = first_factor(unit);
    if factor.is_empty() || UNPREFIXED.contains(&factor) {
        return false;
    }
    if let Some(policy) = policy_of(factor) {
        return !matches!(policy, PrefixPolicy::None);
    }
    // a factor that already carries a prefix takes no second one: "mm", "km/h"
    let prefixed = PREFIX_SYMBOLS
        .iter()
        .filter_map(|p| factor.strip_prefix(p))
        .any(|rest| policy_of(rest).is_some_and(|p| !matches!(p, PrefixPolicy::None)));
    !prefixed
}

/// The text of `unit` before its first `/`, `*`, `·`, `⋅`, space, bracket, `^`, digit or superscript.
fn first_factor(unit: &str) -> &str {
    let end = unit
        .char_indices()
        .find(|(_, c)| {
            matches!(
                c,
                '/' | '*' | '\u{b7}' | '\u{22c5}' | ' ' | '(' | ')' | '^' | '0'..='9' | '\u{207b}' | '\u{b9}' | '\u{b2}' | '\u{b3}'
            ) || ('\u{2070}'..='\u{2079}').contains(c)
        })
        .map_or(unit.len(), |(i, _)| i);
    unit.get(..end).unwrap_or(unit)
}

/// The prefixes exact_units gives the named unit written `symbol`, by its symbol or an alias; None for a symbol it does
/// not name.
fn policy_of(symbol: &str) -> Option<PrefixPolicy> {
    exact_units::units::ALL.iter().find_map(|u| match u {
        UnitExpr::Named(def) if def.names.symbol == symbol || def.names.aliases().any(|a| a == symbol) => Some(def.names.prefixes),
        _ => None,
    })
}

/// Radians in one `unit` where exact_units names it as a plane angle ("rad" 1, "°" and "deg" π/180, "rev" 2π), by
/// its symbol, its ASCII form, an alias or its UCUM code; None for any other unit (TL-162).
pub fn radians_per(unit: &str) -> Option<f64> {
    let angle = <exact_units::units::Radian as exact_units::Unit>::DIM;
    let named = |n: &exact_units::UnitNames<'_>| {
        n.symbol == unit || n.ascii == Some(unit) || n.ucum == Some(unit) || n.aliases().any(|a| a == unit)
    };
    exact_units::units::ALL.iter().find_map(|u| match u {
        UnitExpr::Named(def) if def.dim == angle && !unit.is_empty() && named(&def.names) => Some(def.scale.to_f64()),
        _ => None,
    })
}

/// The prefixes exact_units gives the unit written `symbol` of dimension `kind`; None where it defines none such.
fn policy_of_kind(symbol: &str, kind: Dim<'_>) -> Option<PrefixPolicy> {
    exact_units::units::ALL.iter().find_map(|u| match u {
        UnitExpr::Named(def) if def.dim == kind && (def.names.symbol == symbol || def.names.aliases().any(|a| a == symbol)) => {
            Some(def.names.prefixes)
        }
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use exact_units::Unit as _;
    use exact_units::units::{Acceleration, Gram, Meter, Second};

    use super::{DisplayUnit, takes_prefix};

    /// TL-45: SI units and those the SI lets take a prefix do; degrees, standard gravity, ratios, levels, units already
    /// prefixed and units exact_units marks as taking none do not.
    #[test]
    fn only_units_that_take_a_prefix_get_one() {
        for unit in ["m", "m/s", "m/s\u{b2}", "V", "A", "Hz", "s", "rad", "rad/s", "W", "Pa", "bit"] {
            assert!(takes_prefix(unit), "{unit} takes a prefix");
        }
        for unit in [
            "", "°", "°/s", "deg", "g", "%", "‰", "ppm", "°C", "dB", "dBm", "rpm", "mm", "mm/s", "km/h", "\u{b5}s", "min", "h",
        ] {
            assert!(!takes_prefix(unit), "{unit} takes none");
        }
    }

    /// TL-160: "g" decides by its kind. A gram, a mass, takes prefixes; standard gravity, an acceleration, takes none;
    /// with no kind known it takes none. A symbol of one kind takes what it takes alone, whatever the kind says.
    #[test]
    fn g_takes_a_prefix_as_a_mass_and_none_as_an_acceleration() {
        assert!(DisplayUnit::new("g", Some(Gram::DIM)).takes_prefix(), "grams: mg, kg");
        assert!(!DisplayUnit::new("g", Some(Acceleration::DIM)).takes_prefix(), "standard gravity: no mg");
        assert!(!DisplayUnit::new("g", None).takes_prefix(), "an unknown kind: none");
        assert!(!DisplayUnit::from("g").takes_prefix());
        assert!(DisplayUnit::new("m", Some(Meter::DIM)).takes_prefix());
        assert!(DisplayUnit::new("m/s", Some(Second::DIM)).takes_prefix(), "a compound unit by its symbol");
        assert!(!DisplayUnit::new("°", Some(exact_units::Dim::ONE)).takes_prefix());
        assert!(!DisplayUnit::new("", Some(Gram::DIM)).takes_prefix(), "no unit, no prefix");
        // a lane's value of 12.5 thousandths of a g
        let text = |kind| crate::series::LaneDigits::of_value(0.0125, 3, DisplayUnit::new("g", kind)).value_text(0.0125, "g");
        assert_eq!(text(Some(Gram::DIM)), "12.5 mg");
        assert_eq!(text(Some(Acceleration::DIM)), "0.0125 g");
        assert_eq!(text(None), "0.0125 g");
    }
}
