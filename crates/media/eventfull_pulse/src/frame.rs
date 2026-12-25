//! The 20 bytes before every message, and the limits a message is held to.

use crate::error::Error;

/// Bytes of a message's header.
pub const HEADER_BYTES: usize = 20;

/// Most bytes of a control message: the list of every source of a studio's PC takes some 100 KiB.
pub const MESSAGE_BYTES_MAX: usize = 1024 * 1024;

/// Most bytes of one block of samples; servers send at most 64 KiB.
pub const DATA_BYTES_MAX: usize = 256 * 1024;

/// The channel of a control message.
pub(crate) const CONTROL: u32 = u32::MAX;

/// A message's header, checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// Bytes of the message after the header.
    pub length: usize,
    /// The stream whose samples it carries; `None` for a control message.
    pub channel: Option<u32>,
}

impl Header {
    /// Reads a header.
    ///
    /// # Errors
    ///
    /// [Error::Malformed] for a message longer than the limits, or one that refers to shared memory, which this client
    /// never agrees on.
    pub fn read(bytes: &[u8; HEADER_BYTES]) -> Result<Self, Error> {
        let mut words = [0; HEADER_BYTES / 4];
        for (word, bytes) in words.iter_mut().zip(bytes.as_chunks().0) {
            *word = u32::from_be_bytes(*bytes);
        }
        let [length, channel, _offset_high, _offset_low, flags] = words;
        let channel = Some(channel).filter(|channel| *channel != CONTROL);
        // The lowest byte of a data message's flags is its seek mode, which says nothing about samples captured.
        if flags & !0xFF != 0 {
            return Err(Error::Malformed { what: "a message in shared memory" });
        }
        let most = if channel.is_some() { DATA_BYTES_MAX } else { MESSAGE_BYTES_MAX };
        let length = usize::try_from(length).ok().filter(|length| *length <= most);
        let length = length.ok_or(Error::Malformed { what: "a message longer than any may be" })?;
        Ok(Self { length, channel })
    }

    /// The header of a message of `length` bytes on `channel`.
    ///
    /// # Panics
    ///
    /// For a `length` past 4 GiB: the caller made the message.
    pub fn write(length: usize, channel: Option<u32>) -> [u8; HEADER_BYTES] {
        let length = u32::try_from(length).expect("a message made here is short");
        let mut bytes = [0; HEADER_BYTES];
        let words = [length, channel.unwrap_or(CONTROL), 0, 0, 0];
        for (to, word) in bytes.as_chunks_mut().0.iter_mut().zip(words) {
            *to = word.to_be_bytes();
        }
        bytes
    }
}
