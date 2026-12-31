//! A bounded queue of frames from a backend's capture thread to the stream's reader.
//!
//! The capture thread never waits on the reader: a frame that finds no room is dropped and counted, and the reader gets
//! an [EventOwned::Dropped] in its place, so a drop is never silent. The bytes of delivered frames are used again.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use exact_units::units::{Frame, Item};
use exact_units::{Bytes, Count, Index};

use crate::follow::Sink;
use crate::recorded::FrameMark;
use crate::stream::{Captured, EventOwned};

/// Most bytes of frames waiting between a camera and its reader.
pub const RING_MAX: Bytes<u64> = Bytes::new(64 << 20);

/// Most events waiting besides the frames.
pub const RING_EVENTS_MAX: Count<Item, u32> = Count::new(256);

/// Buffers of delivered frames kept to be filled again.
const SPARE_MAX: usize = 4;

/// Why a lock of the queue cannot fail but after a panic.
const POISONED: &str = "the other end of the ring panicked";

enum Waiting {
    Frame(FrameMark, Vec<u8>),
    Event(EventOwned),
}

#[derive(Default)]
struct Queue {
    waiting: VecDeque<Waiting>,
    bytes: u64,
    events: u32,
    dropped: Option<(Index<Frame, u64>, u64)>,
    lost: u64,
    spare: Vec<Vec<u8>>,
    closed: bool,
}

struct Shared {
    queue: Mutex<Queue>,
    came: Condvar,
}

impl Shared {
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().expect(POISONED)
    }
}

/// The capture thread's end: a [Sink]. Dropping it ends the stream for the reader once the queue is empty.
pub struct RingWriter {
    shared: Arc<Shared>,
    max: Bytes<u64>,
}

/// The reader's end.
pub struct RingReader {
    shared: Arc<Shared>,
    lent: Vec<u8>,
}

/// What [RingReader::next] found.
#[derive(Debug, PartialEq, Eq)]
pub enum Next<'a> {
    /// A frame or an event.
    Captured(Captured<'a>),
    /// Nothing came in time.
    Empty,
    /// The writer is gone and nothing waits.
    Closed,
}

/// Makes a ring for `max` bytes of frames.
pub fn ring(max: Bytes<u64>) -> (RingWriter, RingReader) {
    let shared = Arc::new(Shared { queue: Mutex::default(), came: Condvar::new() });
    (RingWriter { shared: Arc::clone(&shared), max }, RingReader { shared, lent: Vec::new() })
}

impl Queue {
    /// Queues the event for the frames dropped so far.
    fn tell_dropped(&mut self) {
        if let Some((at, frames)) = self.dropped.take() {
            self.waiting.push_back(Waiting::Event(EventOwned::Dropped { at, frames: Count::new(frames) }));
        }
        if self.lost > 0 {
            self.waiting.push_back(Waiting::Event(EventOwned::EventsLost { count: Count::new(self.lost) }));
            self.lost = 0;
        }
    }
}

impl Sink for RingWriter {
    fn frame(&mut self, mark: FrameMark, bytes: &[u8]) {
        let len = bytes.len() as u64;
        let mut queue = self.shared.queue();
        if queue.bytes.saturating_add(len) > self.max.get() {
            queue.dropped.get_or_insert((mark.number, 0)).1 += 1;
            return;
        }
        queue.tell_dropped();
        let mut kept = queue.spare.pop().unwrap_or_default();
        kept.clear();
        kept.extend_from_slice(bytes);
        queue.bytes += len;
        queue.waiting.push_back(Waiting::Frame(mark, kept));
        drop(queue);
        self.shared.came.notify_one();
    }

    fn event(&mut self, event: EventOwned) {
        let mut queue = self.shared.queue();
        // the last event always finds room
        if queue.events >= RING_EVENTS_MAX.get() && !matches!(event, EventOwned::Stopped { .. }) {
            queue.lost += 1;
            return;
        }
        queue.tell_dropped();
        queue.events += 1;
        queue.waiting.push_back(Waiting::Event(event));
        drop(queue);
        self.shared.came.notify_one();
    }
}

impl Drop for RingWriter {
    fn drop(&mut self) {
        let mut queue = self.shared.queue();
        queue.tell_dropped();
        queue.closed = true;
        drop(queue);
        self.shared.came.notify_one();
    }
}

impl RingReader {
    /// The next frame or event, waiting at most `wait`. A frame borrows the reader until the next call.
    ///
    /// # Panics
    ///
    /// When the capture thread panicked with the ring in hand.
    pub fn next(&mut self, wait: Duration) -> Next<'_> {
        let until = Instant::now().checked_add(wait);
        let mut queue = self.shared.queue();
        let found = loop {
            if let Some(found) = queue.waiting.pop_front() {
                break found;
            }
            if queue.closed {
                return Next::Closed;
            }
            // a wait past the clock's end is as good as an hour, then asked again
            let left = until.map_or(Duration::from_secs(3600), |until| until.saturating_duration_since(Instant::now()));
            if left.is_zero() {
                return Next::Empty;
            }
            queue = self.shared.came.wait_timeout(queue, left).expect(POISONED).0;
        };
        match found {
            Waiting::Event(event) => {
                // an event of the ring's own is not counted among the sender's
                if !matches!(event, EventOwned::Dropped { .. } | EventOwned::EventsLost { .. }) {
                    queue.events = queue.events.saturating_sub(1);
                }
                Next::Captured(Captured::Event(event))
            }
            Waiting::Frame(mark, bytes) => {
                queue.bytes = queue.bytes.saturating_sub(bytes.len() as u64);
                let before = std::mem::replace(&mut self.lent, bytes);
                if queue.spare.len() < SPARE_MAX && before.capacity() > 0 {
                    queue.spare.push(before);
                }
                drop(queue);
                Next::Captured(Captured::Frame { mark, bytes: &self.lent })
            }
        }
    }
}
