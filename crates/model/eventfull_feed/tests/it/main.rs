//! Tests of both ends of a feed.
#![expect(clippy::indexing_slicing, reason = "an index past the end fails the test, as it should")]
mod answer;
mod bank;
mod by_time;
mod cut;
mod feed;
mod lanes;
mod made;
mod memory;
mod order;
mod pump;
mod refuse;
mod sender;
mod writer;
