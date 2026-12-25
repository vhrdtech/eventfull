//! Sizes and ages in words.

use eventfull_view::amount::{Size, SizeText};
use exact_units::Bytes;
use exact_units::origins::UnixSecs;

/// `bytes` to three digits, as drives state their size: "12.4 GB".
pub(crate) fn size(bytes: Bytes<u64>) -> SizeText {
    Size(bytes.get()).label(3)
}

/// `bytes` that change up to `full`, at one unit and width: free of a drive's size, copied of a project's.
pub(crate) fn size_of(bytes: Bytes<u64>, full: Bytes<u64>) -> SizeText {
    Size(bytes.get()).within(Size(full.get()))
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
