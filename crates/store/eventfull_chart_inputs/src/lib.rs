//! Tracks read as the numbers that charts of timing and of protocols take: seconds, texts and indices, each row with the
//! number of its item, so a click leads back to the tape.
//!
//! - [read_edges]: the times of a track's edges.
//! - [read_exchange]: messages between partners, with their answers and tries; [Exchange::answer_times].
//! - [read_bus]: the frames on a bus by owner.
//!
//! - [EdgesRead], [ExchangeRead], [BusRead]: the same reads in steps, to stop between two and to go on in a growing run.
//!
//! Every read is of sealed items, takes the first ones of its span up to a limit and says how many it left out. It
//! blocks on the store, so a view calls it on a worker thread.

mod bus;
mod edges;
mod error;
mod exchange;
mod pairs;
mod take;
mod words;

pub use bus::{Bus, BusRead, BusSource, FRAMES_MAX, Frame, OWNERS_MAX, read_bus};
pub use edges::{EDGES_MAX, Edges, EdgesRead, read_edges};
pub use error::Error;
pub use exchange::{AnswerTime, Exchange, ExchangeRead, MESSAGES_MAX, Message, Receiver, SOURCES_MAX, Source, read_exchange};
pub use take::{ItemAt, Step};
pub use words::{Digits, Fault, PARTNERS_MAX, Party, TEXT_LEN_MAX, When, Words};
