//! Counts written for people: digits grouped by three. Numbers written without allocating: on the stack, and with a
//! true minus sign.

use std::fmt::{self, Write as _};

/// The group separator of counts: a narrow no-break space.
const GROUP_SEP: char = '\u{202F}';

/// `n` with its digits grouped by three: "23 430".
pub fn group_digits(n: u64) -> String {
    Grouped(n).to_string()
}

/// A count written with its digits grouped by three, as [group_digits] writes it, straight into a formatter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Grouped(pub u64);

impl fmt::Display for Grouped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut digits = StackText::<20>::new();
        write!(digits, "{}", self.0)?;
        let s = digits.as_str();
        for (i, c) in s.chars().enumerate() {
            if i > 0 && (s.len() - i).is_multiple_of(3) {
                f.write_char(GROUP_SEP)?;
            }
            f.write_char(c)?;
        }
        Ok(())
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

/// A writer passing text on with its first `-` written as a true minus sign.
pub(crate) struct MinusSign<'w, W: fmt::Write> {
    out: &'w mut W,
    done: bool,
}

impl<'w, W: fmt::Write> MinusSign<'w, W> {
    /// Passes text on to `out`.
    pub(crate) fn new(out: &'w mut W) -> Self {
        Self { out, done: false }
    }
}

impl<W: fmt::Write> fmt::Write for MinusSign<'_, W> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        match s.find('-').filter(|_| !self.done) {
            Some(i) => {
                self.done = true;
                let (a, b) = s.split_at(i);
                self.out.write_str(a)?;
                self.out.write_char(crate::ruler::MINUS)?;
                self.out.write_str(b.get(1..).unwrap_or_default())
            }
            None => self.out.write_str(s),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use super::{MinusSign, StackText, group_digits};

    #[test]
    fn digits_grouped_by_three() {
        assert_eq!(group_digits(7), "7", "one digit alone");
        assert_eq!(group_digits(23_430), "23\u{202F}430", "a thousands group");
        assert_eq!(group_digits(1_234_567), "1\u{202F}234\u{202F}567", "two groups");
        assert_eq!(
            group_digits(u64::MAX),
            "18\u{202F}446\u{202F}744\u{202F}073\u{202F}709\u{202F}551\u{202F}615",
            "the most"
        );
    }

    #[test]
    fn stack_text_holds_what_fits_and_a_minus_is_true() {
        let mut t = StackText::<4>::new();
        assert!(write!(t, "{}", 1234).is_ok() && t.as_str() == "1234", "four bytes fit");
        assert!(write!(t, "5").is_err(), "a fifth does not");
        let mut s = String::new();
        write!(MinusSign::new(&mut s), "{}-{}", -3, -4).expect("a String takes it");
        assert_eq!(s, "\u{2212}3--4", "the first minus only");
    }
}
