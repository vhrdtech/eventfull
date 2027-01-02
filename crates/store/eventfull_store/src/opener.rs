//! Runs opened beside the thread that draws: [RunOpener].
//!
//! Opening a run reads its index, its definitions and where its tracks end. A project has hundreds of runs, and one on
//! another PC gives its blocks one round trip after the other. What draws holds a [RunOpener] and makes its reads inside
//! [RunOpener::read]. There a run that is not open yet is opened by a thread of the store, and the read gives
//! [StoreError::Opening] at once. The store raises its subscriptions when another look pays, and the same read
//! then finds the run open.
//!
//! A small project opens on the thread that asks, so that its first frame is whole. What may be opened there is counted
//! in work ([WORK_MAX]) and not in time: the same project is drawn the same way on every PC.
//!
//! An opener keeps every run it asked for with the [Stamp] its files had. A run is opened again only once its files
//! changed, never because bytes came or a frame was drawn. The threads hold the store only while they open a run, and
//! end when nothing is asked for.

use std::any::Any;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Deref;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::thread::JoinHandle;

use eventfull_core::RunId;
use eventfull_time::{ClockKey, Tick};

use crate::error::{Refused, StoreError};
use crate::files::{Missed, ReadWait};
use crate::hidden::Hidden;
use crate::marks::Marks;
use crate::parts::{Need, RunIndex, Stamp};
use crate::read::{OpenStreams, RunReader};
use crate::store::{Inner, Store};
use crate::sync::Mutex;

/// The work an opener does on the thread that asks before it leaves the runs to the store's threads, in the units of
/// [work_of]: 64 runs of a small project, 7 of one with a thousand.
const WORK_MAX: u64 = 8192;

/// Runs nobody holds that the pool names at most, beside as many as somebody holds.
const KNOWN_SLACK: usize = 64;

/// The work of opening one run of a project with few.
const WORK_PER_RUN: u64 = 64;

/// Threads that open runs of files on this PC: the work is decoding, and more would take the cores of what draws.
const THREADS_HERE_MAX: usize = 1;

/// Threads that open runs of files on another PC, where each waits for its blocks most of the time.
const THREADS_AWAY_MAX: usize = 8;

/// The work of opening a run of a project with `runs`: the typed items of all of them are looked through for each.
fn work_of(runs: usize) -> u64 {
    WORK_PER_RUN.saturating_add(runs as u64)
}

/// A run of a store opened from its files, shared by all that read it.
#[derive(Clone)]
pub struct OpenedRun {
    index: Arc<RunIndex>,
}

impl OpenedRun {
    /// [RunReader::ends], read once for all that share the run.
    ///
    /// # Errors
    ///
    /// The last chunk of a track does not read.
    pub fn ends(&self) -> Result<Arc<BTreeMap<ClockKey, Tick>>, StoreError> {
        self.index.ends()
    }
}

impl Deref for OpenedRun {
    type Target = RunReader;

    fn deref(&self) -> &RunReader {
        &self.index.reader
    }
}

impl core::fmt::Debug for OpenedRun {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("OpenedRun").finish_non_exhaustive()
    }
}

/// What opens the runs a part of the screen draws, such as a timeline, without holding up the thread that draws.
///
/// Its clones are the same one. What it asked for and nobody else did is not opened any more once the last is dropped.
#[derive(Clone)]
pub struct RunOpener(Arc<Asker>);

/// What the clones of a [RunOpener] share.
struct Asker {
    store: Hidden<Weak<Inner>>,
    pool: Arc<Pool>,
    state: Mutex<Asked>,
}

#[derive(Default)]
struct Asked {
    /// The runs opened, or why they would not
    kept: BTreeMap<RunId, Kept>,
    /// Readers opened for this asker alone, until it takes them, or why they would not open
    own: BTreeMap<RunId, (Stamp, Result<Box<RunReader>, Failed>)>,
    /// What the threads were asked for and did not answer
    waits: BTreeMap<Key, Need>,
    /// The runs of [Self::waits] whose stretches are in view
    front: BTreeSet<RunId>,
    /// The answers that give a run's definitions alone
    said: Answers,
    /// Those that give its items: the ones before must not keep the first of these back
    data: Answers,
    /// The work that may still be done on the thread that asks
    work: u64,
    /// Counts the calls of [RunOpener::let_go]
    round: u64,
}

/// The answers of one kind since the asker last waited for none.
#[derive(Default)]
struct Answers {
    came: u64,
    /// Those of them told of
    told: u64,
}

