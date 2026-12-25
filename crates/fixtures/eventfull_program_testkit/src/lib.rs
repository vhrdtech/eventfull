//! What a module that is a program is tested with, whatever its contract (MOD-14). For tests only: it panics where a test
//! should fail.
#![forbid(unsafe_code)]

mod bench;
mod check;

pub use bench::{Bench, relay};
pub use check::{check_program, check_shape};
