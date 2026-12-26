//! The honest charts as a program.

use std::process::ExitCode;

fn main() -> ExitCode {
    eventfull_chart_program::run_charts(eventfull_chart_module_trial::honest())
}
