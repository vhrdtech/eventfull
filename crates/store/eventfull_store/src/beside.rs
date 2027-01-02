//! Work that a writing thread hands to a thread beside it (CORE-277), so that it waits for no disk: jobs in lanes, a lane's in order.
//!
//! A job that fails is heard of by the next who asks for its lane ([Worker::heard], [Worker::wait]): the error itself once. In a
//! worker whose lanes stop, nothing of the lane is done after it and every later question is refused too, as a file whose sync
//! failed is at its end. A thread that ended by a panic refuses who waits for it.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Condvar, MutexGuard};
use std::thread::{JoinHandle, ThreadId};

use ww_tape_fs::FsError;

use crate::error::{StoreError, io};
use crate::marks::Marks;
use crate::sync::Mutex;

/// What a job of a [Worker] fails with.
pub(crate) trait JobError: core::fmt::Display + Send + 'static {
    fn of(what: &'static str, error: std::io::Error) -> Self;
}

impl JobError for StoreError {
    fn of(what: &'static str, error: std::io::Error) -> Self {
        io(what, std::path::Path::new(""))(error)
    }
}

impl JobError for FsError {
    fn of(what: &'static str, error: std::io::Error) -> Self {
        Self::Io { what, path: std::path::PathBuf::new(), error }
    }
}

/// How much is given and not done.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Load {
    pub bytes: u64,
    pub pieces: u64,
}

/// When a job is done among those of other lanes, and of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Turn {
    /// Before every job that is [Self::InOrder]
    Soon,
    InOrder,
}

/// What comes after a job that failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AfterError {
    /// The lane's next jobs are done
    GoOn,
    /// Nothing more of the lane is
    StopLane,
}

struct Job<L, E> {
    lane: L,
    load: Load,
    work: Box<dyn FnOnce() -> Result<(), E> + Send>,
}

struct Lane<E> {
    load: Load,
    /// Jobs given so far
    given: u64,
    /// Those of them done, failed or passed over
    done: u64,
    error: Option<E>,
    /// Why the first job that failed did
    failed: Option<String>,
}

impl<E> Default for Lane<E> {
    fn default() -> Self {
        Self {
            load: Load::default(),
            given: 0,
            done: 0,
            error: None,
            failed: None,
        }
    }
}

struct Queue<L, E> {
    soon: VecDeque<Job<L, E>>,
    in_order: VecDeque<Job<L, E>>,
    lanes: BTreeMap<L, Lane<E>>,
    /// No more come: the thread ends once it did each
    ends: bool,
    /// The thread is gone
    has_ended: bool,
}

struct Shared<L, E> {
    queue: Mutex<Queue<L, E>>,
    /// Something changed for the thread, or for who waits for it
    came: Condvar,
    after_error: AfterError,
}

/// Does the jobs it is given on a thread of its own, started with the first. Dropped, it does those it has.
pub(crate) struct Worker<L: Ord, E> {
    shared: Arc<Shared<L, E>>,
    thread: Mutex<Option<(ThreadId, JoinHandle<()>)>>,
    name: &'static str,
}

const QUEUE_HELD: &str = "no job runs while the queue is held";
const THREAD_HELD: &str = "no panic holds the thread's handle";
const WORKING: &str = "working beside a writer";

