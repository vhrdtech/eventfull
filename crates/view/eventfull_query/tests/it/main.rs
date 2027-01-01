//! Questions asked of generated projects and tapes, as a program asks them.
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod analysis;
mod bank;
mod facts;
mod rows;
mod source;
mod support;
