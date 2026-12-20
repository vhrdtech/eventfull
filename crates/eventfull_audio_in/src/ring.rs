//! A bounded ring of preallocated blocks from a backend's capture thread to the stream's reader.
//!
//! The capture thread never allocates and never waits on the reader. When no slot is free it reads the device into a
//! scratch slot and drops it, counting the frames; the reader gets an [EventOwned::Overrun] before the next block, so a
//! drop is never silent. Events from other threads (device and volume callbacks) share the ring through
//! [EventSender]s, bounded by their own count.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel};
use std::time::Duration;

use exact_units::units::{Frame, Item};
use exact_units::{Count, Index, Nanos};
use shrink_wrap::prelude::*;

use crate::stream::{Block, BlockFlags, Captured, EventOwned};

/// What a block carries besides its samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockMeta {
    /// The device position, as [Block::position].
    pub position: Index<Frame, u64>,
    /// Frames in the block.
    pub frames: Count<Frame, u32>,
    /// The performance-counter time of that position, as [Block::host_time].
    pub host_time: Nanos<u64>,
    /// The performance-counter time when the host had read the block.
    pub read_time: Nanos<u64>,
    /// What the device said about the buffer.
    pub flags: BlockFlags,
    /// Frames still waiting in the device's buffer, as [Block::queued].
    pub queued: Option<Count<Frame, u32>>,
}

/// The ring's sizes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RingSize {
    /// Blocks the ring holds.
    pub slots: Count<Item, u16>,
    /// Bytes a block holds: the device's buffer in the stream's format.
    pub slot_bytes: usize, // spirit-level: allow(C0033) a length of byte buffers, which Vec sizes by usize
    /// Events the ring holds besides its blocks.
    pub events: Count<Item, u16>,
}

struct Slot {
    meta: BlockMeta,
    bytes: Vec<u8>,
}

enum Message {
    Block(Box<Slot>),
    Event(EventOwned),
}

/// Events waiting in the ring and events dropped for want of room, shared by every sender.
struct EventCount {
    queued: AtomicUsize,
    max: usize,
    lost: AtomicU64,
}

/// Makes a ring of `size`, all its slots allocated now.
///
/// # Panics
///
/// Never: the free channel is made to hold every slot.
pub fn ring(size: RingSize) -> (RingWriter, RingReader) {
    let slots = usize::from(size.slots.get());
    let events = usize::from(size.events.get());
    let (full_tx, full_rx) = sync_channel(slots + events + 2);
    let (free_tx, free_rx) = sync_channel(slots);
    let empty = |bytes| {
        Box::new(Slot {
            meta: BlockMeta {
                position: Index::new(0),
                frames: Count::new(0),
                host_time: Nanos::new(0),
                read_time: Nanos::new(0),
                flags: BlockFlags::default(),
                queued: None,
            },
            bytes: Vec::with_capacity(bytes),
        })
    };
    for _ in 0..slots {
        free_tx
            .send(empty(size.slot_bytes))
            .expect("the free channel holds every slot and its receiver is alive");
    }
    let count = Arc::new(EventCount {
        queued: AtomicUsize::new(0),
        max: events,
        lost: AtomicU64::new(0),
    });
    let writer = RingWriter {
        free: free_rx,
        events: EventSender { full: full_tx, count: Arc::clone(&count) },
        current: None,
        scratch: empty(size.slot_bytes),
        capacity: size.slot_bytes,
        overrun: None,
    };
    let reader = RingReader { full: full_rx, free: free_tx, count, lent: None, ended: false };
    (writer, reader)
}

/// Sends events into a ring from any thread; an event finding no room is counted and reported as
/// [EventOwned::EventsLost].
#[derive(Clone)]
pub struct EventSender {
    full: SyncSender<Message>,
    count: Arc<EventCount>,
}

impl EventSender {
    /// Queues `event`; returns whether it found room.
    pub fn send(&self, event: EventOwned) -> bool {
        let queued = self.count.queued.fetch_add(1, Ordering::AcqRel);
        if queued >= self.count.max {
            self.count.queued.fetch_sub(1, Ordering::AcqRel);
            self.count.lost.fetch_add(1, Ordering::AcqRel);
            return false;
        }
        if self.full.try_send(Message::Event(event)).is_err() {
            self.count.queued.fetch_sub(1, Ordering::AcqRel);
            self.count.lost.fetch_add(1, Ordering::AcqRel);
            return false;
        }
        true
    }

    /// Queues a report of the events lost so far, if any; returns false when it found no room.
    fn report_lost(&self) -> bool {
        let lost = self.count.lost.swap(0, Ordering::AcqRel);
        if lost == 0 {
            return true;
        }
        if self.send(EventOwned::EventsLost { count: Count::new(lost) }) {
            return true;
        }
        self.count.lost.fetch_add(lost - 1, Ordering::AcqRel);
        false
    }
}

