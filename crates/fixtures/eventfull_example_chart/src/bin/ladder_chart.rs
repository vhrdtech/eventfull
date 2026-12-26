//! The example chart as a program.

use std::process::ExitCode;

fn main() -> ExitCode {
    eventfull_chart_program::run_charts(eventfull_example_chart::module())
}
