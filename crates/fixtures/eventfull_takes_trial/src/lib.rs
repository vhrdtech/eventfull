//! Tests only: the honest reader of recordings (DATA-10). It builds for the web too.
#![forbid(unsafe_code)]

mod runs;
mod takes;

pub use runs::{DIGEST, LEVELS, digest, made, record, samples};
pub use takes::{NOTES, Note, Piece, SOUND, Take, TakesSettings, recording, table, takes, takes_file};