impl Answers {
    /// One more came, with `left` still waited for; whether to tell of it: it is the last, half as much came again as was told of
    /// before, or `is_worth` says so. So a thousand runs are looked at about 15 times.
    fn tells(&mut self, left: usize, is_worth: bool) -> bool {
        self.came += 1;
        let tells = left == 0 || is_worth || self.came - self.told > self.told / 2;
        if tells {
            self.told = self.came;
        }
        if left == 0 {
            *self = Self::default();
        }
        tells
    }
}

/// A run as an asker keeps it.
struct Kept {
    stamp: Stamp,
    index: Result<Arc<RunIndex>, Failed>,
    /// Where opening it further failed: the run as far as it was open
    part: Option<Arc<RunIndex>>,
    /// A run being written holds more by now: it is opened again when next asked for, and read as it is until then
    is_old: bool,
    /// The round it was last asked for in; none while nobody saw that it is open
    round: Option<u64>,
}

/// Why a run did not open.
struct Failed {
    why: Arc<StoreError>,
    /// What had come then, for a run whose PC did not answer
    came: Came,
}

impl Failed {
    /// Whether the run was not read for its bytes alone, and some may have come.
    fn is_worth_again(&self, store: &Inner) -> bool {
        self.why.is_away() && self.came.may_read_on(store.came(), Some(Missed::Link))
    }
}

/// A run asked of the threads: shared, or for the asker at that address alone.
type Key = (RunId, Option<usize>);

// The opener the thread reads for; set by [RunOpener::read] alone, for as long as it runs
thread_local! {
    static OPENS_FOR: RefCell<Option<RunOpener>> = const { RefCell::new(None) };
}

/// How much of what a store waits for came: bytes of another PC, whether that PC answers, and runs opened by the store's
/// threads ([Store::came]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Came {
    arrivals: u64,
    is_linked: bool,
    told: u64,
}

impl Came {
    /// Whether a read that lacked `missed` when this much had come may read on by `now`.
    pub fn may_read_on(self, now: Self, missed: Option<Missed>) -> bool {
        match missed {
            None => false,
            // bytes that come do not say that a run is open
            Some(Missed::Opening) => (self.told, self.is_linked) != (now.told, now.is_linked),
            Some(Missed::NotHere | Missed::Link) => self != now,
        }
    }
}

/// What the reads behind an answer kept lacked, and what had come before they were made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Lacked {
    pub missed: Missed,
    pub came: Came,
}

impl Lacked {
    /// Whether the reads are worth making again: something came, or this thread opens the runs itself that were missed.
    pub(crate) fn may_read_on(&self, store: &Inner) -> bool {
        self.came.may_read_on(store.came(), Some(self.missed)) || (self.missed == Missed::Opening && RunOpener::of(store).is_none())
    }

    /// As if something came since.
    #[cfg(test)]
    pub(crate) fn before(self) -> Self {
        let came = Came { arrivals: self.came.arrivals.wrapping_sub(1), ..self.came };
        Self { came, ..self }
    }
}

impl Inner {
    /// [Store::came].
    pub(crate) fn came(&self) -> Came {
        let files = &self.options.files;
        Came {
            arrivals: files.arrivals(),
            is_linked: files.link_error().is_none(),
            told: self.opens.told(),
        }
    }
}

/// Puts back the opener the thread read for before, also when a read panics.
struct Before(Option<RunOpener>);

impl Drop for Before {
    fn drop(&mut self) {
        let inside = OPENS_FOR.replace(self.0.take());
        drop(inside);
    }
}

/// An error kept, given to every read that asks for the run again.
#[derive(Debug)]
struct SaidAgain(Arc<StoreError>);

impl core::fmt::Display for SaidAgain {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for SaidAgain {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.0.source()
    }
}

/// `why` once more: the refusals a caller tells apart as they are, any other by its words.
fn said_again(why: &Arc<StoreError>) -> StoreError {
    match &**why {
        StoreError::Runs(e) => StoreError::Runs(e.clone()),
        StoreError::Refused(e) => StoreError::Refused(*e),
        StoreError::NotHere(_) | StoreError::Link(_) => crate::files::away::said(why),
        _ => StoreError::Read(Box::new(SaidAgain(Arc::clone(why)))),
    }
}

impl RunOpener {
    /// Run `f`, whose reads on this thread open no run that takes long: they give [StoreError::Opening] instead.
    pub fn read<R>(&self, f: impl FnOnce() -> R) -> R {
        let _before = Before(OPENS_FOR.replace(Some(self.clone())));
        f()
    }

    /// The opener this thread reads `store` for; None outside of [Self::read].
    pub(crate) fn of(store: &Inner) -> Option<Self> {
        let opener = OPENS_FOR.with_borrow(Clone::clone)?;
        core::ptr::eq(opener.0.store.as_ptr(), store).then_some(opener)
    }

