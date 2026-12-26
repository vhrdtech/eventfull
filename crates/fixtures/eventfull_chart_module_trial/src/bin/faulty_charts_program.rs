//! Charts that break the contract, as a program.

use std::process::ExitCode;

fn main() -> ExitCode {
    eventfull_chart_program::run_charts(eventfull_chart_module_trial::faulty())
}