/// The capture thread's end of a ring.
pub struct RingWriter {
    free: Receiver<Box<Slot>>,
    events: EventSender,
    current: Option<Box<Slot>>,
    scratch: Box<Slot>,
    capacity: usize,
    overrun: Option<(Index<Frame, u64>, u64)>,
}

impl RingWriter {
    /// A sender of events into the ring for another thread.
    pub fn events(&self) -> EventSender {
        self.events.clone()
    }

    /// The buffer for the next block's `len` bytes: a free slot, or the scratch slot when the reader is behind;
    /// `None` when `len` is more than a slot holds.
    pub fn buffer(&mut self, len: usize) -> Option<&mut [u8]> {
        if len > self.capacity {
            return None;
        }
        if self.current.is_none() {
            self.current = self.free.try_recv().ok();
        }
        let slot = self.current.as_mut().unwrap_or(&mut self.scratch);
        slot.bytes.resize(len, 0);
        Some(&mut slot.bytes)
    }

    /// Hands the first `len` bytes of the block in [RingWriter::buffer] to the reader, or counts the block dropped
    /// when it was read into scratch.
    pub fn commit(&mut self, meta: BlockMeta, len: usize) {
        let Some(mut slot) = self.current.take() else {
            self.drop_frames(meta);
            return;
        };
        if !self.flush() {
            self.current = Some(slot);
            self.drop_frames(meta);
            return;
        }
        slot.meta = meta;
        slot.bytes.truncate(len);
        match self.events.full.try_send(Message::Block(slot)) {
            Ok(()) => {}
            Err(TrySendError::Full(Message::Block(slot)) | TrySendError::Disconnected(Message::Block(slot))) => {
                self.current = Some(slot);
                self.drop_frames(meta);
            }
            Err(TrySendError::Full(Message::Event(_)) | TrySendError::Disconnected(Message::Event(_))) => {
                unreachable!("the message sent is a block")
            }
        }
    }

    /// Queues `event` after every block committed so far; returns whether it found room.
    pub fn event(&mut self, event: EventOwned) -> bool {
        if !self.flush() {
            self.events.count.lost.fetch_add(1, Ordering::AcqRel);
            return false;
        }
        self.events.send(event)
    }

    /// Queues the overrun and the lost events pending; returns false when one found no room.
    fn flush(&mut self) -> bool {
        if !self.events.report_lost() {
            return false;
        }
        if let Some((at, frames)) = self.overrun {
            if !self.events.send(EventOwned::Overrun { at, frames: Count::new(frames) }) {
                return false;
            }
            self.overrun = None;
        }
        true
    }

    fn drop_frames(&mut self, meta: BlockMeta) {
        let frames = u64::from(meta.frames.get());
        match &mut self.overrun {
            Some((_, dropped)) => *dropped = dropped.saturating_add(frames),
            None => self.overrun = Some((meta.position, frames)),
        }
    }
}

/// The reader's end of a ring.
pub struct RingReader {
    full: Receiver<Message>,
    free: SyncSender<Box<Slot>>,
    count: Arc<EventCount>,
    lent: Option<Box<Slot>>,
    ended: bool,
}

/// What [RingReader::next] found.
#[derive(Debug, PartialEq)]
pub enum Next<'a> {
    /// A block or an event.
    Captured(Captured<'a>),
    /// Nothing within the wait.
    Waiting,
    /// The writer is gone and everything it sent was read.
    Ended,
}

impl RingReader {
    /// The next block or event, waiting at most `wait`; a block borrows the reader until the next call.
    pub fn next(&mut self, wait: Duration) -> Next<'_> {
        if let Some(slot) = self.lent.take() {
            match self.free.try_send(slot) {
                Ok(()) | Err(TrySendError::Disconnected(_)) => {}
                Err(TrySendError::Full(_)) => unreachable!("the free channel holds every slot"),
            }
        }
        if self.ended {
            return Next::Ended;
        }
        let message = match self.full.recv_timeout(wait) {
            Ok(message) => message,
            Err(RecvTimeoutError::Timeout) => return Next::Waiting,
            Err(RecvTimeoutError::Disconnected) => {
                self.ended = true;
                return Next::Ended;
            }
        };
        match message {
            Message::Event(event) => {
                self.count.queued.fetch_sub(1, Ordering::AcqRel);
                Next::Captured(Captured::Event(event))
            }
            Message::Block(slot) => {
                let slot = self.lent.insert(slot);
                Next::Captured(Captured::Block(Block {
                    position: slot.meta.position,
                    frames: slot.meta.frames,
                    host_time: slot.meta.host_time,
                    read_time: slot.meta.read_time,
                    flags: slot.meta.flags,
                    samples: RefVec::new_bytes(&slot.bytes),
                    queued: slot.meta.queued,
                }))
            }
        }
    }
}