    /// A round of questions begins, such as a frame: a little may be opened on this thread again, unless the store's
    /// threads are at work.
    pub fn begin(&self) {
        let mut s = self.0.lock();
        s.work = if s.waits.is_empty() { WORK_MAX } else { 0 };
    }

    /// The runs being written hold more than when they were opened: each is opened again when next asked for.
    pub fn renew(&self) {
        let mut s = self.0.lock();
        s.kept.values_mut().for_each(|k| k.is_old = true);
        s.own.retain(|_, (_, reader)| reader.is_ok());
    }

    /// Let go of the runs not asked for since the last call. One that opened since and was not asked for yet stays.
    pub fn let_go(&self) {
        let store = self.0.store.upgrade();
        let own: Vec<RunId> = self.0.lock().own.keys().copied().collect();
        let closed: Vec<RunId> = own.into_iter().filter(|run| store.as_ref().is_none_or(|s| !s.is_changing(*run))).collect();
        let gone: (Vec<_>, Vec<_>) = {
            let mut s = self.0.lock();
            let round = s.round;
            s.round += 1;
            let kept = s.kept.extract_if(.., |_, k| k.round.is_some_and(|asked| asked != round)).collect();
            (kept, s.own.extract_if(.., |run, _| closed.contains(run)).collect())
        };
        // the last holder of a run closes its files: not under the lock
        drop(gone);
    }

    /// Whether a run is still being opened.
    pub fn is_waiting(&self) -> bool {
        !self.0.lock().waits.is_empty()
    }

    /// Whether run `run` is still being opened.
    pub fn waits_for(&self, run: RunId) -> bool {
        self.0.lock().waits.range((run, None)..=(run, Some(usize::MAX))).next().is_some()
    }

    /// Open `runs`, those in view, before the others. The store tells once they are all open.
    pub fn put_first(&self, runs: BTreeSet<RunId>) {
        let front: BTreeSet<RunId> = {
            let mut s = self.0.lock();
            let front: BTreeSet<RunId> = runs.into_iter().filter(|run| s.waits.contains_key(&(*run, None))).collect();
            if s.front == front {
                return;
            }
            s.front.clone_from(&front);
            front
        };
        self.0.pool.put_first(&front);
    }

    /// Runs `runs` are about to be asked for, the most wanted first. Too many to open on this thread are asked of the
    /// store's threads, all of them in that order, each as far as `need` asks.
    pub(crate) fn plan(&self, store: &Inner, need: Need, runs: &[RunId]) {
        let missing: Vec<RunId> = runs.iter().copied().filter(|run| self.find(store, *run, need).is_none()).collect();
        let work = work_of(store.runs_known()).saturating_mul(missing.len() as u64);
        // half is left for what is asked for one at a time
        if store.options.files.is_file_system() && work <= self.0.lock().work / 2 {
            return;
        }
        for run in missing {
            if self.ask(store, (run, None), need) == Taken::No {
                return;
            }
        }
    }

    /// Run `id` as it is kept here or in the store at the state of its files now, or why it would not open; None where it
    /// is to be opened.
    fn find(&self, store: &Inner, id: RunId, need: Need) -> Option<Result<Arc<RunIndex>, StoreError>> {
        let stamp = store.run_stamp(id);
        let is_written = stamp.is_changing();
        {
            let mut s = self.0.lock();
            let round = s.round;
            if let Some(k) = s.kept.get_mut(&id).filter(|k| k.stamp == stamp) {
                k.round = Some(round);
                match &k.index {
                    Ok(_) if is_written && k.is_old => {}
                    Ok(index) if !index.serves(need) => {}
                    Ok(index) => return Some(Ok(Arc::clone(index))),
                    Err(e) => match &k.part {
                        Some(part) if part.serves(need) => return Some(Ok(Arc::clone(part))),
                        _ if e.is_worth_again(store) => {}
                        _ => return Some(Err(said_again(&e.why))),
                    },
                }
            }
        }
        if is_written {
            return None;
        }
        let index = store.kept_index(id, stamp).filter(|index| index.serves(need));
        let index = index.or_else(|| self.0.pool.known(id, stamp).filter(|index| index.serves(need)))?;
        self.0.keep(id, stamp, Ok(Arc::clone(&index)), true);
        Some(Ok(index))
    }

