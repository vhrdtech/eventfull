//! Display units, read by exact_units (TL-45): a lane's or a field's unit as exact_units writes it, so that its prefix
//! and its text come from exact_units' formatter ([exact_units::format]): "mm/s", "61.3 cm³", "12.5 mN·m".
//!
//! A symbol exact_units reads without a prefix on a factor is that unit: it takes the prefixes exact_units chooses,
//! by the unit's first factor and its power ("mm²" is (mm)², 10⁻⁶ m²), and none where that factor takes none ("°/s",
//! "kg·m²", "min"). Any other symbol is known by its symbol only and takes none: one already prefixed ("mm", "km/h"),
//! one exact_units does not name, and one in [UNPREFIXED].
//!
//! A symbol decides by its kind when the kind is known (TL-160, [DisplayUnit::new]): "g" of a mass is exact_units' gram
//! and takes prefixes ("mg", "kg"). "g" of any other kind takes none, since a prefix would read as grams: an
//! acceleration in g is exact_units' standard gravity, written "g_n", which takes none.

use std::sync::Arc;

use exact_units::format::{Format, NoUnit};
use exact_units::registry::ParsedUnit;
use exact_units::tree::{Node, Tree};
use exact_units::{Dim, Fraction, Prefix, Registry, UnitExpr};

/// Display units that take no prefix, whatever exact_units says of the same symbol.
///
/// Angles in degrees, `g` as standard gravity (an acceleration lane's unit, never grams), ratios, levels and
/// revolutions; a kind read first can say otherwise ("g" of a mass).
pub const UNPREFIXED: [&str; 20] = [
    "°", "deg", "g", "gₙ", "g0", "%", "‰", "ppm", "ppb", "°C", "°F", "dB", "dBm", "dBV", "dBu", "dBFS", "dBc", "LUFS", "rpm", "rev",
];

/// The unit tables a symbol is read from.
static TABLES: [&[&UnitExpr]; 1] = [exact_units::units::ALL];
/// The registry of [TABLES].
static REGISTRY: Registry<'static> = Registry::new(&TABLES);

/// A unit as exact_units writes it: read from its symbol, known by that symbol only, or none.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum UnitTree<'a> {
    /// A unit exact_units read, without a prefix on any factor.
    Read(ParsedUnit<'static>),
    /// A unit known by its symbol only: written as it is, without a prefix.
    Symbol(&'a str),
    /// No unit: a plain number ([NoUnit]).
    None,
}

impl<'a> Tree<'a> for UnitTree<'a> {
    fn node(&self) -> Option<Node<'a, Self>> {
        match *self {
            Self::Read(u) => Some(u.node()?.map(Self::Read)),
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

/// A unit as a lane or a field writes it: its symbol, and the unit exact_units writes for it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayUnit<'a> {
    symbol: &'a str,
    tree: UnitTree<'a>,
}

/// A unit read once from its symbol and kept, by the look of a lane or the field of a track: a layout takes it as a
/// [DisplayUnit] without reading the symbol again.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LaneUnit {
    symbol: String,
    /// What exact_units read; none for a unit known by its symbol only, and for no unit.
    read: Option<Arc<ParsedUnit<'static>>>,
}

impl LaneUnit {
    /// `symbol` of a quantity of dimension `kind`, where it is known, read as [DisplayUnit::new] reads it.
    pub fn new(symbol: impl Into<String>, kind: Option<Dim<'_>>) -> Self {
        let symbol = symbol.into();
        let read = match DisplayUnit::new(&symbol, kind).tree {
            UnitTree::Read(unit) => Some(Arc::new(unit)),
            UnitTree::Symbol(_) | UnitTree::None => None,
        };
        Self { symbol, read }
    }

    /// `unit` kept: not read again.
    pub(crate) fn of(unit: DisplayUnit<'_>) -> Self {
        let read = match unit.tree {
            UnitTree::Read(read) => Some(Arc::new(read)),
            UnitTree::Symbol(_) | UnitTree::None => None,
        };
        Self { symbol: unit.symbol.to_owned(), read }
    }

    /// The symbol: "mm/s", "g", or empty.
    pub fn symbol(&self) -> &str {
        &self.symbol
    }

    /// Whether there is no unit.
    pub fn is_empty(&self) -> bool {
        self.symbol.is_empty()
    }

    /// It as a lane writes it.
    pub fn display(&self) -> DisplayUnit<'_> {
        let symbol = self.symbol.as_str();
        let tree = match &self.read {
            Some(unit) => UnitTree::Read(**unit),
            None if symbol.is_empty() => UnitTree::None,
            None => UnitTree::Symbol(symbol),
        };
        DisplayUnit { symbol, tree }
    }
}

/// A unit of no known kind.
impl From<&str> for LaneUnit {
    fn from(symbol: &str) -> Self {
        Self::new(symbol, None)
    }
}

