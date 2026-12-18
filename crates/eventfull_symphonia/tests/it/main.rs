//! Integration tests of eventfull_symphonia: generated WAV and FLAC clips read by span, by block and reshaped.

#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod clip;
mod details;
mod file;
mod reshape;