    /// Run `id` opened, [StoreError::Opening] while the store's threads open it.
    pub(crate) fn index(&self, store: &Inner, id: RunId, need: Need) -> Result<Arc<RunIndex>, StoreError> {
        let mut opens_here = false;
        let mut taken = Taken::Open;
        // a thread may open the run between the look and the ask: then it is there at the next look
        while taken == Taken::Open {
            if let Some(found) = self.find(store, id, need) {
                return found;
            }
            opens_here = self.takes(store);
            taken = if opens_here { Taken::No } else { self.ask(store, (id, None), need) };
        }
        if opens_here || taken == Taken::No {
            self.refuse_closed(store)?;
            let stamp = store.run_stamp(id);
            return match store.open_index(id, need) {
                Ok(index) => {
                    if !stamp.is_changing() {
                        self.0.pool.note(id, stamp, &index);
                    }
                    self.0.keep(id, stamp, Ok(Arc::clone(&index)), true);
                    Ok(index)
                }
                Err(why) => {
                    let why = Arc::new(why);
                    self.0.keep(id, stamp, Err(Failed { why: Arc::clone(&why), came: store.came() }), true);
                    Err(said_again(&why))
                }
            };
        }
        // a run being written reads as it was until its newer state is open
        let s = self.0.lock();
        let was = s.kept.get(&id).filter(|k| k.stamp == store.run_stamp(id)).and_then(|k| k.index.as_ref().ok());
        // one open for its definitions alone would say that the track holds nothing
        let was = was.filter(|index| index.serves(need)).map(Arc::clone);
        drop(s);
        let Some(was) = was else {
            return Err(crate::files::away::opening(id));
        };
        crate::files::away::older();
        Ok(was)
    }

    /// A reader of run `id` of the asker's own, [StoreError::Opening] while the store's threads open it. It holds what the
    /// run held as it was opened: the caller reads on.
    pub(crate) fn own(&self, store: &Inner, id: RunId) -> Result<RunReader, StoreError> {
        let opened = self.0.lock().own.remove(&id);
        if let Some((stamp, reader)) = opened.filter(|(stamp, _)| *stamp == store.run_stamp(id)) {
            match reader {
                Ok(reader) => return Ok(*reader),
                Err(e) if e.is_worth_again(store) => {}
                Err(e) => {
                    let why = said_again(&e.why);
                    self.0.lock().own.insert(id, (stamp, Err(e)));
                    return Err(why);
                }
            }
        }
        if self.takes(store) || self.ask(store, (id, Some(self.0.address())), Need::All) == Taken::No {
            self.refuse_closed(store)?;
            return store.open_run_with_series(id, OpenStreams::All);
        }
        Err(crate::files::away::opening(id))
    }

    /// Whether one more run is opened on this thread.
    fn takes(&self, store: &Inner) -> bool {
        if !store.options.files.is_file_system() {
            return false;
        }
        let work = work_of(store.runs_known());
        let mut s = self.0.lock();
        let takes = s.work >= work;
        if takes {
            s.work -= work;
        }
        takes
    }

    /// Refused where a run is left to this thread because the store was closed, and there are too many to open here.
    fn refuse_closed(&self, store: &Inner) -> Result<(), StoreError> {
        let s = self.0.lock();
        if self.0.pool.is_stopped() && s.work < work_of(store.runs_known()) {
            return Err(StoreError::Refused(Refused::ProjectClosed));
        }
        Ok(())
    }

    /// Asks the store's threads for `key`; [Taken::No] where there are none, and the caller opens it itself.
    fn ask(&self, store: &Inner, key: Key, need: Need) -> Taken {
        let is_further = {
            let mut s = self.0.lock();
            // the runs before it did not fit: neither do those after it
            s.work = 0;
            let was = s.waits.get(&key).copied();
            let both = was.map_or(need, |was| was.and(need));
            let further = was != Some(both);
            if further {
                s.waits.insert(key, both);
            }
            further
        };
        if !is_further {
            return Taken::Asked;
        }
        let taken = self.0.pool.ask(store, (key, need), &self.0);
        if taken != Taken::Asked {
            self.0.lock().waits.remove(&key);
        }
        taken
    }
}

impl core::fmt::Debug for RunOpener {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("RunOpener").field("is_waiting", &self.is_waiting()).finish_non_exhaustive()
    }
}

