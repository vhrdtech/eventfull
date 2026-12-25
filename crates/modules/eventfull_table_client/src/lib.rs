//! The app's side of a step or reader module that is a program of its own (DATA-9, DATA-10).
//!
//! [StepProgram::start] and [ReaderProgram::start] start what the person allowed. Each then is a module of its contract, as
//! one built into the app is. What a program answers is untrusted: `eventfull_table_host` checks it, as it checks every
//! module's answers.
#![forbid(unsafe_code)]

mod reader;
mod step;

pub use reader::{ReaderClient, ReaderProgram};
pub use step::{StepClient, StepProgram};
