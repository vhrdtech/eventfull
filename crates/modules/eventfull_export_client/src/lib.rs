//! The app's side of an export module that is a program of its own (CORE-230).
//!
//! [ExportProgram::start] starts what the person allowed. An [ExportProgram] then is an
//! [ExportModule](eventfull_export_api::ExportModule) as one built into the app is, so an exporter does not see which of the two
//! it has. For recorded blocks it is a [BlockModule](eventfull_export_host::BlockModule) too, which sends them over a feed.
//! What the program answers is untrusted: the exporter checks it, as it checks every module's answers.
#![forbid(unsafe_code)]

mod program;

pub use eventfull_module_client::link;
pub use program::{ExportClient, ExportProgram, Level};
