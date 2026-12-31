//! Series of bits of a store as signals (CORE-274): the promises of `SignalRead` over them, and what only a series has.
#![expect(
    clippy::indexing_slicing,
    clippy::cast_possible_wrap,
    clippy::cast_possible_truncation,
    reason = "a test indexes and counts what it built, a few thousand samples; a wrong one is a failed test"
)]

mod away;
mod series;
mod written;

mod of_series {
    eventfull_signal_testkit::signal_promises!(crate::written::SeriesMaker::default());
}

mod of_joined_series {
    eventfull_signal_testkit::signal_promises!(eventfull_signal_testkit::JoinedMaker(crate::written::SeriesMaker::default()));
}
