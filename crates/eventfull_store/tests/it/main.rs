//! eventfull_store's tests: runs written to scratch folders and read back.
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod chains;
mod common;
mod cut;
mod determinism;
mod event_reads;
mod fixed_rate;
mod follow;
mod handles;
mod live;
mod livelog;
mod procs;
mod recover;
mod relations;
mod repeating;
mod round_trip;
mod runs;
mod salvage;
mod series;
mod store;
mod straighten;
mod timeline;
