//! Sound for eventfull: a [Sound] buffer of interleaved samples at a [SoundShape], an audio stream's [AudioInfo],
//! and the reading contract of sound decoders ([SoundRead], [SoundStream]).
//!
//! The sound contract of eventfull's decoders: a crate that decodes or plays sound takes this one, without the store,
//! the view or the picture types. A decoder implements [SoundRead]; a player reads through it. no_std with alloc;
//! builds for `wasm32-unknown-unknown`.

#![no_std]

extern crate alloc;

mod read;
mod sound;

pub use read::{AudioInfo, SoundRead, SoundStream};
pub use sound::{Sound, SoundError, SoundShape};

/// Ticks a second of a source's media clock: a tick is a nanosecond, tick 0 the earliest start of its streams.
pub const TICKS_PER_SECOND: i64 = 1_000_000_000;