impl<'a> DisplayUnit<'a> {
    /// `symbol` of a quantity of dimension `kind`, where it is known: read by exact_units with that dimension first
    /// ("g" of a mass is a gram), then, unless it is in [UNPREFIXED], without one. That takes a while: what draws the same
    /// unit in each frame keeps a [LaneUnit].
    pub fn new(symbol: &'a str, kind: Option<Dim<'_>>) -> Self {
        let bare = |u: &ParsedUnit<'static>| u.factors().all(|f| f.reading.prefix == Prefix::Unit);
        let read = || {
            let by_kind = kind.and_then(|k| REGISTRY.parse_unit(symbol, Some(k)).ok()).filter(bare);
            by_kind.or_else(|| {
                (!UNPREFIXED.contains(&symbol))
                    .then(|| REGISTRY.parse_unit(symbol, None).ok())
                    .flatten()
                    .filter(bare)
            })
        };
        let tree = if symbol.is_empty() {
            UnitTree::None
        } else {
            read().map_or(UnitTree::Symbol(symbol), UnitTree::Read)
        };
        Self { symbol, tree }
    }

    /// The symbol: "mm/s", "g", or empty.
    pub fn symbol(self) -> &'a str {
        self.symbol
    }

    /// Whether exact_units writes it with an SI prefix for some value: for a thousandth or a thousand of it.
    pub fn takes_prefix(self) -> bool {
        let t = self.tree;
        [-3, 3].into_iter().any(|e| Format::new().prefix_for(Fraction::pow10(e), &t) != Prefix::Unit)
    }

    /// Whether there is no unit.
    pub fn is_empty(self) -> bool {
        self.symbol.is_empty()
    }

    /// The unit exact_units writes, [UnitTree::None] without one.
    pub(crate) fn tree(self) -> UnitTree<'a> {
        self.tree
    }
}

/// No unit.
impl Default for DisplayUnit<'_> {
    fn default() -> Self {
        Self::from("")
    }
}

/// A unit of no known kind.
impl<'a> From<&'a str> for DisplayUnit<'a> {
    fn from(symbol: &'a str) -> Self {
        Self::new(symbol, None)
    }
}

/// Whether `unit`, of no known kind, takes an SI prefix in a lane's texts ([DisplayUnit::takes_prefix]): "mm/s" from
/// "m/s", never "n°" from "°". An empty unit takes none.
pub fn takes_prefix(unit: &str) -> bool {
    DisplayUnit::from(unit).takes_prefix()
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

#[cfg(test)]
mod tests {
    use exact_units::Unit as _;
    use exact_units::units::{Acceleration, Gram, Meter, Second, StandardGravity};

    use super::{DisplayUnit, LaneUnit, takes_prefix};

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

    /// TL-377: a unit kept by a lane is written as the same one read in each layout.
    #[test]
    fn a_kept_unit_is_the_one_read_anew() {
        for (symbol, kind) in [
            ("A", None),
            ("", None),
            ("g", None),
            ("g", Some(Gram::DIM)),
            ("g", Some(Acceleration::DIM)),
            ("mm/s", None),
            ("ticks", None),
        ] {
            assert_eq!(LaneUnit::new(symbol, kind).display(), DisplayUnit::new(symbol, kind), "{symbol:?} of {kind:?}");
        }
        assert_eq!(LaneUnit::default(), LaneUnit::from(""));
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
        let text = |kind| {
            let g = DisplayUnit::new("g", kind);
            crate::series::LaneDigits::of_value(0.0125, 3, g).value_text(0.0125, g)
        };
        assert_eq!(text(Some(Gram::DIM)), "12.5 mg");
        assert_eq!(text(Some(Acceleration::DIM)), "0.0125 g");
        assert_eq!(text(None), "0.0125 g");
    }

    /// TL-45: exact_units reads a unit with a power or of several factors and chooses its prefix; one already
    /// prefixed, or with a power of zero, takes none. A field of a known kind reads the same: 6.13e−5 m³ of a volume
    /// is "61.30 cm³" (TL-160).
    #[test]
    fn exact_units_reads_powers_and_compound_units() {
        let takes = [
            ("m\u{b2}", true),
            ("m\u{b3}/s", true),
            ("V\u{b2}", true),
            ("N\u{b7}m", true),
            ("mm\u{b2}", false),
            ("kg\u{b7}m\u{b2}", false),
            ("m\u{2070}", false),
        ];
        for (unit, prefix) in takes {
            assert_eq!(DisplayUnit::from(unit).takes_prefix(), prefix, "{unit}");
        }
        let volume = exact_units::Dim::new(0, 3, 0, 0, 0, 0, 0);
        let v = 61.3e-6;
        let m3 = DisplayUnit::new("m\u{b3}", Some(volume));
        let text = crate::series::LaneDigits::of_value(v, 4, m3).value_text(v, m3);
        assert_eq!(text, "61.30 cm\u{b3}");
    }
}
