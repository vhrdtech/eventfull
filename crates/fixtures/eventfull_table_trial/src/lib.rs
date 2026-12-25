//! Tests only: step and reader modules, honest and hostile (DATA-9, DATA-10).
#![forbid(unsafe_code)]

mod faulty;
mod lying;
mod readers;
mod settings;
mod steps;

pub use faulty::{faulty_readers, faulty_steps};
pub use lying::{Lie, LyingReaders, LyingSteps};
pub use readers::{counts_file, readers};
pub use settings::{CountsSettings, Order, ScaleSettings};
pub use steps::steps;
