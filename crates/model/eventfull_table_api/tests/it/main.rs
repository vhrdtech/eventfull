//! The limits and checks both contracts share.

#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod blocks;
mod cut;
mod drawn;
mod messages;