impl Asker {
    fn lock(&self) -> std::sync::MutexGuard<'_, Asked> {
        self.state.held("no panic holds what an opener asked for")
    }

    /// What tells it apart from every other asker while it lives.
    fn address(self: &Arc<Self>) -> usize {
        Arc::as_ptr(self).addr()
    }

    /// Keeps run `id` as it opened with its files at `stamp`; `is_seen` where whoever asks for it has it now.
    fn keep(&self, id: RunId, stamp: Stamp, index: Result<Arc<RunIndex>, Failed>, is_seen: bool) {
        let was = {
            let mut s = self.lock();
            let round = is_seen.then_some(s.round);
            // opened further by this thread meanwhile
            let is_further = |k: &Kept| k.stamp == stamp && !k.is_old && k.index.as_ref().is_ok_and(|i| i.serves(Need::All));
            if !index.as_ref().is_ok_and(|i| i.serves(Need::All)) && s.kept.get(&id).is_some_and(is_further) {
                return;
            }
            let was = s.kept.remove(&id);
            // what was open stays so where opening it further failed
            let part = match (&index, &was) {
                (Err(_), Some(k)) if k.stamp == stamp && !stamp.is_changing() => k.index.as_ref().ok().or(k.part.as_ref()).cloned(),
                _ => None,
            };
            s.kept.insert(id, Kept { stamp, index, part, is_old: false, round });
            was
        };
        // it may be the last holder of the run's files: let go without the lock
        drop(was);
    }

    /// Takes the threads' answer to `key`, opened as far as `need`; whether another look pays: what is in view is whole, the
    /// answer goes less far than asked for by now, no other of its kind is asked for, or [Answers] says so.
    fn take(&self, (key, need): (Key, Need), stamp: Stamp, answer: Answer) -> bool {
        let is_away = matches!(&answer, Answer::Failed(f) if f.why.is_away());
        match answer {
            Answer::Shared(index) => self.keep(key.0, stamp, Ok(index), false),
            Answer::Own(reader) => _ = self.lock().own.insert(key.0, (stamp, Ok(reader))),
            Answer::Failed(f) if key.1.is_some() => _ = self.lock().own.insert(key.0, (stamp, Err(f))),
            Answer::Failed(f) => self.keep(key.0, stamp, Err(f), false),
        }
        let mut s = self.lock();
        let is_said = |need: Need| need == Need::Said;
        let is_short = s.waits.remove(&key).is_some_and(|wanted| is_said(need) && !is_said(wanted));
        let is_front_whole = key.1.is_none() && s.front.remove(&key.0) && s.front.is_empty();
        let left = s.waits.values().filter(|other| is_said(**other) == is_said(need)).count();
        let answers = if is_said(need) { &mut s.said } else { &mut s.data };
        answers.tells(left, is_away || is_front_whole || is_short)
    }
}

impl Drop for Asker {
    fn drop(&mut self) {
        let waits = core::mem::take(&mut self.lock().waits);
        self.pool.forget(&waits.into_keys().collect::<Vec<_>>());
    }
}

/// What a thread found of a run.
enum Answer {
    Shared(Arc<RunIndex>),
    Own(Box<RunReader>),
    Failed(Failed),
}

/// What became of an ask of the store's threads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Taken {
    /// A thread opens the run
    Asked,
    /// The run is open: a thread was done with it just now
    Open,
    /// No thread can be had
    No,
}

/// The threads of a store that open runs, and what they are asked for.
pub(crate) struct Pool {
    queue: Mutex<Queue>,
    /// How often an asker was told to look again
    told: AtomicU64,
}

#[derive(Default)]
struct Queue {
    /// At most a shared opening of each run of the project and one for each asker
    asks: BTreeMap<Key, Ask>,
    /// What the threads open now
    opening: Vec<Opening>,
    /// Asks so far: the order of the asks
    asked: u64,
    threads: Vec<JoinHandle<()>>,
    /// Threads that take one more ask before they end
    working: usize,
    is_stopped: bool,
    /// The runs opened last, while somebody holds them
    known: BTreeMap<RunId, (Weak<RunIndex>, Stamp)>,
    /// How many of them are named before those nobody holds are taken out
    known_max: usize,
    /// How often each run was opened for an asker
    openings: BTreeMap<RunId, u64>,
}

struct Ask {
    askers: Vec<Weak<Asker>>,
    /// How far the run is to be opened: as far as the one of them that needs most
    need: Need,
    /// Those in view first, then in the order asked
    rank: (bool, u64),
}

struct Opening {
    key: Key,
    askers: Vec<Weak<Asker>>,
    wait: ReadWait,
}

