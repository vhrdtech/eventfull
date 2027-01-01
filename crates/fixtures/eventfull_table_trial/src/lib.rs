//! Tests only: step and reader modules, honest and hostile (DATA-9, DATA-10).
#![forbid(unsafe_code)]

mod faulty;
mod faulty_takes;
mod lying;
mod lying_takes;
mod readers;
mod settings;
mod steps;

pub use eventfull_takes_trial::{BITS, NOTES, Note, Piece, SOUND, Take, TakesSettings, takes, takes_file};
pub use faulty::{faulty_readers, faulty_steps};
pub use faulty_takes::{TakeFault, WIDE, WIDE_WORDS, faulty_takes, wide_bank};
pub use lying::{Lie, LyingReaders, LyingSteps};
pub use lying_takes::{LyingTakes, TakeLie};
pub use readers::{counts_file, readers};
pub use settings::{CountsSettings, Order, ScaleSettings};
pub use steps::steps;
