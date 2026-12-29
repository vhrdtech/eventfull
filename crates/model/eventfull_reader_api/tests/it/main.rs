//! The contract of readers, used: a reader of a made format, a module that breaks the contract, and every check.

#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod host;
mod hostile;
mod info;
mod messages;
mod module;
mod random;
mod reading;
mod recordings;
mod rules;
mod sides;
