//! Exports as a whole: golden files, values read back by another CSV reader, stopped and failed jobs, samples, modules that
//! answer against the contract.
//!
//! `UPDATE_SNAPSHOTS=1` writes the golden files from what the export gives.

#![expect(clippy::unwrap_used, reason = "a helper of a test fails the test")]
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod faulty;
mod golden;
mod job;
mod raw;
mod round_trip;
mod samples;

use eventfull_export_host::Order;
use eventfull_export_module::Module;
use eventfull_export_module::settings::Group;
use eventfull_export_testkit::{order, with};
use eventfull_export_text::{Csv, Tsv};

/// Both formats of this crate.
fn module() -> Module {
    Module::new("tech.vhrd.text", "Text", "1.0.0", "MIT").format(Csv).format(Tsv)
}

/// A CSV file with the default settings.
fn csv() -> Order {
    order(&module(), "csv", "Test")
}

/// A CSV file with the settings `group`.
fn csv_with(group: &impl Group) -> Order {
    with(csv(), group)
}
