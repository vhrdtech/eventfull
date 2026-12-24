//! Exports as a whole: golden files, values read back by another CSV reader, stopped and failed jobs, samples.
//!
//! `UPDATE_SNAPSHOTS=1` writes the golden files from what the export gives.

#![expect(clippy::unwrap_used, reason = "a helper of a test fails the test")]
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod golden;
mod job;
mod round_trip;
mod sample_format;
mod samples;
