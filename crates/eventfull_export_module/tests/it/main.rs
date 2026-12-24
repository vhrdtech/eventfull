//! The kit: a format of a few lines through the contract, blocks and requests that are wrong, and the files' steps.
#![expect(clippy::unwrap_used, reason = "a helper of a test fails the test")]
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod blocks;
mod levels;
mod module;
