//! Time the store's reads spend reading piece files and parsing what they read, summed over the process while a
//! [Counting] lives ([count_read_times]); what a self-performance recorder takes per frame.
//!
//! A read is a read of a piece file ([PieceFile](crate::sources::PieceFile)); bytes already in memory are no read.
//! A parse is a chunk block checked and split into columns, items decoded from it (a chunk's columns or a run of
//! items for an event read), a series summary block decoded or its nodes taken, or samples decoded from a series
//! chunk. The two never overlap: a parse starts on bytes already read. Opening a chain (piece heads, indexes and
//! definitions read as found) counts as reads only.
//!
//! Each of those is also a span, `store.read` or `store.parse`, made in the same place: what a trace shows and what is
//! counted are the same work ([crate::Marks]).
//!
//! Counting off, each of those costs one relaxed load more; on, two clock reads and four atomic adds. Time is
//! read from the [LiveClock] the counting was started with, so a test sets it; a set clock is read under a lock.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use exact_units::Nanos;
use logweaver_marks::{kind, span};

use crate::livelog::LiveClock;
use crate::marks::Marks;

/// Bytes past the end of a file's read before within which its next read goes on: the system reads that far ahead, so
/// such a read is no seek ([ReadTimes::jumps]).
const READ_ON_MAX: u64 = 128 << 10;

/// Counters one kind of work adds to together: each on its own cache line, so reads and parses on two threads
/// don't share one.
#[repr(align(64))]
struct Line {
    /// Nanoseconds: [Line::time] and [Line::add_time] carry the unit.
    time: AtomicU64,
    count: AtomicU64,
    bytes: AtomicU64,
    /// Reads that were a jump ([ReadTimes::jumps]); none for parses
    jumps: AtomicU64,
}

impl Line {
    const fn new() -> Self {
        Self {
            time: AtomicU64::new(0),
            count: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
            jumps: AtomicU64::new(0),
        }
    }

    fn time(&self) -> Nanos<u64> {
        Nanos::new(self.time.load(Ordering::Relaxed))
    }

    fn add_time(&self, t: Nanos<u64>) {
        self.time.fetch_add(t.get(), Ordering::Relaxed);
    }
}

// Process-wide: reads happen in every reader of the process, none of which takes a handle to report to; this module
// owns the counters and only adds to them. The clock is set while the first [Counting] lives.
static COUNTING: AtomicUsize = AtomicUsize::new(0);
// spirit-level: allow(static-interior-mutability) expires=2027-06-30 every reader of the process reads it and none takes a handle; set only while counting starts or stops
static CLOCK: Mutex<Option<LiveClock>> = Mutex::new(None);
/// [CLOCK] is the system's: read without its lock.
static SYSTEM: AtomicBool = AtomicBool::new(false);
static READS: Line = Line::new();
static PARSES: Line = Line::new();

/// The clock in force; a poisoned lock panics.
fn clock() -> MutexGuard<'static, Option<LiveClock>> {
    CLOCK.lock().expect("the read times clock lock is never held across a panic")
}

/// Counting on while it lives; the last one dropped turns counting off. Counts so far stay.
#[derive(Debug)]
#[must_use = "counting stops when it is dropped"]
pub struct Counting(());

impl Drop for Counting {
    fn drop(&mut self) {
        let mut c = clock();
        if COUNTING.fetch_sub(1, Ordering::Relaxed) == 1 {
            *c = None;
        }
    }
}

/// Counting already on with another clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OtherClock;

impl std::fmt::Display for OtherClock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the store's read times are counted on another clock")
    }
}

impl std::error::Error for OtherClock {}

