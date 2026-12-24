//! Tests only: what the programs of this crate share, and the client that calls them.
//!
//! - `module_trial` is an honest module of the trial contract.
//! - `module_hostile` misbehaves on request.

mod client;
mod feed_client;
mod mode;
mod shape;
mod taken;
mod untrusted;
pub mod untrusted_feed;
mod work;

pub use client::{TrialClient, connect, link};
pub use feed_client::{FeedTrialClient, feed_link};
pub use mode::Mode;
pub use shape::{GROUP, feed_shape, group, shape};
pub use taken::Counted;
pub use untrusted::{Answers, Settings, answers, settings};
pub use work::work;
