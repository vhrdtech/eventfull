//! A carrier in memory for tests: it delays, cuts and breaks by a seed, on a clock the test moves.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use eventfull_feed_api::{BlockPartOwned, FrameOwned};
use exact_units::Fixed;
use shrink_wrap::traits::{DeserializeShrinkWrapOwned as _, SerializeShrinkWrapOwned as _};

use crate::carrier::{Broken, Carrier};

/// How a [MemoryLink] behaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkOptions {
    /// Frames on the way in one direction, at most.
    pub frames_max: usize,
    /// How long a frame takes, at most. Frames never overtake each other.
    pub delay_max: Duration,
    /// Of 1000 frames of a block, how many arrive as two.
    pub cut_permille: u32,
    /// Of 1000 frames sent, at how many the link breaks. What is on the way is lost.
    pub break_permille: u32,
}

impl Default for LinkOptions {
    fn default() -> Self {
        Self {
            frames_max: 64,
            delay_max: Duration::from_millis(5),
            cut_permille: 100,
            break_permille: 10,
        }
    }
}

/// A link in memory between two [MemoryEnd]s. The same seed and the same calls give the same link.
///
/// Every frame goes over its wire form, as it would between two programs.
#[derive(Debug, Clone)]
pub struct MemoryLink {
    shared: Arc<Mutex<Shared>>,
}

/// One end of a [MemoryLink].
#[derive(Debug)]
pub struct MemoryEnd {
    shared: Arc<Mutex<Shared>>,
    /// 0 or 1
    side: usize,
    /// The connection it belongs to: a later one makes it broken
    connection: u64,
    /// The frames sent here that the other end took. It outlives the connection
    taken: Arc<AtomicU64>,
}

#[derive(Debug)]
struct Shared {
    options: LinkOptions,
    random: u64,
    now: Duration,
    connection: u64,
    broken: bool,
    /// By the side that sends
    ways: [Way; 2],
    /// By the side that waits
    tasks: [Tasks; 2],
}

/// The tasks of one end: each call keeps the waker it was given last.
#[derive(Debug, Default)]
struct Tasks {
    /// Of [Carrier::poll_ready]
    ready: Option<Waker>,
    /// Of [Carrier::poll_receive]
    receive: Option<Waker>,
}

/// One direction.
#[derive(Debug, Default)]
struct Way {
    /// When each piece arrives, its bytes, and whether a frame ends with it
    on_the_way: VecDeque<(Duration, Vec<u8>, bool)>,
    frames: usize,
    last_arrival: Duration,
    /// Shared with the end that sends
    taken: Arc<AtomicU64>,
}

impl MemoryLink {
    /// A link that behaves by `seed`, not connected yet, at time 0.
    pub fn new(seed: u64, options: LinkOptions) -> Self {
        let shared = Shared {
            options,
            random: seed,
            now: Duration::ZERO,
            connection: 0,
            broken: true,
            ways: Default::default(),
            tasks: Default::default(),
        };
        Self { shared: Arc::new(Mutex::new(shared)) }
    }

    /// Connects anew: two ends, nothing on the way. Earlier ends are broken.
    pub fn connect(&self) -> (MemoryEnd, MemoryEnd) {
        let mut s = lock(&self.shared);
        s.break_now();
        s.connection += 1;
        s.broken = false;
        let [first, second] = s.ways.each_ref().map(|way| Arc::clone(&way.taken));
        let connection = s.connection;
        let end = |side, taken| MemoryEnd { shared: Arc::clone(&self.shared), side, connection, taken };
        (end(0, first), end(1, second))
    }

    /// Breaks the link: what is on the way is lost.
    pub fn break_now(&self) {
        lock(&self.shared).break_now();
    }

    /// The time.
    pub fn now(&self) -> Duration {
        lock(&self.shared).now
    }

    /// When the next frame arrives, if one is on the way and not there yet.
    pub fn next_arrival(&self) -> Option<Duration> {
        let s = lock(&self.shared);
        s.ways.iter().filter_map(|w| w.on_the_way.front()).map(|p| p.0).filter(|at| *at > s.now).min()
    }

    /// Moves the time to `now`, never back, and wakes each end at which a frame arrives by that.
    pub fn advance_to(&self, now: Duration) {
        let mut s = lock(&self.shared);
        let before = s.now;
        s.now = before.max(now);
        for side in 0..2 {
            let arrives = |way: &Way| way.on_the_way.iter().any(|piece| before < piece.0 && piece.0 <= now);
            if s.ways.get(side).is_some_and(arrives) {
                s.wake_receive(1 - side);
            }
        }
    }
}

