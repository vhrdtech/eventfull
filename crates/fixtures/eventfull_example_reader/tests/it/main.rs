//! The example reader in the app and as a program, and the guide against the examples.
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod guide;
mod reader;
