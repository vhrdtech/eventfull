//! Tests only: what the programs of this crate share, and the client that calls them.
//!
//! - `module_trial` is an honest module of the trial contract.
//! - `module_hostile` misbehaves on request.

mod client;
mod feed_client;
mod feed_shape;
mod mode;
mod shape;
mod taken;
mod tampered;
mod untrusted;
pub mod untrusted_bank;
pub mod untrusted_feed;
pub mod untrusted_store;
mod work;

pub use client::{TrialClient, connect, link};
pub use feed_client::{FeedTrialClient, feed_link};
pub use feed_shape::feed_shape;
pub use mode::Mode;
pub use shape::{GROUP, group, shape};
pub use taken::Counted;
pub use tampered::{serve_one, tampered};
pub use untrusted::{Answers, Settings, answers, settings};
pub use work::work;
