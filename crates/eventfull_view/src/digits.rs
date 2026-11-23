//! Counts written for people: digits grouped by three.

use std::fmt::Write as _;

/// The group separator of counts: a narrow no-break space.
const GROUP_SEP: char = '\u{202F}';

/// `n` with its digits grouped by three: "23 430".
pub fn group_digits(n: u64) -> String {
    Grouped(n).to_string()
}

/// A count written with its digits grouped by three, allocating nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Grouped(pub(crate) u64);

impl std::fmt::Display for Grouped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // u64::MAX has 20 digits
        let mut digits = [0u8; 20];
        let mut len = 0;
        let mut v = self.0;
        while let Some(d) = digits.get_mut(len) {
            *d = b'0' + u8::try_from(v % 10).expect("a digit is under 10");
            len += 1;
            v /= 10;
            if v == 0 {
                break;
            }
        }
        for (i, d) in digits.iter().take(len).rev().enumerate() {
            if i > 0 && (len - i).is_multiple_of(3) {
                f.write_char(GROUP_SEP)?;
            }
            f.write_char(char::from(*d))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::group_digits;

    #[test]
    fn digits_grouped_by_three() {
        assert_eq!(group_digits(7), "7", "one digit alone");
        assert_eq!(group_digits(23_430), "23\u{202F}430", "a thousands group");
        assert_eq!(group_digits(1_234_567), "1\u{202F}234\u{202F}567", "two groups");
    }
}
