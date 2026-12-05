//! Which display units take an SI prefix (TL-45): "mm/s" and "kV" read well, "n°", "mg" for milli-g and "k%" do not.
//!
//! A unit takes a prefix by its first factor, the text before a `/`, `·`, space, exponent or digit: "°/s" takes none,
//! "m/s²" does. A factor in [UNPREFIXED] takes none; else a factor exact_units names takes what its table says
//! ([PrefixPolicy]); else a factor that is already a prefix on a unit exact_units knows ("mm", "km", "µs") takes none;
//! any other takes one.
//!
//! A symbol decides by its kind when the kind is known (TL-160, [DisplayUnit::new]): "g" of a mass is exact_units' gram
//! and takes prefixes ("mg", "kg"). "g" of any other kind takes none, since a prefix would read as grams: an
//! acceleration in g is exact_units' standard gravity, written "g_n", which takes none.
//!
//! A prefix binds to the first factor and its power applies to both, as the SI writes it: "mm²" is (mm)², 10⁻⁶ m², and
//! "cm³/s" is 10⁻⁶ m³/s ([DisplayUnit::power]). The power is read from the symbol, since that is what a reader applies.
//! A power of the metre takes centi too, as "cm²" and "cm³" are common ([DisplayUnit::takes_centi]).

use exact_units::{Dim, PrefixPolicy, UnitExpr};

/// Display units that take no prefix, whatever exact_units says of the same symbol: angles in degrees, `g` as standard
/// gravity (an acceleration lane's unit, never grams), ratios, levels and revolutions.
pub const UNPREFIXED: [&str; 20] = [
    "°", "deg", "g", "gₙ", "g0", "%", "‰", "ppm", "ppb", "°C", "°F", "dB", "dBm", "dBV", "dBu", "dBFS", "dBc", "LUFS", "rpm", "rev",
];

/// A unit as a lane or a field writes it: its symbol, and whether it takes an SI prefix there ([takes_prefix], or the
/// kind of quantity it is of where the symbol names several).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DisplayUnit<'a> {
    symbol: &'a str,
    prefixes: bool,
    power: i8,
}

impl<'a> DisplayUnit<'a> {
    /// `symbol` of a quantity of dimension `kind`, where it is known: a unit of a single factor exact_units defines
    /// with that symbol and dimension takes the prefixes its table gives it ("g" of a mass, decimal; "g_n", none); any
    /// other as [takes_prefix] says.
    pub fn new(symbol: &'a str, kind: Option<Dim<'_>>) -> Self {
        let single = first_factor(symbol) == symbol;
        let by_kind = kind
            .filter(|_| single && !symbol.is_empty())
            .and_then(|kind| policy_of_kind(symbol, kind).map(|p| !matches!(p, PrefixPolicy::None)));
        let power = power_of(symbol);
        Self {
            symbol,
            prefixes: power != 0 && by_kind.unwrap_or_else(|| takes_prefix(symbol)),
            power,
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

    /// The power of its first factor, which a prefix takes too: 1 for "m" and "m/s²", 2 for "m²", 3 for "m³/s", −1
    /// for "m⁻¹". A prefix of ten to `p` on it scales the unit by ten to `p` times this.
    pub fn power(self) -> i8 {
        self.power
    }

    /// Whether it takes centi beside the prefixes by thousands: a power of the metre other than the first, "cm²",
    /// "cm³".
    pub fn takes_centi(self) -> bool {
        self.prefixes && self.power != 1 && first_factor(self.symbol) == "m"
    }
}

/// No unit.
impl Default for DisplayUnit<'_> {
    fn default() -> Self {
        Self::from("")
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

/// The power written after the first factor of `unit`: superscript digits, or digits after an optional `^`, with an
/// optional minus; 1 where none is written ("m", "m/s²", "N·m").
fn power_of(unit: &str) -> i8 {
    let rest = unit.get(first_factor(unit).len()..).unwrap_or("");
    let rest = rest.strip_prefix('^').unwrap_or(rest);
    let (negative, rest) = match rest.strip_prefix(['-', '\u{207b}']) {
        Some(r) => (true, r),
        None => (false, rest),
    };
    let digit = |c: char| match c {
        '0'..='9' => c.to_digit(10),
        '\u{2070}' => Some(0),
        '\u{b9}' => Some(1),
        '\u{b2}' => Some(2),
        '\u{b3}' => Some(3),
        '\u{2074}'..='\u{2079}' => Some(u32::from(c) - 0x2070),
        _ => None,
    };
    let mut n: Option<i8> = None;
    for d in rest.chars().map_while(digit) {
        let Ok(d) = i8::try_from(d) else { break };
        n = Some(n.unwrap_or(0).saturating_mul(10).saturating_add(d));
    }
    match n {
        Some(n) if negative => n.saturating_neg(),
        Some(n) => n,
        None => 1,
    }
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
    use exact_units::units::{Acceleration, Gram, Meter, Second, StandardGravity};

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
        assert!(!DisplayUnit::new("g_n", Some(StandardGravity::DIM)).takes_prefix(), "exact_units' standard gravity");
        assert!(!DisplayUnit::from("g_n").takes_prefix(), "exact_units' standard gravity takes none");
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

    /// TL-45: a unit's first factor carries its power, which a prefix takes too; centi only on a power of the metre.
    /// A field of a known kind reads the same: 6.13e−5 m³ of a volume is "61.30 cm³" (TL-160).
    #[test]
    fn a_prefix_takes_the_power_of_its_factor() {
        let powers = [
            ("m", 1),
            ("m/s\u{b2}", 1),
            ("N\u{b7}m", 1),
            ("m\u{b2}", 2),
            ("m\u{b3}/s", 3),
            ("m^2", 2),
            ("m\u{207b}\u{b9}", -1),
            ("m^-2", -2),
            ("", 1),
        ];
        for (unit, power) in powers {
            assert_eq!(DisplayUnit::from(unit).power(), power, "{unit}");
        }
        let centi = [
            ("m\u{b2}", true),
            ("m\u{b3}/s", true),
            ("m", false),
            ("V\u{b2}", false),
            ("mm\u{b2}", false),
        ];
        for (unit, takes) in centi {
            assert_eq!(DisplayUnit::from(unit).takes_centi(), takes, "{unit}: centi on a power of the metre only");
        }
        assert!(!DisplayUnit::from("m\u{2070}").takes_prefix(), "a power of zero takes none");
        let volume = exact_units::Dim::new(0, 3, 0, 0, 0, 0, 0);
        let v = 61.3e-6;
        let text = crate::series::LaneDigits::of_value(v, 4, DisplayUnit::new("m\u{b3}", Some(volume))).value_text(v, "m\u{b3}");
        assert_eq!(text, "61.30 cm\u{b3}");
    }
}
