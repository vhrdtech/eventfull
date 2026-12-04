//! A card's rows: what a tooltip and an info window show of an item or a track, as one shape (TL-144).
//!
//! A card has a title, a line under it and rows of name and value in groups under headings. A row's value may carry a
//! unit, drawn dimmer, and a [Mark]: the colour of the item's category beside it, or a bar of its size. A
//! [Tooltip](crate::decode::Tooltip) holds an item's rows in a kept buffer, a [Sheet](crate::sheet::Sheet) a track's
//! as strings; both read out as [Row]s, and `eventfull_timeline`'s card draws them.

use std::fmt;

/// What a row shows beside its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mark {
    /// Nothing.
    #[default]
    None,
    /// A swatch of colour category `n` (TL-40), the value in its colour: a frame type, a message.
    Category(u8),
    /// A bar filled to `fill_permille` thousandths of its length: a size against [size_fill_permille]'s scale.
    Bar {
        /// How much of the bar is filled, 0 to 1000.
        fill_permille: u16,
    },
}

/// One row of a card, as read out of a [Tooltip](crate::decode::Tooltip) or a [Sheet](crate::sheet::Sheet).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row<'a> {
    /// The heading of the group this row starts; None for a row that goes on the group before it.
    pub heading: Option<&'a str>,
    /// Its name, drawn dimmed.
    pub name: &'a str,
    /// Its value.
    pub value: &'a str,
    /// The value's unit, drawn dimmer after it; empty for none.
    pub unit: &'a str,
    /// What it shows beside its value.
    pub mark: Mark,
}

/// Bits of the largest size a size bar fills: 16 MiB.
const SIZE_BAR_BITS_MAX: u32 = 24;

/// How much of a size bar `bytes` fills, in thousandths: a step per doubling, from 1 byte to 16 MiB, so a 12 kB
/// keyframe stands out from its 2 kB predicted frames.
pub fn size_fill_permille(bytes: u64) -> u16 {
    let bits = bytes.bit_width().min(SIZE_BAR_BITS_MAX);
    // at most 1000 by the min above
    u16::try_from(bits * 1000 / SIZE_BAR_BITS_MAX).unwrap_or(1000)
}

/// A size in bytes as a value and its unit: `916 B`, `12.3 kB`, `4.1 MB`, `2.0 GB`, rounded down to a tenth; or to
/// significant digits ([Size::value_to]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size(pub u64);

impl Size {
    /// Its unit: `B`, `kB`, `MB` or `GB`.
    pub fn unit(self) -> &'static str {
        self.scale().0
    }

    /// Its value without the unit, written by [fmt::Display] as `12.3`: rounded down to a tenth.
    pub fn value(self) -> SizeValue {
        SizeValue { size: self, digits: None }
    }

    /// Its value without the unit to `digits` significant digits, a lane's (TL-45), rounded down: with 3, `12.3`,
    /// `4.19`; with 4, `12.34`. Bytes, and the digits left of the point, are written whole.
    pub fn value_to(self, digits: u8) -> SizeValue {
        SizeValue { size: self, digits: Some(digits) }
    }

    /// Its unit, the bytes in one and their decimal digits.
    fn scale(self) -> (&'static str, u64, u32) {
        match self.0 {
            0..1_000 => ("B", 1, 0),
            1_000..1_000_000 => ("kB", 1_000, 3),
            1_000_000..1_000_000_000 => ("MB", 1_000_000, 6),
            _ => ("GB", 1_000_000_000, 9),
        }
    }
}

impl fmt::Display for Size {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.value(), self.unit())
    }
}

/// A [Size]'s value without its unit: to a tenth, or to significant digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SizeValue {
    size: Size,
    /// Significant digits; None for a tenth.
    digits: Option<u8>,
}

impl fmt::Display for SizeValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let n = self.size.0;
        let (_, one, places) = self.size.scale();
        let whole = n / one;
        let decimals = match self.digits {
            _ if places == 0 => 0,
            None => 1,
            Some(d) => u32::from(d).saturating_sub(whole.checked_ilog10().map_or(1, |l| l + 1)).min(places),
        };
        if decimals == 0 {
            return write!(f, "{whole}");
        }
        let part = (n % one) / 10u64.pow(places - decimals);
        write!(f, "{whole}.{part:0w$}", w = decimals as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_in_their_unit_rounded_down() {
        let shown: Vec<String> = [916, 12_345, 4_199_999, 2_000_000_000].map(|n| Size(n).to_string()).to_vec();
        assert_eq!(shown, ["916 B", "12.3 kB", "4.1 MB", "2.0 GB"]);
        assert_eq!((Size(12_345).value().to_string(), Size(12_345).unit()), ("12.3".to_owned(), "kB"));
    }

    /// TL-45: a size takes a lane's significant digits, rounded down; bytes and whole units stay whole.
    #[test]
    fn sizes_read_to_a_lanes_digits() {
        let to = |n: u64, d: u8| Size(n).value_to(d).to_string();
        assert_eq!([to(916, 3), to(12_345, 3), to(4_199_999, 3), to(2_000_000_000, 3)], ["916", "12.3", "4.19", "2.00"]);
        assert_eq!([to(12_345, 4), to(12_345, 9), to(123_456, 2), to(999, 1)], ["12.34", "12.345", "123", "999"]);
        assert_eq!(to(1_234_567_890_123, 3), "1234", "a size past a thousand GB is whole GB");
    }

    #[test]
    fn a_size_bar_steps_per_doubling_and_stops_full() {
        assert_eq!(size_fill_permille(0), 0);
        assert!(size_fill_permille(12_000) > size_fill_permille(2_000), "a keyframe's bar is longer");
        assert_eq!(size_fill_permille(1 << 24), 1000);
        assert_eq!(size_fill_permille(u64::MAX), 1000);
    }
}
