//! Plots, maps, families and limits over made-up tables.

#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod family;
mod limits;
mod map;
mod plot;
