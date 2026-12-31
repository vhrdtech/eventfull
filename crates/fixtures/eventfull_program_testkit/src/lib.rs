//! What a module that is a program is tested with, whatever its contract (MOD-14). For tests only: it panics where a test
//! should fail.
#![forbid(unsafe_code)]

// a browser starts no program
#[cfg(not(target_family = "wasm"))]
mod bench;
#[cfg(not(target_family = "wasm"))]
mod check;
mod shape;

#[cfg(not(target_family = "wasm"))]
pub use bench::{Bench, Installed, relay, runtime};
#[cfg(not(target_family = "wasm"))]
pub use check::check_program;
pub use shape::check_shape;
