//! The host clock and what the recorder reads of the host, as a port ([Host]): [SystemHost] reads the system,
//! [ManualHost] gives what a test sets.
//!
//! The host clock is the 1 GHz clock the gallery's rulers and sample runs use. A tick is a nanosecond of
//! `CLOCK_MONOTONIC`, the clock `std::time::Instant` reads on Linux: tick 0 is the host's boot, time in suspend left
//! out. Every run of the process stamped with [SystemHost::now] (the app's own live tracks and the self-performance
//! run) lands on one axis: one tick is the same moment in each. Off Unix, ticks count from the first reading of the
//! process instead.

use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use eventfull_store::{Counting, LiveClock, OtherClock, ReadTimes, count_read_times};
use eventfull_time::{Clock, ClockError, ClockKey, ClockOrigin, Rate, Tick, Ticks};
use exact_units::Magnitude;

use crate::memory::Resident;

/// The host clock's key: the one `eventfull_samples::ns_clock` gives the sample runs.
pub const HOST: ClockKey = ClockKey(0x4057);

/// The host clock: 1 GHz from boot, one tick its resolution.
pub fn clock() -> Result<Clock, ClockError> {
    Clock::with_tick_resolution(HOST, ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "host".into())
}

/// What the recorder reads of the host: the time, the resident set, the store's read times.
pub trait Host: Send + Sync + std::fmt::Debug {
    /// The host clock's tick now.
    fn now(&self) -> Tick;
    /// Bytes resident now; none where the host does not tell.
    fn resident_bytes(&self) -> Option<u64>;
    /// The store's read and parse times so far.
    fn read_times(&self) -> ReadTimes;
    /// Starts counting the store's read times while the recorder lives, when [Self::read_times] reads the store's
    /// counters; none when it does not.
    fn count_read_times(&self) -> Result<Option<Counting>, OtherClock>;
}

/// The system: `CLOCK_MONOTONIC`, `/proc/self/statm`, the store's process-wide counters.
#[derive(Debug)]
pub struct SystemHost {
    resident: Resident,
}

impl SystemHost {
    /// The system, its resident set read through a file kept open.
    pub fn new() -> Self {
        Self { resident: Resident::new() }
    }
}

impl Default for SystemHost {
    fn default() -> Self {
        Self::new()
    }
}

impl Host for SystemHost {
    #[cfg(unix)]
    fn now(&self) -> Tick {
        let t = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
        Tick(t.tv_sec.saturating_mul(1_000_000_000).saturating_add(t.tv_nsec))
    }

    #[cfg(not(unix))]
    fn now(&self) -> Tick {
        use std::sync::OnceLock;
        use std::time::Instant;
        // The process's first reading: the origin of its ticks off Unix, set once and only read after.
        static START: OnceLock<Instant> = OnceLock::new();
        let start = *START.get_or_init(Instant::now);
        Tick(i64::try_from(start.elapsed().as_nanos()).unwrap_or(i64::MAX))
    }

    fn resident_bytes(&self) -> Option<u64> {
        self.resident.bytes()
    }

    fn read_times(&self) -> ReadTimes {
        ReadTimes::now()
    }

    fn count_read_times(&self) -> Result<Option<Counting>, OtherClock> {
        count_read_times(LiveClock::System).map(Some)
    }
}

/// A host a test sets: the time moves only when set, or by a step at each reading.
#[derive(Debug, Default)]
pub struct ManualHost {
    now: AtomicI64,
    step: AtomicI64,
    /// [u64::MAX]: not told.
    resident: AtomicU64,
    reads: Mutex<ReadTimes>,
}

impl ManualHost {
    /// The read times told so far; a poisoned lock panics.
    fn reads(&self) -> MutexGuard<'_, ReadTimes> {
        self.reads.lock().expect("the read times lock is never held across a panic")
    }

    /// At tick `at`, still, resident set not told, no read times.
    pub fn new(at: Tick) -> Self {
        Self {
            now: AtomicI64::new(at.0),
            step: AtomicI64::new(0),
            resident: AtomicU64::new(u64::MAX),
            reads: Mutex::default(),
        }
    }

    /// Sets the time.
    pub fn set(&self, at: Tick) {
        self.now.store(at.0, Ordering::Relaxed);
    }

    /// Moves the time on by `d`.
    pub fn advance(&self, d: Ticks) {
        self.now.fetch_add(d.0, Ordering::Relaxed);
    }

    /// Each reading of the time moves it on by `d` after it.
    pub fn step(&self, d: Ticks) {
        self.step.store(d.0, Ordering::Relaxed);
    }

    /// Sets the resident set; none: not told.
    pub fn set_resident(&self, bytes: Option<u64>) {
        self.resident.store(bytes.unwrap_or(u64::MAX), Ordering::Relaxed);
    }

    /// Adds `more` to the read times.
    ///
    /// # Panics
    ///
    /// When a thread panicked while holding the read times.
    pub fn add_read_times(&self, more: ReadTimes) {
        let mut r = self.reads();
        r.read_time += more.read_time;
        r.read_bytes += more.read_bytes;
        r.reads += more.reads;
        r.jumps += more.jumps;
        r.parse_time += more.parse_time;
        r.parses += more.parses;
    }
}

impl Host for ManualHost {
    fn now(&self) -> Tick {
        Tick(self.now.fetch_add(self.step.load(Ordering::Relaxed), Ordering::Relaxed))
    }

    fn resident_bytes(&self) -> Option<u64> {
        let b = self.resident.load(Ordering::Relaxed);
        (b != u64::MAX).then_some(b)
    }

    fn read_times(&self) -> ReadTimes {
        *self.reads()
    }

    fn count_read_times(&self) -> Result<Option<Counting>, OtherClock> {
        Ok(None)
    }
}
