//! eventfull_picture's tests: one binary, a module per part.
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod index;
mod picture;
mod read;
