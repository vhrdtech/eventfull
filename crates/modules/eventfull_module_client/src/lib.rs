//! The app's side of a module that is a program of its own, whatever contract it serves (MOD-14).
//!
//! [Program] starts what the person allowed and puts a limit on each call. [client!](client) makes the client of a contract
//! and a type around the program, for which the contract's crate implements the contract's trait. So an app does not see
//! whether a module is built in or started.
#![forbid(unsafe_code)]

mod client;
mod program;

pub use client::link;
pub use program::{Level, Program};

/// What the code of [client!](client) names.
#[doc(hidden)]
pub mod private {
    pub use wire_weaver_client::{ClientConfig, Commander, Error, WwClient};
}
