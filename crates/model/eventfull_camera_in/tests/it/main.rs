//! Tests of the camera input contract.

#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod fake;
mod follow;
mod format;
mod ring;
mod wire;
