//! The thread that deletes the piece files a keep rule let go of (CORE-277), so that no thread that writes samples waits for it.
//!
//! A chain hands its pieces over once the close that names them is on the disk ([Chain::take_deletable]). They are deleted
//! oldest first, as a resume knows a piece a crash left by the pieces after it. Of pieces whose delete fails (a file that another
//! program holds open on Windows) those after it wait too, and all are tried again with the next ones and every [AGAIN_AFTER].
//!
//! Nothing is lost with the thread: pieces named and not deleted are found by the next open to write.
//!
//! [Chain::take_deletable]: crate::chain::Chain::take_deletable

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Weak};
use std::time::Duration;

use ww_tape::{Deletable, PieceStore};

use super::own_chains::OwnTold;
use crate::error::{StoreError, sink_err};
use crate::marks::Marks;
use crate::sink::{RunTapes, SinkError};
use crate::sync::Mutex;

/// How long after a delete that failed it is tried again, where no other pieces come before.
const AGAIN_AFTER: Duration = Duration::from_secs(10);

/// Pieces of one chain to delete.
pub(crate) struct Job {
    /// The chain's folder
    dir: PathBuf,
    /// Oldest first
    seqs: VecDeque<u64>,
    /// As the chain handed them out; None for those of a chain that is closed
    of_chain: Option<Deletable<u64>>,
    /// Where the chain hears that they are gone
    told: Weak<OwnTold>,
}

impl Job {
    /// The pieces `pieces`, as a chain being written in folder `dir` handed them out.
    pub(crate) fn new(dir: PathBuf, pieces: Deletable<u64>, told: Weak<OwnTold>) -> Self {
        let seqs = pieces.pieces().iter().map(|c| c.tape).collect();
        Self { dir, seqs, of_chain: Some(pieces), told }
    }

    /// The pieces `seqs` in folder `dir`, oldest first, which their chain names as removed and could not delete.
    pub(crate) fn of_closed(dir: PathBuf, seqs: Vec<u64>, told: Weak<OwnTold>) -> Self {
        Self { dir, seqs: seqs.into(), of_chain: None, told }
    }
}

#[derive(Default)]
struct Queue {
    new: VecDeque<Job>,
    /// No more come: the thread ends once it tried each
    ends: bool,
    /// The thread ends at once
    stops: bool,
}

struct Shared {
    queue: Mutex<Queue>,
    came: Condvar,
    marks: Marks,
}

/// Deletes the pieces it is given on a thread of its own, started with the first.
pub(crate) struct Deleter {
    shared: Arc<Shared>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Deleter {
    pub(crate) fn new(marks: Marks) -> Self {
        let queue = Mutex::new(marks.lock("deleter.queue"), Queue::default());
        Self {
            shared: Arc::new(Shared { queue, came: Condvar::new(), marks }),
            thread: Mutex::new(marks.lock("deleter.thread"), None),
        }
    }

    /// Delete the pieces of `job`, in its turn.
    pub(crate) fn delete(&self, job: Job) -> Result<(), StoreError> {
        self.shared.queue.held(QUEUE_HELD).new.push_back(job);
        self.shared.came.notify_one();
        let mut thread = self.thread.held("no panic holds the deleting thread's handle");
        if thread.is_none() {
            let shared = Arc::clone(&self.shared);
            let begun = std::thread::Builder::new().name("eventfull-delete".to_owned()).spawn(move || shared.run());
            *thread = Some(begun.map_err(crate::error::io("starting the thread that deletes pieces", std::path::Path::new("")))?);
        }
        Ok(())
    }

    /// Wait until every piece given was deleted or tried.
    pub(crate) fn finish(&self) {
        self.end(|queue| queue.ends = true);
    }

    fn end(&self, say: impl FnOnce(&mut Queue)) {
        say(&mut self.shared.queue.held(QUEUE_HELD));
        self.shared.came.notify_one();
        let thread = self.thread.held("no panic holds the deleting thread's handle").take();
        if let Some(thread) = thread {
            // a panic there deleted nothing that was not to go
            thread.join().ok();
        }
        *self.shared.queue.held(QUEUE_HELD) = Queue::default();
    }
}

impl Drop for Deleter {
    fn drop(&mut self) {
        self.end(|queue| queue.stops = true);
    }
}

const QUEUE_HELD: &str = "no panic holds the pieces to delete";

impl Shared {
    fn run(&self) {
        let mut all: Vec<Job> = Vec::new();
        while let Some(ends) = self.next(&mut all) {
            let tried = std::mem::take(&mut all).into_iter().filter_map(|d| self.try_all(d));
            all = tried.collect();
            if ends {
                return;
            }
        }
    }

    /// Wait for pieces to delete, those given put behind `all`: whether they are the last. None to end at once.
    fn next(&self, all: &mut Vec<Job>) -> Option<bool> {
        let mut queue = self.queue.held(QUEUE_HELD);
        loop {
            if queue.stops {
                return None;
            }
            if !queue.new.is_empty() || queue.ends {
                all.extend(queue.new.drain(..));
                return Some(queue.ends);
            }
            if all.is_empty() {
                queue = self.came.wait(queue).expect(QUEUE_HELD);
            } else {
                let (held, waited) = self.came.wait_timeout(queue, AGAIN_AFTER).expect(QUEUE_HELD);
                queue = held;
                if waited.timed_out() {
                    return Some(false);
                }
            }
        }
    }

    /// Delete the pieces of `job`, up to the first that fails: what is left then, None once all of it is gone.
    fn try_all(&self, mut job: Job) -> Option<Job> {
        let mut tapes = RunTapes::folder(&job.dir, None, self.marks);
        while let Some(seq) = job.seqs.front() {
            if self.queue.held(QUEUE_HELD).stops {
                return Some(job);
            }
            if let Err(e) = tapes.remove(seq) {
                if let Some(told) = job.told.upgrade() {
                    told.not_deleted(job.seqs.iter().copied().collect(), &sink_err(e));
                }
                return Some(job);
            }
            job.seqs.pop_front();
        }
        if let Some(told) = job.told.upgrade() {
            told.all_deleted();
            if let Some(pieces) = job.of_chain {
                told.deleted(pieces.delete_with(|_| Ok::<_, SinkError>(())));
            }
        }
        None
    }
}
