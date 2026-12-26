//! The examples in the app, in short turns and as a program: the same items and samples, bit for bit.

mod bursts;
mod guide;
mod items;
mod level;
mod names;

use eventfull_pipeline_testkit::Program;

/// The module as a program.
const PROGRAM: Program<'_> = Program {
    module: env!("CARGO_BIN_EXE_example_pipeline"),
    relay: env!("CARGO_BIN_EXE_pipeline_relay"),
};
