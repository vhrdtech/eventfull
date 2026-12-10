//! Marks of an app's own operations, kept per thread until a collector drains them: the prototype of the self-trace
//! marks, built to measure what a mark costs.
//!
//! An operation is marked once in code: `let mut s = span(&STORE_READ); ...; s.arg(0, bytes);`. The span's start is
//! read when it is made and its end when it is dropped; the record goes into the calling thread's buffer. A
//! collector ([Collector::drain]) swaps each thread's buffer for an empty one and hands the records on, with the thread's
//! number and name. Spans nest per thread: a record names its depth, so the spans of one thread at one depth never
//! overlap.
//!
//! Off ([set_on] false, the default), a mark costs one relaxed load and records nothing. On, a span costs two clock
//! readings and an uncontended lock of its thread's buffer; nothing allocates once the thread's buffer is made. A
//! buffer full until the next drain drops the record and counts it ([Counts::dropped]).
//!
//! Times are nanoseconds from the first time tracing was turned on or the clock was read ([now_ns]): the trace's
//! clock starts at 0 when the app starts tracing, close to when the app starts.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Instant;

#[cfg(feature = "tracing")]
pub mod subscriber;

/// Numbers a span carries besides its times.
pub const ARGS_MAX: usize = 4;
/// Kinds registered at most; a mark of a kind past it records as kind 0.
pub const KINDS_MAX: usize = 4096;
/// Records a thread's buffer holds between two drains.
pub const THREAD_RECORDS_MAX: usize = 8192;
/// Deepest nesting recorded; deeper spans record at this depth.
pub const DEPTH_MAX: u8 = 63;

static ON: AtomicBool = AtomicBool::new(false);
static DROPPED: AtomicU64 = AtomicU64::new(0);
static NEXT_THREAD: AtomicU32 = AtomicU32::new(1);
// spirit-level: allow(static-interior-mutability) expires=2027-06-30 prototype: every marking thread registers here once, the collector reads it
static THREADS: Mutex<Vec<Arc<ThreadBuf>>> = Mutex::new(Vec::new());
// spirit-level: allow(static-interior-mutability) expires=2027-06-30 prototype: kinds register on their first mark, readers name them by number
static KINDS: Mutex<Vec<&'static Kind>> = Mutex::new(Vec::new());

/// Whether marks record.
#[inline]
pub fn is_on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Turns recording on or off for the whole process; the clock starts at the first call if it has not.
pub fn set_on(on: bool) {
    epoch();
    ON.store(on, Ordering::Relaxed);
}

fn epoch() -> Instant {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

/// Nanoseconds on the trace's clock.
#[inline]
pub fn now_ns() -> i64 {
    i64::try_from(epoch().elapsed().as_nanos()).unwrap_or(i64::MAX)
}

/// What a span is: its name and the names of its numbers, declared once as a `static`.
#[derive(Debug)]
pub struct Kind {
    /// Dotted name, area first: `store.read`.
    pub name: &'static str,
    /// The names of the span's numbers, at most [ARGS_MAX].
    pub fields: &'static [&'static str],
    id: AtomicU16,
}

impl Kind {
    /// A kind named `name` whose spans carry `fields`.
    pub const fn new(name: &'static str, fields: &'static [&'static str]) -> Self {
        Self { name, fields, id: AtomicU16::new(0) }
    }

    /// Its number, registered at the first call; 0 past [KINDS_MAX].
    #[inline]
    pub fn id(&'static self) -> u16 {
        match self.id.load(Ordering::Relaxed) {
            0 => register(self),
            id => id,
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().expect("no thread panics while it holds a trace lock")
}

fn register(kind: &'static Kind) -> u16 {
    let mut kinds = lock(&KINDS);
    let id = kind.id.load(Ordering::Relaxed);
    if id != 0 {
        return id;
    }
    if kinds.len() >= KINDS_MAX {
        return 0;
    }
    kinds.push(kind);
    let id = u16::try_from(kinds.len()).expect("KINDS_MAX fits u16");
    kind.id.store(id, Ordering::Relaxed);
    id
}

/// The kind numbered `id`.
pub fn kind(id: u16) -> Option<&'static Kind> {
    lock(&KINDS).get(usize::from(id).checked_sub(1)?).copied()
}

/// One span or instant of one thread.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Record {
    /// Its start and end on the trace's clock; equal for an instant.
    pub start_ns: i64,
    /// See [Self::start_ns].
    pub end_ns: i64,
    /// Its numbers, in its kind's field order.
    pub args: [u64; ARGS_MAX],
    /// Its kind's number.
    pub kind: u16,
    /// Spans of its thread it is inside.
    pub depth: u8,
}

struct ThreadBuf {
    number: u32,
    name: String,
    records: Mutex<Vec<Record>>,
}

fn new_thread() -> Arc<ThreadBuf> {
    let number = NEXT_THREAD.fetch_add(1, Ordering::Relaxed);
    let name = std::thread::current().name().map_or_else(|| format!("thread {number}"), str::to_owned);
    let buf = Arc::new(ThreadBuf {
        number,
        name,
        records: Mutex::new(Vec::with_capacity(THREAD_RECORDS_MAX)),
    });
    lock(&THREADS).push(Arc::clone(&buf));
    buf
}

thread_local! {
    static BUF: Arc<ThreadBuf> = new_thread();
    static DEPTH: Cell<u8> = const { Cell::new(0) };
}

/// The calling thread's number in the trace, registering it.
pub fn thread_number() -> u32 {
    BUF.with(|b| b.number)
}

#[inline]
fn push(r: Record) {
    BUF.with(|b| {
        let mut v = lock(&b.records);
        if v.len() < THREAD_RECORDS_MAX {
            v.push(r);
        } else {
            DROPPED.fetch_add(1, Ordering::Relaxed);
        }
    });
}

fn depth_in() -> u8 {
    DEPTH.with(|d| {
        let now = d.get();
        d.set(now.saturating_add(1));
        now.min(DEPTH_MAX)
    })
}

fn depth_now() -> u8 {
    DEPTH.with(Cell::get).min(DEPTH_MAX)
}

fn depth_out() {
    DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
}

/// A span being timed; recorded when dropped. Made while off, it records nothing.
#[must_use = "a span ends when it is dropped"]
#[derive(Debug)]
pub struct Span {
    kind: &'static Kind,
    start_ns: i64,
    args: [u64; ARGS_MAX],
    depth: u8,
}

/// A span's start while recording is off.
const OFF: i64 = i64::MIN;

/// Starts a span of `kind` on the calling thread.
#[inline]
pub fn span(kind: &'static Kind) -> Span {
    if !is_on() {
        return Span { kind, start_ns: OFF, args: [0; ARGS_MAX], depth: 0 };
    }
    let depth = depth_in();
    Span { kind, start_ns: now_ns(), args: [0; ARGS_MAX], depth }
}

impl Span {
    /// Sets number `i` of the span; nothing past [ARGS_MAX].
    #[inline]
    pub fn arg(&mut self, i: usize, value: u64) {
        if let Some(a) = self.args.get_mut(i) {
            *a = value;
        }
    }

