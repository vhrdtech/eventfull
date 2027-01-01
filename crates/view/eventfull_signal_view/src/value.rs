//! How the value of a bus is written: [ValueStyle] and [Radix].

use std::collections::BTreeMap;
use std::fmt::{self, Write};

use eventfull_signal::{Level, Levels};
use exact_units::Index;

/// Most digits written of a value, its highest ones: a wider value ends in `…`.
pub const VALUE_DIGITS_MAX: u32 = 64;
/// Widest bus written in decimal, in wires: a wider one is written in hex.
const DECIMAL_WIRES_MAX: u32 = 128;

/// The base a value is written in.
///
/// A digit of wires that are not all 0, 1, L or H is `X` where one is unknown, else `Z`. A decimal value with such a wire
/// is written in hex, `0x` before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Radix {
    /// Four wires a digit.
    #[default]
    Hex,
    /// A wire a digit, by the letter of its level.
    Binary,
    /// A number without a sign.
    Unsigned,
    /// A number in two's complement.
    Signed,
}

/// How a signal's values are written: a base, and the names some values have.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ValueStyle {
    /// The base of a value without a name.
    pub radix: Radix,
    /// The names of values, each by its levels: a letter of `01ZXLHWU-` a wire, the highest first.
    pub names: BTreeMap<String, String>,
}

/// The digit of the wires from `low` up, `bits` of them.
fn digit(levels: &Levels<'_>, low: u32, bits: u32) -> char {
    let (mut value, mut is_open) = (0, false);
    for i in 0..bits {
        match levels.level(Index::new(low + i)) {
            Some(Level::Zero | Level::L) => {}
            Some(Level::One | Level::H) => value |= 1 << i,
            Some(Level::Z) => is_open = true,
            _ => return 'X',
        }
    }
    if is_open {
        'Z'
    } else {
        char::from_digit(value, 16).unwrap_or('X').to_ascii_uppercase()
    }
}

/// The digits of a value of `width` wires, `bits` wires each, the highest first.
fn digits(out: &mut dyn Write, levels: &Levels<'_>, width: u32, bits: u32) -> fmt::Result {
    let count = width.div_ceil(bits);
    for k in (count.saturating_sub(VALUE_DIGITS_MAX)..count).rev() {
        let low = k * bits;
        out.write_char(digit(levels, low, bits.min(width - low)))?;
    }
    if count > VALUE_DIGITS_MAX { out.write_char('…') } else { Ok(()) }
}

/// The letters of `width` wires, the highest first.
fn letters(out: &mut dyn Write, levels: &Levels<'_>, width: u32) -> fmt::Result {
    for wire in (width.saturating_sub(VALUE_DIGITS_MAX)..width).rev() {
        out.write_char(levels.level(Index::new(wire)).map_or('?', Level::letter))?;
    }
    if width > VALUE_DIGITS_MAX { out.write_char('…') } else { Ok(()) }
}

/// The number of `width` wires; None where a wire is not 0, 1, L or H, or there are too many.
fn number(levels: &Levels<'_>, width: u32) -> Option<u128> {
    if width > DECIMAL_WIRES_MAX {
        return None;
    }
    let is_number = |i: usize, word: &u64| {
        let unknown = levels.other.and_then(|p| p.get(i)).copied().unwrap_or(0);
        (unknown == 0).then_some(u128::from(*word) << (64 * i))
    };
    levels.value.iter().enumerate().try_fold(0, |all, (i, word)| Some(all | is_number(i, word)?))
}

impl ValueStyle {
    /// The style of base `radix`, no value named.
    pub fn of(radix: Radix) -> Self {
        Self { radix, names: BTreeMap::new() }
    }

    /// The name of the value `levels`, where it has one.
    pub fn name(&self, levels: Levels<'_>, width: u32) -> Option<&str> {
        let longest = self.names.keys().next_back().map_or(0, String::len);
        if longest != width as usize {
            return None;
        }
        let letter = |wire| levels.level(Index::new(wire)).map_or('?', Level::letter);
        let key: String = (0..width).rev().map(letter).collect();
        self.names.get(&key).map(String::as_str)
    }

    /// Writes `levels` of a signal of `width` wires: its name, or the value in the base. A single wire is its letter.
    ///
    /// # Errors
    ///
    /// Those of `out`.
    pub fn write(&self, out: &mut dyn Write, levels: Levels<'_>, width: u32) -> fmt::Result {
        if !self.names.is_empty()
            && let Some(name) = self.name(levels, width)
        {
            return out.write_str(name);
        }
        if width == 1 {
            return letters(out, &levels, width);
        }
        match (self.radix, number(&levels, width)) {
            (Radix::Hex, _) => digits(out, &levels, width, 4),
            (Radix::Binary, _) => letters(out, &levels, width),
            (Radix::Unsigned, Some(n)) => write!(out, "{n}"),
            (Radix::Signed, Some(n)) => {
                let unused = 128 - width;
                write!(out, "{}", ((n << unused).cast_signed()) >> unused)
            }
            (Radix::Unsigned | Radix::Signed, None) => {
                out.write_str("0x")?;
                digits(out, &levels, width, 4)
            }
        }
    }
}
