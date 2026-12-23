//! Tracks counted and compared with a naive count of what was written: fields, samples and cells; damage, dropped
//! items, and the counting thread.

#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod counts;
mod damage;
mod detail;
mod job;
mod tracks;
