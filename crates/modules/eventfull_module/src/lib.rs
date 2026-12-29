//! The kit for the author of a module: a separate program that serves a contract to an app.
//!
//! The author writes the contract's local trait for a type of their own. The kit does the rest:
//!
//! - [serve!](crate::serve) makes the server of a contract from its local trait.
//! - [Described] is the module level every contract mounts: it answers with the module's shape.
//! - [Described::long] runs the work of a long call beside the link, with [reports and cancel](LongWork).
//! - [run] is the program's `main`: it serves on standard input and output, or does what an [option](Command) asks.
//! - [serve_over] serves over any two streams instead, for a program that has a start of its own.
//! - [write_shape_file] and [check_shape_file] keep the file beside the program that a host reads before it starts
//!   anything.
//!
//! A module's standard output carries the contract, so it prints nothing there. What it writes to standard error, the
//! app shows to the person.
//!
//! A module is one program file: the app runs a private copy of it, and nothing beside the program is found from there.
//!
//! A module that computes on the GPU through wgpu sets `InstanceFlags::ALLOW_UNDERLYING_NONCOMPLIANT_ADAPTER`. Without it
//! wgpu hides drivers that have not passed Vulkan's conformance tests, and the module finds no GPU on such a PC, for
//! example one with an Apple GPU under Linux.
#![forbid(unsafe_code)]

mod args;
mod described;
pub mod feed;
mod long;
mod run;
mod serve;
mod shape_file;

pub use args::{ArgsError, Command};
pub use described::Described;
pub use long::LongWork;
pub use run::{ServeError, run, serve_over};
pub use shape_file::{ShapeFileError, check_shape_file, shape_file_of, write_shape_file};

/// What [serve!](crate::serve) names in a module's crate.
#[doc(hidden)]
pub mod private {
    pub use wire_weaver;
    pub use wire_weaver_server::sink::SinkLimits;
    pub use wire_weaver_server::{Backend, Connection, MakeBackend, Pumps, Serves, ServesSinks};
    pub use ww_client_server::COMPACT_VERSION;
    pub use ww_device::LinkConfig;
}