impl<L: Ord + Clone + Send + 'static, E: JobError> Worker<L, E> {
    pub(crate) fn new(name: &'static str, after_error: AfterError, marks: Marks) -> Self {
        let queue = Queue {
            soon: VecDeque::new(),
            in_order: VecDeque::new(),
            lanes: BTreeMap::new(),
            ends: false,
            has_ended: false,
        };
        let queue = Mutex::new(marks.lock("beside.queue"), queue);
        Self {
            shared: Arc::new(Shared { queue, came: Condvar::new(), after_error }),
            thread: Mutex::new(marks.lock("beside.thread"), None),
            name,
        }
    }

    /// Do `work`, a job of lane `lane`, in its turn.
    pub(crate) fn give(
        &self,
        lane: &L,
        (turn, load): (Turn, Load),
        work: impl FnOnce() -> Result<(), E> + Send + 'static,
    ) -> Result<(), E> {
        {
            let mut queue = self.queue();
            let of = queue.lanes.entry(lane.clone()).or_default();
            of.load.bytes += load.bytes;
            of.load.pieces += load.pieces;
            of.given += 1;
            let job = Job { lane: lane.clone(), load, work: Box::new(work) };
            match turn {
                Turn::Soon => queue.soon.push_back(job),
                Turn::InOrder => queue.in_order.push_back(job),
            }
        }
        self.shared.came.notify_all();
        let mut thread = self.thread.held(THREAD_HELD);
        if thread.is_none() {
            let shared = Arc::clone(&self.shared);
            let begun = std::thread::Builder::new().name(self.name.to_owned()).spawn(move || shared.run());
            let begun = begun.map_err(|e| E::of("starting a thread beside a writer", e))?;
            *thread = Some((begun.thread().id(), begun));
        }
        Ok(())
    }

    /// What is given of lane `lane` and not done.
    pub(crate) fn load(&self, lane: &L) -> Load {
        self.queue().lanes.get(lane).map_or(Load::default(), |l| l.load)
    }

    /// The error of a job of lane `lane` that nobody heard of yet.
    pub(crate) fn heard(&self, lane: &L) -> Result<(), E> {
        self.shared.heard(&mut self.queue(), lane)
    }

    /// Wait until every job given to lane `lane` so far is done, or the error of one.
    pub(crate) fn wait(&self, lane: &L) -> Result<(), E> {
        self.wait_told(lane, || ())
    }

    /// As [Self::wait]; `begins` is called as a wait begins, if one does.
    pub(crate) fn wait_told(&self, lane: &L, begins: impl Fn()) -> Result<(), E> {
        let given = self.queue().lanes.get(lane).map_or(0, |l| l.given);
        self.wait_until(lane, |l| l.done >= given, begins)
    }

    /// Wait until no more than `max` is given of lane `lane` and not done, or the error of a job; `begins` as of [Self::wait_told].
    pub(crate) fn wait_for_room(&self, lane: &L, max: Load, begins: impl Fn()) -> Result<(), E> {
        self.wait_until(lane, |l| l.load.bytes <= max.bytes && l.load.pieces <= max.pieces, begins)
    }

    fn wait_until(&self, lane: &L, is_met: impl Fn(&Lane<E>) -> bool, begins: impl Fn()) -> Result<(), E> {
        let me = std::thread::current().id();
        // a job that waits for its own thread would wait for ever
        let is_own = self.thread.held(THREAD_HELD).as_ref().is_some_and(|(id, _)| *id == me);
        let mut waited = false;
        let mut queue = self.queue();
        while !is_own && !queue.lanes.get(lane).is_none_or(&is_met) {
            if queue.has_ended {
                return Err(E::of(WORKING, std::io::Error::other("the thread beside the writer ended")));
            }
            if !waited {
                begins();
                waited = true;
            }
            queue = self.shared.came.wait(queue).expect(QUEUE_HELD);
        }
        self.shared.heard(&mut queue, lane)
    }

    /// Wait until every job of lane `lane` is done, and forget the lane, its error too.
    pub(crate) fn end_lane(&self, lane: &L) {
        _ = self.wait(lane);
        self.queue().lanes.remove(lane);
    }

    fn queue(&self) -> MutexGuard<'_, Queue<L, E>> {
        self.shared.queue.held(QUEUE_HELD)
    }
}

impl<L: Ord, E> Drop for Worker<L, E> {
    fn drop(&mut self) {
        // nothing is left to tell after a panic
        if let Some(mut queue) = self.shared.queue.held_unless_poisoned() {
            queue.ends = true;
        }
        self.shared.came.notify_all();
        let thread = self.thread.held_unless_poisoned().and_then(|mut t| t.take());
        if let Some((id, thread)) = thread
            && id != std::thread::current().id()
        {
            thread.join().ok();
        }
    }
}

/// Tells who waits that the thread is gone, by a panic too.
struct Ended<'a, L: Ord, E>(&'a Shared<L, E>);

impl<L: Ord, E> Drop for Ended<'_, L, E> {
    fn drop(&mut self) {
        if let Some(mut queue) = self.0.queue.held_unless_poisoned() {
            queue.has_ended = true;
        }
        self.0.came.notify_all();
    }
}

impl<L: Ord, E: JobError> Shared<L, E> {
    fn heard(&self, queue: &mut Queue<L, E>, lane: &L) -> Result<(), E> {
        let Some(lane) = queue.lanes.get_mut(lane) else { return Ok(()) };
        if let Some(error) = lane.error.take() {
            return Err(error);
        }
        if let Some(why) = lane.failed.as_ref().filter(|_| self.after_error == AfterError::StopLane) {
            return Err(E::of(WORKING, std::io::Error::other(format!("an earlier step failed: {why}"))));
        }
        Ok(())
    }

    fn run(&self) {
        let _ended = Ended(self);
        while let Some((Job { lane, load, work }, passes)) = self.next() {
            // what the job holds is let go of before who waits hears that it is done
            let done = if passes { Ok(()) } else { work() };
            let mut queue = self.queue.held(QUEUE_HELD);
            if let Some(of) = queue.lanes.get_mut(&lane) {
                of.load.bytes -= load.bytes;
                of.load.pieces -= load.pieces;
                of.done += 1;
                if let Err(e) = done {
                    of.failed.get_or_insert_with(|| e.to_string());
                    of.error.get_or_insert(e);
                }
            }
            drop(queue);
            self.came.notify_all();
        }
    }

