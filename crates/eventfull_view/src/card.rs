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

/// A size in bytes as a value and its unit: `916 B`, `12.3 kB`, `4.1 MB`, `2.0 GB`, rounded down to a tenth.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size(pub u64);

impl Size {
    /// Its unit: `B`, `kB`, `MB` or `GB`.
    pub fn unit(self) -> &'static str {
        self.scale().0
    }

    /// Its value without the unit, written by [fmt::Display] as `12.3`.
    pub fn value(self) -> SizeValue {
        SizeValue(self)
    }

    fn scale(self) -> (&'static str, u64) {
        match self.0 {
            0..1_000 => ("B", 0),
            1_000..1_000_000 => ("kB", 100),
            1_000_000..1_000_000_000 => ("MB", 100_000),
            _ => ("GB", 100_000_000),
        }
    }
}

impl fmt::Display for Size {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.value(), self.unit())
    }
}

/// A [Size]'s value without its unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SizeValue(Size);

impl fmt::Display for SizeValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let n = self.0.0;
        match self.0.scale() {
            (_, 0) => write!(f, "{n}"),
            (_, scale) => {
                let tenths = n / scale;
                write!(f, "{}.{}", tenths / 10, tenths % 10)
            }
        }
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

    #[test]
    fn a_size_bar_steps_per_doubling_and_stops_full() {
        assert_eq!(size_fill_permille(0), 0);
        assert!(size_fill_permille(12_000) > size_fill_permille(2_000), "a keyframe's bar is longer");
        assert_eq!(size_fill_permille(1 << 24), 1000);
        assert_eq!(size_fill_permille(u64::MAX), 1000);
    }
}