impl Shared {
    /// The next number of the seed's sequence (splitmix64).
    fn next(&mut self) -> u64 {
        self.random = self.random.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.random;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn chance(&mut self, permille: u32) -> bool {
        self.next() % 1000 < u64::from(permille)
    }

    fn break_now(&mut self) {
        self.broken = true;
        self.ways = Default::default();
        for tasks in &mut self.tasks {
            tasks.ready.take().into_iter().chain(tasks.receive.take()).for_each(Waker::wake);
        }
    }

    /// The tasks of `side`.
    fn tasks_of(&mut self, side: usize) -> &mut Tasks {
        self.tasks.get_mut(side).expect("side 0 or 1")
    }

    /// A frame arrived at `side`.
    fn wake_receive(&mut self, side: usize) {
        if let Some(task) = &self.tasks_of(side).receive {
            task.wake_by_ref();
        }
    }

    /// The pieces `frame` arrives as: one, or two parts of a block.
    fn pieces(&mut self, frame: FrameOwned) -> Vec<FrameOwned> {
        match frame {
            FrameOwned::Block(part) if part.bytes.len() > 1 && self.chance(self.options.cut_permille) => {
                let most = u64::try_from(part.bytes.len() - 1).expect("a length fits");
                let mid = 1 + usize::try_from(self.next() % most).expect("below a length");
                let (first, second) = part.bytes.split_at(mid);
                let at = part.at.get() + u32::try_from(mid).expect("within a block");
                let second = BlockPartOwned { at: Fixed::new(at), bytes: second.to_vec(), ..part };
                let first = BlockPartOwned { bytes: first.to_vec(), ..part };
                vec![FrameOwned::Block(first), FrameOwned::Block(second)]
            }
            whole => vec![whole],
        }
    }
}

impl MemoryEnd {
    /// What both ends share, while this end's connection lives.
    fn alive(&self) -> Result<MutexGuard<'_, Shared>, Broken> {
        let s = lock(&self.shared);
        if s.broken || s.connection != self.connection {
            Err(Broken::default())
        } else {
            Ok(s)
        }
    }
}

impl Carrier for MemoryEnd {
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Broken>> {
        let side = self.side;
        let mut s = self.alive()?;
        let full = s.ways.get(side).is_some_and(|w| w.frames >= s.options.frames_max);
        s.tasks_of(side).ready = Some(cx.waker().clone());
        if full { Poll::Pending } else { Poll::Ready(Ok(())) }
    }

    fn send(&mut self, frame: FrameOwned) -> Result<(), Broken> {
        let side = self.side;
        let mut s = self.alive()?;
        let break_permille = s.options.break_permille;
        if s.chance(break_permille) {
            s.break_now();
            return Err(Broken::default());
        }
        let delay_max = u64::try_from(s.options.delay_max.as_nanos()).unwrap_or(u64::MAX);
        let delay = Duration::from_nanos(s.next() % delay_max.saturating_add(1).max(1));
        let arrival = s.now + delay;
        let pieces = s.pieces(frame);
        let last = pieces.len() - 1;
        let way = s.ways.get_mut(side).expect("side 0 or 1");
        way.last_arrival = way.last_arrival.max(arrival);
        way.frames += 1;
        for (i, piece) in pieces.iter().enumerate() {
            let bytes = piece.to_ww_bytes_owned().expect("a frame encodes");
            way.on_the_way.push_back((way.last_arrival, bytes, i == last));
        }
        let arrival = way.last_arrival;
        if arrival <= s.now {
            s.wake_receive(1 - side);
        }
        Ok(())
    }

    fn poll_receive(&mut self, cx: &mut Context<'_>) -> Poll<Result<FrameOwned, Broken>> {
        let side = self.side;
        let mut s = self.alive()?;
        let now = s.now;
        s.tasks_of(side).receive = Some(cx.waker().clone());
        let way = s.ways.get_mut(1 - side).expect("side 0 or 1");
        let Some((_, bytes, whole)) = way.on_the_way.pop_front_if(|p| p.0 <= now) else {
            return Poll::Pending;
        };
        if whole {
            way.frames -= 1;
            way.taken.fetch_add(1, Ordering::Relaxed);
            // there is room, and the count grew
            if let Some(task) = &s.tasks_of(1 - side).ready {
                task.wake_by_ref();
            }
        }
        Poll::Ready(Ok(FrameOwned::from_ww_bytes_owned(&bytes).expect("a frame that was encoded decodes")))
    }

    fn taken(&self) -> u64 {
        self.taken.load(Ordering::Relaxed)
    }
}

/// A test that panicked while it held the lock has failed already.
fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}
