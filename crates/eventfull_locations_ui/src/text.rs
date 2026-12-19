//! Sizes and ages in words.

use exact_units::Bytes;
use exact_units::Unit as _;
use exact_units::format::{Digits, Format};
use exact_units::origins::UnixSecs;
use exact_units::units::Byte;

/// `bytes` with an SI prefix and three digits: `12.4 GB`, as drives state their size; below a kilobyte the whole
/// number: `999 B`.
pub(crate) fn bytes(bytes: Bytes<u64>) -> String {
    if bytes.get() < 1000 {
        return format!("{} B", bytes.get());
    }
    #[expect(clippy::cast_precision_loss, reason = "three digits are written")]
    let value = bytes.get() as f64;
    Format::new().digits(Digits::significant(3)).value(value, &Byte::EXPR).to_string()
}

/// How long before `now` the time `then` was: `just now`, `5 min ago`, `3 h ago`, `12 d ago`; `in the future` for a
/// time after `now`.
pub(crate) fn ago(then: UnixSecs<i64>, now: UnixSecs<i64>) -> String {
    let secs = now.raw().saturating_sub(then.raw());
    match secs {
        ..0 => "in the future".to_owned(),
        0..60 => "just now".to_owned(),
        60..3600 => format!("{} min ago", secs / 60),
        3600..86_400 => format!("{} h ago", secs / 3600),
        _ => format!("{} d ago", secs / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_take_a_prefix_and_three_digits() {
        assert_eq!(bytes(Bytes::new(0)), "0 B");
        assert_eq!(bytes(Bytes::new(999)), "999 B");
        assert_eq!(bytes(Bytes::new(12_400_000_000)), "12.4 GB");
        assert_eq!(bytes(Bytes::new(2_000_398_934_016)), "2.00 TB");
    }

    #[test]
    fn ages_read_in_the_largest_whole_unit() {
        let now = UnixSecs::from_raw(1_000_000);
        let at = |before: i64| ago(UnixSecs::from_raw(1_000_000 - before), now);
        assert_eq!(at(-5), "in the future");
        assert_eq!(at(0), "just now");
        assert_eq!(at(59), "just now");
        assert_eq!(at(60 * 5 + 7), "5 min ago");
        assert_eq!(at(3600 * 3), "3 h ago");
        assert_eq!(at(86_400 * 12 + 5), "12 d ago");
    }
}
