//! The app's side of an export module that is a program of its own (CORE-230).
//!
//! [ExportProgram::start] starts what the person allowed. An [ExportProgram] then is an
//! [ExportModule](eventfull_export_api::ExportModule) as one built into the app is, so an exporter does not see which of the two
//! it has. What the program answers is untrusted: the exporter checks it, as it checks every module's answers.
#![forbid(unsafe_code)]

mod client;
mod program;

pub use client::{ExportClient, link};
pub use program::{ExportProgram, Level};
