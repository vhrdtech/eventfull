//! Tests of both ends of a feed.
#![expect(clippy::indexing_slicing, reason = "an index past the end fails the test, as it should")]
mod answer;
mod by_time;
mod feed;
mod made;
mod order;
mod pump;
mod refuse;
mod sender;
mod writer;
