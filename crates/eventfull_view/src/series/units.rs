//! Which display units take an SI prefix (TL-45): "mm/s" and "kV" read well, "n°", "mg" for milli-g and "k%" do not.
//!
//! A unit takes a prefix by its first factor, the text before a `/`, `·`, space, exponent or digit: "°/s" takes none,
//! "m/s²" does. A factor in [UNPREFIXED] takes none; else a factor exact_units names takes what its table says
//! ([PrefixPolicy]); else a factor that is already a prefix on a unit exact_units knows ("mm", "km", "µs") takes none;
//! any other takes one.

use exact_units::{PrefixPolicy, UnitExpr};

/// Display units that take no prefix, whatever exact_units says of the same symbol: angles in degrees, `g` as standard
/// gravity (an acceleration lane's unit, never grams), ratios, levels and revolutions.
pub const UNPREFIXED: [&str; 20] = [
    "°", "deg", "g", "gₙ", "g0", "%", "‰", "ppm", "ppb", "°C", "°F", "dB", "dBm", "dBV", "dBu", "dBFS", "dBc", "LUFS", "rpm", "rev",
];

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

#[cfg(test)]
mod tests {
    use super::takes_prefix;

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
}
