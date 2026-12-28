//! eventfull_player's tests: one binary, a module per part.
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod fakes;
mod fast;
mod join;
mod live;
mod live_stream;
mod marks;
mod play;
mod remote;
mod renew;
mod reopen;
mod synth;