impl Pool {
    /// The threads of a store with `marks`: none yet.
    pub(crate) fn new(marks: Marks) -> Self {
        Self {
            queue: Mutex::new(marks.lock("store.opens"), Queue::default()),
            told: AtomicU64::new(0),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.queue.held("no panic holds the runs asked for")
    }

    fn is_stopped(&self) -> bool {
        self.lock().is_stopped
    }

    /// Counts an opening of run `id` for an asker.
    pub(crate) fn count(&self, id: RunId) {
        *self.lock().openings.entry(id).or_default() += 1;
    }

    fn openings_of(&self, id: RunId) -> u64 {
        self.lock().openings.get(&id).copied().unwrap_or(0)
    }

    /// How often an asker was told to look again.
    pub(crate) fn told(&self) -> u64 {
        self.told.load(Ordering::Acquire)
    }

    /// Run `id` as somebody holds it, opened when its files had `stamp`.
    pub(crate) fn known(&self, id: RunId, stamp: Stamp) -> Option<Arc<RunIndex>> {
        self.lock().known.get(&id).filter(|(_, was)| *was == stamp)?.0.upgrade()
    }

    /// Keep in mind `index` of run `id`, now open, its files read when they had `stamp`.
    pub(crate) fn note(&self, id: RunId, stamp: Stamp, index: &Arc<RunIndex>) {
        let mut q = self.lock();
        q.known.insert(id, (Arc::downgrade(index), stamp));
        // a run nobody holds keeps its place in memory while it is named here
        if q.known.len() > q.known_max {
            q.known.retain(|_, (index, _)| index.strong_count() > 0);
            q.known_max = 2 * q.known.len() + KNOWN_SLACK;
        }
    }

    /// Have `key` opened for `asker`.
    /// A run that is being opened less far than `need` asks is not opened twice at once: its asker asks again.
    fn ask(self: &Arc<Self>, store: &Inner, (key, need): (Key, Need), asker: &Arc<Asker>) -> Taken {
        let stamp = store.run_stamp(key.0);
        let threads_max = if store.options.files.is_file_system() {
            THREADS_HERE_MAX
        } else {
            THREADS_AWAY_MAX
        };
        let mut q = self.lock();
        if q.is_stopped {
            return Taken::No;
        }
        let is_known = |(index, was): &(Weak<RunIndex>, Stamp)| *was == stamp && index.upgrade().is_some_and(|index| index.serves(need));
        if key.1.is_none() && !stamp.is_changing() && q.known.get(&key.0).is_some_and(is_known) {
            return Taken::Open;
        }
        let (asker, of) = (Arc::downgrade(asker), Weak::clone(&asker.store));
        if let Some(o) = q.opening.iter_mut().find(|o| o.key == key && !o.wait.is_ended()) {
            o.askers.push(asker);
            return Taken::Asked;
        }
        q.asked += 1;
        let rank = (true, q.asked);
        let ask = q.asks.entry(key).or_insert_with(|| Ask { askers: Vec::new(), need, rank });
        ask.askers.push(asker);
        ask.need = ask.need.and(need);
        if q.working >= threads_max || q.working >= q.asks.len() + q.opening.len() {
            return Taken::Asked;
        }
        q.working += 1;
        drop(q);
        self.start(of, key)
    }

    /// Starts a thread, counted at work already, which takes `key` or what is asked for before it.
    fn start(self: &Arc<Self>, store: Weak<Inner>, key: Key) -> Taken {
        let pool = Arc::clone(self);
        let started = std::thread::Builder::new().name("eventfull-open".to_owned()).spawn(move || work(&pool, &store));
        let mut q = self.lock();
        match started {
            Ok(thread) if q.is_stopped => {
                drop(q);
                // it finds the pool stopped and ends; a thread that panicked has nothing left to stop
                _ = thread.join();
            }
            Ok(thread) => {
                q.threads.retain(|t| !t.is_finished());
                q.threads.push(thread);
            }
            Err(_) => {
                q.working -= 1;
                // where a thread runs already it takes this one too
                if q.working == 0 && q.asks.remove(&key).is_some() {
                    return Taken::No;
                }
            }
        }
        Taken::Asked
    }

    fn put_first(&self, front: &BTreeSet<RunId>) {
        for ((run, _), ask) in &mut self.lock().asks {
            ask.rank.0 = !front.contains(run);
        }
    }

    /// An asker that asked for `keys` is gone: what nobody else wants is not opened, and what is being opened for it alone
    /// is called back.
    fn forget(&self, keys: &[Key]) {
        let is_wanted = |askers: &[Weak<Asker>]| askers.iter().any(|a| a.strong_count() > 0);
        let mut q = self.lock();
        for key in keys {
            if q.asks.get(key).is_some_and(|ask| !is_wanted(&ask.askers)) {
                q.asks.remove(key);
            }
        }
        for o in q.opening.iter().filter(|o| keys.contains(&o.key) && !is_wanted(&o.askers)) {
            o.wait.end();
        }
    }

    /// The next run to open; None when the thread is to end.
    fn next(&self) -> Option<(Key, Need, ReadWait)> {
        let mut q = self.lock();
        let first = q.asks.iter().min_by_key(|(_, ask)| ask.rank).map(|(key, _)| *key);
        let Some((key, ask)) = first.filter(|_| !q.is_stopped).and_then(|key| q.asks.remove_entry(&key)) else {
            q.working -= 1;
            return None;
        };
        let wait = ReadWait::stopping();
        q.opening.push(Opening { key, askers: ask.askers, wait: wait.clone() });
        Some((key, ask.need, wait))
    }

    /// Those who asked for `key`, which is not being opened any more.
    fn end(&self, key: Key, wait: &ReadWait) -> Vec<Arc<Asker>> {
        let mut q = self.lock();
        let at = q.opening.iter().position(|o| o.key == key && o.wait.is_same(wait));
        let askers = at.map(|at| q.opening.swap_remove(at).askers).unwrap_or_default();
        drop(q);
        askers.iter().filter_map(Weak::upgrade).collect()
    }

    /// Opens nothing more, calls back what is being opened and waits for the threads. They end at their next read.
    pub(crate) fn stop(&self) {
        let threads = {
            let mut q = self.lock();
            q.is_stopped = true;
            q.asks.clear();
            q.opening.iter().for_each(|o| o.wait.end());
            core::mem::take(&mut q.threads)
        };
        let here = std::thread::current().id();
        for t in threads.into_iter().filter(|t| t.thread().id() != here) {
            // a thread that panicked has nothing left to stop
            _ = t.join();
        }
    }
}

/// Takes the thread out of those at work when it ends by a panic, so that another takes its place. One that finds nothing
/// asked for is taken out by [Pool::next].
struct AtWork<'a> {
    pool: &'a Pool,
    is_out: bool,
}

