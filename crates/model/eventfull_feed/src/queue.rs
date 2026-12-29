//! A carrier between two parts of one program.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};

use eventfull_feed_api::FrameOwned;
use exact_units::Bytes;

use crate::carrier::{Broken, Carrier};

/// Bytes counted for a frame beside its block or bundle, so that empty ones fill a window too.
const FRAME_BYTES: u64 = 64;

/// Two ends of a queue in memory, for a module inside the app: what one sends the other receives, with at most about
/// `window` bytes on the way in each direction.
///
/// An end that is dropped breaks the queue. What it sent before still arrives.
pub fn queue(window: Bytes<u32>) -> (QueueEnd, QueueEnd) {
    let window = u64::from(window.get());
    let ways = [Arc::new(Mutex::new(Way::default())), Arc::new(Mutex::new(Way::default()))];
    let [there, back] = ways;
    let first = QueueEnd { sends: Arc::clone(&there), receives: Arc::clone(&back), window };
    (first, QueueEnd { sends: back, receives: there, window })
}

/// One end of a [queue].
#[derive(Debug)]
pub struct QueueEnd {
    sends: Arc<Mutex<Way>>,
    receives: Arc<Mutex<Way>>,
    window: u64,
}

/// One direction.
#[derive(Debug, Default)]
struct Way {
    frames: VecDeque<(u64, FrameOwned)>,
    /// The bytes of [frames](Self::frames)
    held: u64,
    /// How many frames were received
    taken: u64,
    /// One of the ends is gone
    is_broken: bool,
    sender: Option<Waker>,
    receiver: Option<Waker>,
}

/// The bytes that `frame` counts for.
fn size(frame: &FrameOwned) -> u64 {
    let bytes = match frame {
        FrameOwned::Block(part) => part.bytes.len(),
        FrameOwned::Define(record) => record.bytes.len(),
        _ => 0,
    };
    FRAME_BYTES.saturating_add(u64::try_from(bytes).unwrap_or(u64::MAX))
}

/// Nothing is left half done under the lock, so a panic elsewhere spoils nothing.
fn lock(way: &Mutex<Way>) -> MutexGuard<'_, Way> {
    way.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Carrier for QueueEnd {
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Broken>> {
        let mut way = lock(&self.sends);
        if way.is_broken {
            return Poll::Ready(Err(Broken::default()));
        }
        way.sender = Some(cx.waker().clone());
        // a frame larger than the window goes alone
        if way.held < self.window || way.frames.is_empty() {
            Poll::Ready(Ok(()))
        } else {
            Poll::Pending
        }
    }

    fn send(&mut self, frame: FrameOwned) -> Result<(), Broken> {
        let receiver = {
            let mut way = lock(&self.sends);
            if way.is_broken {
                return Err(Broken::default());
            }
            let size = size(&frame);
            way.held = way.held.saturating_add(size);
            way.frames.push_back((size, frame));
            way.receiver.clone()
        };
        receiver.iter().for_each(Waker::wake_by_ref);
        Ok(())
    }

    fn poll_receive(&mut self, cx: &mut Context<'_>) -> Poll<Result<FrameOwned, Broken>> {
        let (frame, sender) = {
            let mut way = lock(&self.receives);
            let Some((size, frame)) = way.frames.pop_front() else {
                if way.is_broken {
                    return Poll::Ready(Err(Broken::default()));
                }
                way.receiver = Some(cx.waker().clone());
                return Poll::Pending;
            };
            way.receiver = Some(cx.waker().clone());
            way.held = way.held.saturating_sub(size);
            way.taken = way.taken.saturating_add(1);
            (frame, way.sender.clone())
        };
        sender.iter().for_each(Waker::wake_by_ref);
        Poll::Ready(Ok(frame))
    }

    fn taken(&self) -> u64 {
        lock(&self.sends).taken
    }
}

impl Drop for QueueEnd {
    fn drop(&mut self) {
        for way in [&self.sends, &self.receives] {
            let wakers = {
                let mut way = lock(way);
                way.is_broken = true;
                [way.sender.take(), way.receiver.take()]
            };
            wakers.into_iter().flatten().for_each(Waker::wake);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::task::Wake;

    use eventfull_feed_api::{EndOwned, HowOwned};
    use ww_tape::{ItemNum, TrackNum};

    use super::*;

    #[derive(Default)]
    struct Woken(AtomicU32);

    impl Wake for Woken {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn frame(n: u64) -> FrameOwned {
        FrameOwned::End(EndOwned {
            track: TrackNum::new(1),
            items: ItemNum::new(n),
            how: HowOwned::Finished,
        })
    }

    #[test]
    fn a_full_window_waits_until_a_frame_is_taken() {
        let woken = Arc::new(Woken::default());
        let waker = Waker::from(Arc::clone(&woken));
        let mut cx = Context::from_waker(&waker);
        let (mut ours, mut theirs) = queue(Bytes::new(100));
        for n in 0..2 {
            assert!(ours.poll_ready(&mut cx).is_ready(), "frame {n}");
            ours.send(frame(n)).expect("sent");
        }
        assert!(ours.poll_ready(&mut cx).is_pending());
        assert_eq!((ours.taken(), woken.0.load(Ordering::Relaxed)), (0, 0));
        let mut idle = Context::from_waker(Waker::noop());
        let Poll::Ready(Ok(first)) = theirs.poll_receive(&mut idle) else {
            panic!("a frame is there");
        };
        assert_eq!(first, frame(0));
        assert_eq!((ours.taken(), woken.0.load(Ordering::Relaxed)), (1, 1), "it is woken for the room and the count");
        assert!(ours.poll_ready(&mut cx).is_ready());
    }

    #[test]
    fn an_end_that_goes_leaves_what_it_sent() {
        let mut cx = Context::from_waker(Waker::noop());
        let (mut ours, mut theirs) = queue(Bytes::new(100));
        ours.send(frame(7)).expect("sent");
        drop(ours);
        assert!(matches!(theirs.poll_receive(&mut cx), Poll::Ready(Ok(came)) if came == frame(7)));
        assert!(matches!(theirs.poll_receive(&mut cx), Poll::Ready(Err(_))));
        assert!(matches!(theirs.poll_ready(&mut cx), Poll::Ready(Err(_))));
        assert!(theirs.send(frame(8)).is_err());
    }
}
