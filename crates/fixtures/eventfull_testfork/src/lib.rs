//! Tests only: what a test needs `unsafe` for, to force what is rare or wrong.
//!
//! On Unix a child forked from the test and held, on Windows a handle that passes to a started program without being named.
#![deny(unsafe_code)]
#![warn(clippy::undocumented_unsafe_blocks)]

#[cfg(unix)]
mod fork;
#[cfg(windows)]
mod handles;

#[cfg(unix)]
pub use fork::HeldChild;
#[cfg(windows)]
pub use handles::{mark_inherited, write_to};
