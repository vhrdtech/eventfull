//! The rules of the kit's engine: order over the inputs, gaps, what is complete, switches, ends.

mod ends;
mod hostile;
mod keep_around;
mod life;
mod live;
mod logic;
mod looks;
mod order;
mod replace;
mod source;

use eventfull_pipeline_testkit::Program;

/// The module as a program.
const PROGRAM: Program<'_> = Program {
    module: env!("CARGO_BIN_EXE_trial_pipeline"),
    relay: env!("CARGO_BIN_EXE_trial_pipeline_relay"),
};