impl Drop for AtWork<'_> {
    fn drop(&mut self) {
        if !self.is_out {
            self.pool.lock().working -= 1;
        }
    }
}

/// The opening of a run panicked: a fault of this program, kept for the run as any other reason it does not open.
#[derive(Debug)]
struct Panicked {
    run: RunId,
    /// What the panic said
    what: String,
}

impl Panicked {
    fn of(run: RunId, said: &(dyn Any + Send)) -> Self {
        let text = said.downcast_ref::<&str>().copied().or_else(|| said.downcast_ref::<String>().map(String::as_str));
        Self { run, what: text.unwrap_or("no reason given").to_owned() }
    }
}

impl core::fmt::Display for Panicked {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "opening run {:?} panicked: {}", self.run, self.what)
    }
}

impl std::error::Error for Panicked {}

/// What `key` asks for, read from the files of `store`; a panic on the way is why it did not open.
fn open(store: &Inner, key: Key, need: Need) -> Result<Answer, StoreError> {
    // one that is open for less is opened further: the same opening
    let stamp = store.run_stamp(key.0);
    if key.1.is_some() || store.opened_part(key.0, stamp).is_none_or(|part| !part.reader.goes_further()) {
        store.opens.count(key.0);
    }
    let opens = || match key.1 {
        None => store.open_index(key.0, need).map(|index| {
            index.read_ahead();
            Answer::Shared(index)
        }),
        Some(_) => store.open_run_with_series(key.0, OpenStreams::All).map(|reader| Answer::Own(Box::new(reader))),
    };
    // nothing half made is seen after: what was being opened is dropped, and a lock it held stays poisoned
    let opened = std::panic::catch_unwind(AssertUnwindSafe(opens));
    opened.unwrap_or_else(|said| Err(StoreError::Read(Box::new(Panicked::of(key.0, said.as_ref())))))
}

/// A thread that opens runs until nothing is asked for. It holds the store only while it opens one.
fn work(pool: &Pool, store: &Weak<Inner>) {
    // for life: the thread works for this store alone
    let _hushed = pool.queue.marks().hush();
    let mut at_work = AtWork { pool, is_out: false };
    while let Some((key, need, wait)) = pool.next() {
        let Some(store) = store.upgrade() else {
            pool.end(key, &wait);
            return;
        };
        let stamp = store.run_stamp(key.0);
        let answer = wait.read(|| open(&store, key, need));
        if let Ok(Answer::Shared(index)) = &answer
            && !stamp.is_changing()
        {
            pool.note(key.0, stamp, index);
        }
        let askers = pool.end(key, &wait);
        // called back: whoever asked is gone, or the store closes
        if wait.is_ended() && askers.is_empty() {
            continue;
        }
        let mut tells = false;
        let mut give = |asker: &Asker, answer| tells |= asker.take((key, need), stamp, answer);
        match answer {
            Ok(Answer::Shared(index)) => {
                for a in &askers {
                    give(a, Answer::Shared(Arc::clone(&index)));
                }
            }
            Ok(own) => {
                if let Some(a) = askers.first() {
                    give(a, own);
                }
            }
            Err(why) => {
                let (why, came) = (Arc::new(why), store.came());
                for a in &askers {
                    give(a, Answer::Failed(Failed { why: Arc::clone(&why), came }));
                }
            }
        }
        if tells {
            pool.told.fetch_add(1, Ordering::AcqRel);
            store.hub.raise();
        }
    }
    at_work.is_out = true;
}

