//! A file read on the thread of a page: the module, the host and the store in turns.
//!
//! The same tests run as any other on a PC, and in Node by `just web-test`.
#![expect(clippy::unwrap_used, reason = "a helper of a test fails the test")]

mod checks;
mod slow;
mod turns;
