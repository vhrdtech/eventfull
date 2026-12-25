//! Counts written for people: digits grouped by three. Numbers written without allocating: on the stack.

use std::fmt;

use exact_units::Prefix;
use exact_units::format::{Decimals, Field, Held};

use crate::series::UnitTree;

/// A count: every digit, no prefix.
const COUNT: Field = Field::still(Decimals::Places(0)).prefix(Prefix::Unit);

/// `n` with its digits grouped by three: "23 430".
pub fn group_digits(n: u64) -> String {
    Grouped(n).to_string()
}

/// A count written with its digits grouped by three, as [group_digits] writes it, straight into a formatter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Grouped(pub u64);

impl fmt::Display for Grouped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", COUNT.show(&mut Held::new(), Some(self.0), &UnitTree::None).number())
    }
}

/// Text written into `N` bytes on the stack: a number formatted to be read back or looked at, without allocating. A
/// write past `N` bytes fails.
pub(crate) struct StackText<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> StackText<N> {
    /// No text.
    pub(crate) fn new() -> Self {
        Self { bytes: [0; N], len: 0 }
    }

    /// The text written.
    pub(crate) fn as_str(&self) -> &str {
        // only whole `str`s are written, so the bytes up to `len` are UTF-8
        self.bytes.get(..self.len).and_then(|b| std::str::from_utf8(b).ok()).unwrap_or_default()
    }
}

impl<const N: usize> fmt::Write for StackText<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let end = self.len.checked_add(s.len()).ok_or(fmt::Error)?;
        self.bytes.get_mut(self.len..end).ok_or(fmt::Error)?.copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use super::{StackText, group_digits};

    #[test]
    fn digits_grouped_by_three() {
        assert_eq!(group_digits(7), "7", "one digit alone");
        assert_eq!(group_digits(23_430), "23\u{2009}430", "a thousands group");
        assert_eq!(group_digits(1_234_567), "1\u{2009}234\u{2009}567", "two groups");
        assert_eq!(
            group_digits(u64::MAX),
            "18\u{2009}446\u{2009}744\u{2009}073\u{2009}709\u{2009}551\u{2009}615",
            "the most"
        );
    }

    #[test]
    fn stack_text_holds_what_fits() {
        let mut t = StackText::<4>::new();
        assert!(write!(t, "{}", 1234).is_ok() && t.as_str() == "1234", "four bytes fit");
        assert!(write!(t, "5").is_err(), "a fifth does not");
    }
}