impl Store {
    /// What opens the runs of the store for a part of the screen, see [RunOpener].
    pub fn run_opener(&self) -> RunOpener {
        RunOpener(Arc::new(Asker {
            store: Arc::downgrade(&self.inner).into(),
            pool: Arc::clone(&self.inner.opens),
            state: Mutex::new(self.inner.marks().lock("store.opener"), Asked { work: WORK_MAX, ..Asked::default() }),
        }))
    }

    /// Run `id` opened from its files, shared with whatever else reads it: opened again only once its files changed. A run
    /// being written is as it was when it was opened.
    ///
    /// # Errors
    ///
    /// The run does not open, or is still being opened ([StoreError::Opening], inside [RunOpener::read]).
    pub fn opened_run(&self, id: RunId) -> Result<OpenedRun, StoreError> {
        if !self.inner.holds(id) {
            return Err(StoreError::Runs(crate::RunRefused::NotFound { run: id }));
        }
        Ok(OpenedRun { index: self.inner.run_index(id)? })
    }

    /// How much of what reads of this store wait for came until now.
    pub fn came(&self) -> Came {
        self.inner.came()
    }

    /// How often the files of run `id` were opened for a [RunOpener] of this store, by a thread or inside
    /// [RunOpener::read]. A run opened for its definitions and then for its items, whose stream files are opened then, was
    /// opened once.
    pub fn openings_of(&self, id: RunId) -> u64 {
        self.inner.opens.openings_of(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(n: u8) -> RunId {
        RunId { record: [n; 16], nonce: 0 }
    }

    /// Runs are opened in the order asked for, those in view before the others, and a view that moved on changes that.
    #[test]
    fn runs_in_view_are_opened_first() {
        let pool = Pool::new(Marks::On);
        for n in 0..6 {
            let ask = Ask { askers: Vec::new(), need: Need::All, rank: (true, u64::from(n)) };
            pool.lock().asks.insert((run(n), None), ask);
        }
        let next = || pool.next().map(|((run, _), ..)| run);
        assert_eq!(next(), Some(run(0)));
        pool.put_first(&BTreeSet::from([run(4), run(5)]));
        assert_eq!(next(), Some(run(4)));
        pool.put_first(&BTreeSet::from([run(3)]));
        assert_eq!([next(), next(), next(), next()], [run(3), run(1), run(2), run(5)].map(Some));
    }

    /// A refresh counts the close of a run before it has read the run's last pieces. What was opened between the two is
    /// not taken for the closed run.
    #[test]
    fn a_run_opened_as_its_close_was_read_is_opened_again() {
        let folder = tempfile::tempdir().expect("scratch");
        let store = Store::open(&folder.path().join("p.wwt"), crate::StoreOptions::deterministic()).expect("create");
        let record = eventfull_core::RunRecordOwned {
            producer: eventfull_core::ProducerOwned {
                id: "test".into(),
                version: ww_version::FullVersionOwned::new("test".into(), ww_version::VersionOwned::new(0, 1, 0)),
                git_sha: String::new(),
            },
            settings: None,
            inputs: Vec::new(),
            covers: None,
            application: None,
            aliases: Vec::new(),
            covers_parts: Vec::new(),
        };
        let mut writer = store.begin_run(&record, crate::RunOptions::deterministic()).expect("begin");
        let id = writer.id();
        let early = store.inner.open_index(id, Need::All).expect("it opens while written");
        writer.close(crate::CloseAs::Closed).expect("close");

        let closed = store.inner.run_stamp(id);
        assert!(!closed.is_changing());
        let between = Stamp(closed.0, closed.1, closed.2, closed.3, true, closed.5);
        let opener = store.run_opener();
        opener.0.keep(id, between, Ok(Arc::clone(&early)), false);
        let found = opener.read(|| store.opened_run(id)).expect("a small project opens here");
        assert!(!Arc::ptr_eq(&found.index, &early), "opened again");
        let again = opener.read(|| store.opened_run(id)).expect("open");
        assert!(Arc::ptr_eq(&found.index, &again.index), "and kept");
    }
}
