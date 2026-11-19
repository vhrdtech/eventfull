//! Counts written for people: digits grouped by three.

/// The group separator of counts: a narrow no-break space.
const GROUP_SEP: char = '\u{202F}';

/// `n` with its digits grouped by three: "23 430".
pub(crate) fn group_digits(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3 * 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(GROUP_SEP);
        }
        out.push(c);
    }
    out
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