/// Turns counting on for the whole process, with time read from `clock`, until the [Counting] given back and every
/// other one are dropped. Refused while counting is on with another clock.
pub fn count_read_times(clock_in: LiveClock) -> Result<Counting, OtherClock> {
    let mut c = clock();
    match c.as_ref() {
        Some(on) if *on != clock_in => return Err(OtherClock),
        Some(_) => {}
        None => {
            SYSTEM.store(clock_in == LiveClock::System, Ordering::Relaxed);
            *c = Some(clock_in);
        }
    }
    COUNTING.fetch_add(1, Ordering::Relaxed);
    Ok(Counting(()))
}

/// Whether counting is on.
pub fn counts_read_times() -> bool {
    COUNTING.load(Ordering::Relaxed) > 0
}

/// What the store's reads spent so far while counting was on, in the whole process.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReadTimes {
    /// Time in piece file reads.
    pub read_time: Nanos<u64>,
    /// Bytes those reads read.
    pub read_bytes: u64,
    /// Piece file reads.
    pub reads: u64,
    /// Those reads that did not go on within 128 KiB after the end of the file's read before: on a hard disk each
    /// is a seek.
    pub jumps: u64,
    /// Time parsing and decoding what was read.
    pub parse_time: Nanos<u64>,
    /// Parses and decodes.
    pub parses: u64,
}

impl ReadTimes {
    /// The counts now.
    pub fn now() -> Self {
        Self {
            read_time: READS.time(),
            read_bytes: READS.bytes.load(Ordering::Relaxed),
            reads: READS.count.load(Ordering::Relaxed),
            jumps: READS.jumps.load(Ordering::Relaxed),
            parse_time: PARSES.time(),
            parses: PARSES.count.load(Ordering::Relaxed),
        }
    }

    /// What was counted from `earlier` to `self`.
    #[must_use]
    pub fn since(&self, earlier: &Self) -> Self {
        Self {
            read_time: self.read_time.wrapping_sub(earlier.read_time),
            read_bytes: self.read_bytes.wrapping_sub(earlier.read_bytes),
            reads: self.reads.wrapping_sub(earlier.reads),
            jumps: self.jumps.wrapping_sub(earlier.jumps),
            parse_time: self.parse_time.wrapping_sub(earlier.parse_time),
            parses: self.parses.wrapping_sub(earlier.parses),
        }
    }
}

/// The counting clock's time now; none while counting is off.
fn now() -> Option<Duration> {
    if !counts_read_times() {
        return None;
    }
    if SYSTEM.load(Ordering::Relaxed) {
        return Some(LiveClock::System.now());
    }
    clock().as_ref().map(LiveClock::now)
}

/// The reads of a file: whose they are, and where the last one ended, which tells a jump ([ReadTimes::jumps]).
#[derive(Debug)]
pub(crate) struct ReadEnd {
    marks: Marks,
    /// The seq of the piece the file is named after; 0 for a file of another name, whose pieces its reads' places tell
    piece: u64,
    end: AtomicU64,
}

impl ReadEnd {
    /// No read yet of the file at `path`, of a store with `marks`: the first is a jump.
    pub(crate) fn new(path: &Path, marks: Marks) -> Self {
        let named = path.file_name().and_then(|n| n.to_str()).and_then(ww_tape_fs::chain::parse_piece_name);
        Self {
            marks,
            piece: named.map_or(0, |(seq, _)| seq),
            end: AtomicU64::new(u64::MAX),
        }
    }

    /// `read`, a read of the file's `bytes` bytes from `offset` on, marked and counted.
    #[inline]
    pub(crate) fn read<R>(&self, offset: u64, bytes: usize, read: impl FnOnce() -> R) -> R {
        if !self.marks.is_on() {
            let _hushed = self.marks.hush();
            return self.timed(offset, bytes, read);
        }
        let piece = self.piece;
        // bound where it is made: a span holds its arguments, and each move of one costs more than the mark
        let _span = span!(Level::Debug, "store.read", piece: u64, offset: u64, bytes: u64);
        self.timed(offset, bytes, read)
    }

