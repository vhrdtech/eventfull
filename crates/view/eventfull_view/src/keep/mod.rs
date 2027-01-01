//! What a keep rule does to a lane (TL-395).
//!
//! The bars over its kept stretches, the edge of its window, what its head says of the rule (CORE-277), and the texts of the
//! cards.

mod bars;
mod sign;
mod stretch;

use eventfull_module_api::one_line;

pub use bars::{KEPT_BAR_MIN_PX, KeptSpans, KeptUnder, window_edge};
pub use sign::{KeepLive, KeepSign};
pub use stretch::KeptCard;

/// The bytes of a name taken: a reader, a trigger or a person may have any, and a card has one line for it.
const NAME_BYTES_MAX: usize = 64;
/// The bytes taken of why a stretch is kept.
const WHY_BYTES_MAX: usize = 240;

/// The name of a judge, a trigger or a person as a card shows it: one line, cut, without characters that mislead.
pub fn keep_name(name: &str) -> String {
    let end = name.floor_char_boundary(NAME_BYTES_MAX);
    let mut shown = one_line(name.get(..end).unwrap_or_default().to_owned(), NAME_BYTES_MAX);
    if shown.is_empty() {
        return "one without a name".to_owned();
    }
    if end < name.len() {
        shown.push('\u{2026}');
    }
    shown
}

/// Why a stretch is kept as a card shows it: one line, cut, without characters that mislead; none where nothing is left.
fn why_text(why: &str) -> Option<String> {
    let end = why.floor_char_boundary(WHY_BYTES_MAX);
    let mut shown = one_line(why.get(..end).unwrap_or_default().to_owned(), WHY_BYTES_MAX);
    if shown.is_empty() {
        return None;
    }
    if end < why.len() {
        shown.push('\u{2026}');
    }
    Some(shown)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_one_line_cut_and_cleaned() {
        assert_eq!(keep_name("I2C decode"), "I2C decode");
        assert_eq!(keep_name("a\nb\u{202e}c"), "a bc", "no second line, no turned direction");
        assert_eq!(keep_name(" \n"), "one without a name");
        let long = keep_name(&"\u{e9}".repeat(100));
        assert_eq!(long.chars().count(), 33, "64 bytes of two each, and the mark of a cut: {long}");
    }
}