    /// Whether it records.
    pub fn is_on(&self) -> bool {
        self.start_ns != OFF
    }
}

impl Drop for Span {
    #[inline]
    fn drop(&mut self) {
        if self.start_ns == OFF {
            return;
        }
        let end_ns = now_ns();
        depth_out();
        push(Record {
            start_ns: self.start_ns,
            end_ns,
            args: self.args,
            kind: self.kind.id(),
            depth: self.depth,
        });
    }
}

/// A leaf span whose kind is known only at its end ([Started::end]): it nests nothing and records at the current
/// depth.
#[derive(Debug, Clone, Copy)]
pub struct Started(i64);

/// Starts a leaf span; its start is read only while recording is on.
#[inline]
pub fn start() -> Started {
    Started(if is_on() { now_ns() } else { OFF })
}

impl Started {
    /// Records the span from its start to now as `kind` with `args`; nothing when it started off.
    #[inline]
    pub fn end(self, kind: &'static Kind, args: [u64; ARGS_MAX]) {
        if self.0 == OFF {
            return;
        }
        let depth = depth_now();
        push(Record { start_ns: self.0, end_ns: now_ns(), args, kind: kind.id(), depth });
    }
}

/// Records an instant of `kind` with `args` now; nothing while off.
#[inline]
pub fn instant(kind: &'static Kind, args: [u64; ARGS_MAX]) {
    if !is_on() {
        return;
    }
    let t = now_ns();
    let depth = depth_now();
    push(Record { start_ns: t, end_ns: t, args, kind: kind.id(), depth });
}

/// What was lost so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    /// Records dropped because their thread's buffer was full.
    pub dropped: u64,
}

/// What was lost so far.
pub fn counts() -> Counts {
    Counts { dropped: DROPPED.load(Ordering::Relaxed) }
}

/// A thread as the trace names it.
#[derive(Debug, Clone, Copy)]
pub struct ThreadInfo<'a> {
    /// Its number, from 1 in the order threads first marked.
    pub number: u32,
    /// Its name, or `thread N`.
    pub name: &'a str,
}

/// Drains every thread's buffer: kept between drains so that a drain allocates nothing once warm.
pub struct Collector {
    threads: Vec<Arc<ThreadBuf>>,
    spare: Vec<Record>,
}

impl Default for Collector {
    fn default() -> Self {
        Self {
            threads: Vec::new(),
            spare: Vec::with_capacity(THREAD_RECORDS_MAX),
        }
    }
}

impl std::fmt::Debug for Collector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Collector").field("threads", &self.threads.len()).finish_non_exhaustive()
    }
}

impl Collector {
    /// Hands each thread's records since the last drain to `each`, oldest first per thread; gives the records
    /// handed on. Threads that ended and hold nothing are let go.
    pub fn drain(&mut self, mut each: impl FnMut(ThreadInfo<'_>, &[Record])) -> usize {
        self.threads.clear();
        {
            let mut all = lock(&THREADS);
            // a live thread's buffer is held by the list and by the thread
            all.retain(|t| Arc::strong_count(t) > 1 || !lock(&t.records).is_empty());
            self.threads.extend(all.iter().cloned());
        }
        let mut n = 0;
        for t in &self.threads {
            std::mem::swap(&mut *lock(&t.records), &mut self.spare);
            if !self.spare.is_empty() {
                n += self.spare.len();
                each(ThreadInfo { number: t.number, name: &t.name }, &self.spare);
                self.spare.clear();
            }
        }
        n
    }
}
