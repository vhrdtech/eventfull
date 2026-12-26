//! Tables and grids read through their traits.

#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod foreign_data;
mod grid;
mod model;
mod read;
mod stored;
mod sweep;
mod write;
