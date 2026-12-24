//! Tests only: what the programs of this crate share, and the client that calls them.
//!
//! - `module_trial` is an honest module of the trial contract.
//! - `module_hostile` misbehaves on request.

mod client;
mod mode;
mod shape;
mod untrusted;

pub use client::{TrialClient, connect};
pub use mode::Mode;
pub use shape::{GROUP, group, shape};
pub use untrusted::{Answers, Settings, answers, settings};
