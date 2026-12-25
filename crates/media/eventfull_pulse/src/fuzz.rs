//! The body of the fuzz target `pulse-messages`: any bytes read as every message the server may send.

use crate::error::Error;
use crate::frame::{HEADER_BYTES, Header};
use crate::message::{Recorder, Recording, Server, Source, VERSION, VERSION_MIN, delay, kind, list};
use crate::tag::Reader;

/// What came of the bytes, by reading.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Seen {
    /// Whether the header is one of a message within the limits.
    pub header: bool,
    /// Whether they are a control message of some kind.
    pub kind: bool,
    /// The sources they list; `None` for no list of sources.
    pub sources: Option<usize>,
    /// The streams they list; `None` for no list of streams.
    pub recorders: Option<usize>,
    /// Whether they are a server's answer about itself, about a stream made, or about its delay.
    pub answer: bool,
}

/// Reads `input`, whose first byte picks the protocol version, as each message: none may panic, and what one gives is
/// bounded by the bytes it was made from.
///
/// # Panics
///
/// When a list has more entries than the bytes could hold.
pub fn messages(input: &[u8]) -> Seen {
    let Some((first, message)) = input.split_first() else {
        return Seen::default();
    };
    let version = VERSION_MIN + u32::from(*first) % (VERSION - VERSION_MIN + 1);
    let sources = list(&mut Reader::new(message), |from| Source::read(from, version));
    let recorders = list(&mut Reader::new(message), |from| Recorder::read(from, version));
    let count = |found: usize| {
        assert!(found <= message.len(), "{found} entries from {} bytes", message.len());
        found
    };
    let mut from = Reader::new(message);
    Seen {
        header: message.first_chunk::<HEADER_BYTES>().is_some_and(|header| Header::read(header).is_ok()),
        kind: kind(&mut from).is_ok(),
        sources: length(&sources).map(count),
        recorders: length(&recorders).map(count),
        answer: Server::read(&mut Reader::new(message)).is_ok()
            || Recording::read(&mut Reader::new(message)).is_ok()
            || delay(&mut Reader::new(message)).is_ok(),
    }
}

fn length<T>(found: &Result<Vec<T>, Error>) -> Option<usize> {
    found.as_ref().ok().map(Vec::len)
}