    /// [Self::read] without its mark.
    #[inline]
    fn timed<R>(&self, offset: u64, bytes: usize, read: impl FnOnce() -> R) -> R {
        let started = now();
        let got = read();
        let before = self.end.swap(offset.saturating_add(bytes as u64), Ordering::Relaxed);
        if let Some(t) = elapsed(started) {
            let jumped = offset.checked_sub(before).is_none_or(|gap| gap > READ_ON_MAX);
            READS.add_time(t);
            READS.jumps.fetch_add(u64::from(jumped), Ordering::Relaxed);
            READS.bytes.fetch_add(bytes as u64, Ordering::Relaxed);
            READS.count.fetch_add(1, Ordering::Relaxed);
        }
        got
    }
}

/// Does `work`, a parse of what a store with `marks` read, which gives its result and how many items, samples or summary
/// nodes it parsed: a span while the store marks it, and a count while counting is on.
#[inline]
pub(crate) fn parse<R>(marks: Marks, work: impl FnOnce() -> (R, u64)) -> R {
    if !marks.is_on() {
        return parse_timed(work).0;
    }
    // bound where it is made, as the span of a read
    let mut span = span!(Level::Debug, "store.parse", items: u64 = _);
    let (parsed, items) = parse_timed(work);
    span.field::<kind::U64, _>("items", &items);
    parsed
}

/// [parse] without its mark.
#[inline]
fn parse_timed<R>(work: impl FnOnce() -> (R, u64)) -> (R, u64) {
    let started = now();
    let done = work();
    if let Some(t) = elapsed(started) {
        PARSES.add_time(t);
        PARSES.count.fetch_add(1, Ordering::Relaxed);
    }
    done
}

/// From `started` to now; none for a start taken while off, or when counting stopped since.
#[inline]
fn elapsed(started: Option<Duration>) -> Option<Nanos<u64>> {
    let (from, to) = (started?, now()?);
    Some(Nanos::new(u64::try_from(to.saturating_sub(from).as_nanos()).unwrap_or(u64::MAX)))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use exact_units::Nanos;

    use std::path::Path;

    use super::{LiveClock, Marks, ReadEnd, ReadTimes, count_read_times, counts_read_times, parse};

    /// A read and a parse on a set clock each count their own time, bytes and number, never the other's.
    #[test]
    fn reads_and_parses_count_apart() {
        let ns = Arc::new(AtomicU64::new(1000));
        let on = count_read_times(LiveClock::Manual(Arc::clone(&ns))).expect("counting");
        let before = ReadTimes::now();
        ReadEnd::new(Path::new("run.evf"), Marks::Off).read(0, 512, || ns.fetch_add(70, Ordering::Release));
        parse(Marks::Off, || (ns.fetch_add(5, Ordering::Release), 1));
        let d = ReadTimes::now().since(&before);
        assert_eq!(
            d,
            ReadTimes {
                read_time: Nanos::new(70),
                read_bytes: 512,
                reads: 1,
                jumps: 1,
                parse_time: Nanos::new(5),
                parses: 1
            }
        );
        drop(on);
    }

    /// Counting lasts while any [super::Counting] lives, refuses another clock, and counts nothing once off.
    #[test]
    fn counting_lives_with_its_guards() {
        let ns = Arc::new(AtomicU64::new(0));
        let a = count_read_times(LiveClock::Manual(Arc::clone(&ns))).expect("first");
        let b = count_read_times(LiveClock::Manual(Arc::clone(&ns))).expect("the same clock again");
        assert!(count_read_times(LiveClock::Manual(Arc::default())).is_err(), "another clock is refused");
        drop(a);
        assert!(counts_read_times(), "on while one guard lives");
        drop(b);
        assert!(!counts_read_times(), "off with the last");
        let before = ReadTimes::now();
        parse(Marks::Off, || (ns.fetch_add(9, Ordering::Release), 1));
        assert_eq!(ReadTimes::now(), before, "nothing counted while off");
        drop(count_read_times(LiveClock::Manual(Arc::default())).expect("another clock once off"));
    }
}
