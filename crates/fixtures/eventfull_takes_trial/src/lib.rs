//! Tests only: the honest reader of recordings (DATA-10). It builds for the web too.
#![forbid(unsafe_code)]

mod logic;
mod runs;
mod takes;

pub use logic::{BITS, bank};
pub use runs::{DIGEST, LEVELS, SIGNALS_DIGEST, digest, made, made_signals, record, recorded, samples, signals_digest};
pub use takes::{NOTES, Note, Piece, SOUND, Take, TakesSettings, recording, table, takes, takes_file};
