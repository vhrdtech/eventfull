//! The contract of steps, used: two steps an analysis needs, a module that breaks the contract, and every check.

#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod bands;
mod baseline;
mod host;
mod hostile;
mod info;
mod messages;
mod module;
mod numerics;
