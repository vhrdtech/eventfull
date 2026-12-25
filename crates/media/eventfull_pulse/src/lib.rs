//! A small client of PulseAudio's native protocol, which PipeWire serves too: what a program needs to record from a
//! desktop's sound server beside other programs.
//!
//! [Client] connects to the local server ([Address], [Cookie]), lists its sources and the programs that record from
//! them, records from one and tells what changes. It sets nothing on the server. Messages are parsed in [message] over
//! the tagged values of [tag], without a socket.
//!
//! What the server sends is not trusted: every length and count has a limit, memory grows with the bytes that came,
//! and an answer has a time limit. Shared memory is never agreed on, so samples come through the socket alone.

#[cfg(unix)]
mod client;
mod error;
#[cfg(all(unix, feature = "fakes"))]
mod fake;
mod find;
mod frame;
#[cfg(feature = "fakes")]
pub mod fuzz;
pub mod message;
pub mod tag;

#[cfg(unix)]
pub use client::{Client, Incoming, REPLY_WAIT};
pub use error::Error;
#[cfg(all(unix, feature = "fakes"))]
pub use fake::{Answer, FakeServer, write_recorder, write_source};
pub use find::{Address, Cookie};
pub use frame::{DATA_BYTES_MAX, HEADER_BYTES, Header, MESSAGE_BYTES_MAX};
pub use message::RequestId;
