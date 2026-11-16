//! eventfull_store's tests: results written to scratch folders and read back.
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod chains;
mod common;
mod cut;
mod determinism;
mod follow;
mod handles;
mod live;
mod livelog;
mod procs;
mod results;
mod round_trip;
mod salvage;
mod series;
mod store;
