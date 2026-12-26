//! Tests only: what a test needs `unsafe` for, to force what is rare or wrong.
//!
//! On Unix a child forked from the test and held.
#![deny(unsafe_code)]
#![warn(clippy::undocumented_unsafe_blocks)]

#[cfg(unix)]
mod fork;

#[cfg(unix)]
pub use fork::HeldChild;
