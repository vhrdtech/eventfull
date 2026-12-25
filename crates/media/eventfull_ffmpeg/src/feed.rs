//! Where a read takes its packets from: a file, a byte stream such as a pipe or segments fed one after another, or a
//! caller's packets.

use std::io::Read;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, SendError, SyncSender, sync_channel};

use crate::PacketSource;

/// What a read takes its packets from: a file by its path or a byte stream, demuxed by FFmpeg, or a caller's packets.
///
/// A byte stream cannot seek: [`Pump::run`](crate::Pump::run) reads it to its end, and a read that seeks
/// ([`Pump::run_ranges`](crate::Pump::run_ranges), [`Pump::run_from`](crate::Pump::run_from)) fails on it. A packet
/// source seeks through its own index.
pub enum MediaSource {
    /// A file.
    File(PathBuf),
    /// A byte stream: a pipe from another process, or [`MediaSource::segments`]. Its end of data is the stream's end.
    Stream(Box<dyn Read + Send>),
    /// Packets the caller holds, read where they lie.
    Packets(Box<dyn PacketSource>),
}

impl MediaSource {
    /// A byte stream fed segment by segment, such as the segments of an HLS playlist in their order, and its feed.
    ///
    /// The feed holds at most `queue` segments the pump has not read yet; [`SegmentFeed::push`] waits while it is
    /// full. Dropping the feed ends the stream once the pump has read what it holds.
    pub fn segments(queue: NonZeroUsize) -> (Self, SegmentFeed) {
        let (tx, rx) = sync_channel(queue.get());
        let reader = SegmentReader { rx, segment: Vec::new(), at: 0 };
        (Self::Stream(Box::new(reader)), SegmentFeed { tx })
    }
}

impl core::fmt::Debug for MediaSource {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::File(path) => f.debug_tuple("File").field(path).finish(),
            Self::Stream(_) => f.write_str("Stream"),
            Self::Packets(source) => f.debug_tuple("Packets").field(&source.name()).finish(),
        }
    }
}

/// The feed of a [`MediaSource::segments`] stream: segments go in whole, in their order.
#[derive(Debug, Clone)]
pub struct SegmentFeed {
    tx: SyncSender<Vec<u8>>,
}

impl SegmentFeed {
    /// Append `segment` to the stream, waiting while the queue is full; the segment back where the pump is gone.
    pub fn push(&self, segment: Vec<u8>) -> Result<(), SendError<Vec<u8>>> {
        self.tx.send(segment)
    }
}

/// The reading end of a [`SegmentFeed`]: the segments' bytes one after another.
struct SegmentReader {
    rx: Receiver<Vec<u8>>,
    segment: Vec<u8>,
    /// Bytes of `segment` read.
    at: usize,
}

impl Read for SegmentReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        while self.at >= self.segment.len() {
            match self.rx.recv() {
                Ok(segment) => (self.segment, self.at) = (segment, 0),
                Err(_ended) => return Ok(0),
            }
        }
        let left = self.segment.get(self.at..).unwrap_or_default();
        let n = left.len().min(buf.len());
        if let (Some(dst), Some(src)) = (buf.get_mut(..n), left.get(..n)) {
            dst.copy_from_slice(src);
        }
        self.at += n;
        Ok(n)
    }
}