    /// Wait for a job, and whether it is passed over: its lane stopped. None to end.
    fn next(&self) -> Option<(Job<L, E>, bool)> {
        let mut queue = self.queue.held(QUEUE_HELD);
        loop {
            let soon = queue.soon.pop_front();
            if let Some(job) = soon.or_else(|| queue.in_order.pop_front()) {
                let has_failed = queue.lanes.get(&job.lane).is_some_and(|l| l.failed.is_some());
                return Some((job, has_failed && self.after_error == AfterError::StopLane));
            }
            if queue.ends {
                return None;
            }
            queue = self.came.wait(queue).expect(QUEUE_HELD);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc::channel;

    use super::*;

    fn worker(after_error: AfterError) -> Worker<u32, StoreError> {
        Worker::new("test", after_error, Marks::default())
    }

    const PIECE: Load = Load { bytes: 10, pieces: 1 };

    fn fails() -> Result<(), StoreError> {
        Err(StoreError::of("trying", std::io::Error::other("the disk")))
    }

    /// Jobs wait behind the one under way; those that are soon go first, each kind in order.
    #[test]
    fn a_soon_job_goes_before_those_in_order() {
        let worker = worker(AfterError::GoOn);
        let (go_on, goes) = channel::<()>();
        let (did, done) = channel();
        worker
            .give(&1, (Turn::Soon, PIECE), move || {
                goes.recv().map_err(|e| StoreError::of("waiting", std::io::Error::other(e)))
            })
            .expect("given");
        for (n, turn) in [(1, Turn::InOrder), (2, Turn::InOrder), (3, Turn::Soon), (4, Turn::Soon)] {
            let did = did.clone();
            worker
                .give(&1, (turn, PIECE), move || {
                    did.send(n).expect("heard");
                    Ok(())
                })
                .expect("given");
        }
        assert_eq!(worker.load(&1), Load { bytes: 50, pieces: 5 });
        go_on.send(()).expect("heard");
        worker.wait(&1).expect("done");
        assert_eq!(done.try_iter().collect::<Vec<_>>(), [3, 4, 1, 2]);
        assert_eq!(worker.load(&1), Load::default());
    }

    /// Who waits for room is told that it waits while it does, and goes on once enough is done.
    #[test]
    fn a_full_lane_makes_its_giver_wait() {
        let worker = worker(AfterError::GoOn);
        let (go_on, goes) = channel::<()>();
        for _ in 0..3 {
            worker.give(&1, (Turn::InOrder, PIECE), || Ok(())).expect("given");
        }
        worker.wait(&1).expect("done");
        worker
            .give(&1, (Turn::InOrder, PIECE), move || {
                goes.recv().map_err(|e| StoreError::of("waiting", std::io::Error::other(e)))
            })
            .expect("given");
        worker.give(&1, (Turn::InOrder, PIECE), || Ok(())).expect("given");
        let begun = AtomicU64::new(0);
        let begins = || _ = begun.fetch_add(1, Ordering::Relaxed);
        worker.wait_for_room(&1, Load { bytes: 20, pieces: 2 }, begins).expect("room");
        assert_eq!(begun.load(Ordering::Relaxed), 0, "no wait at the most");
        let lets_go = || {
            begins();
            go_on.send(()).expect("heard");
        };
        worker.wait_for_room(&1, Load { bytes: 20, pieces: 1 }, lets_go).expect("room");
        assert_eq!(begun.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn an_error_is_heard_once_where_the_lane_goes_on() {
        let worker = worker(AfterError::GoOn);
        worker.give(&1, (Turn::InOrder, PIECE), fails).expect("given");
        worker.give(&2, (Turn::InOrder, PIECE), || Ok(())).expect("given");
        worker.wait(&2).expect("another lane has no error");
        assert!(worker.heard(&1).is_err());
        worker.wait(&1).expect("heard already");
    }

    #[test]
    fn nothing_is_done_in_a_lane_that_stopped() {
        let worker = worker(AfterError::StopLane);
        let (did, done) = channel();
        worker.give(&1, (Turn::InOrder, PIECE), fails).expect("given");
        worker
            .give(&1, (Turn::InOrder, PIECE), move || {
                did.send(()).expect("heard");
                Ok(())
            })
            .expect("given");
        for _ in 0..3 {
            assert!(worker.wait(&1).is_err(), "told each time");
        }
        assert_eq!(done.try_iter().count(), 0, "passed over");
        worker.end_lane(&1);
        worker.wait(&1).expect("a lane anew");
    }

    /// No one waits for ever for a thread that is gone.
    #[test]
    fn a_thread_that_ended_refuses_who_waits() {
        let worker = worker(AfterError::GoOn);
        worker.give(&1, (Turn::InOrder, PIECE), || panic!("as a broken invariant does")).expect("given");
        assert!(worker.wait(&1).is_err());
    }
}
