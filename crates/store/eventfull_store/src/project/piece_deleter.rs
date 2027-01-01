//! The thread that deletes the piece files a keep rule let go of (CORE-277), so that no thread that writes samples waits for it.
//!
//! A chain hands its pieces over once the close that names them is on the disk ([Chain::take_deletable]). They are deleted
//! oldest first, as a resume knows a piece a crash left by the pieces after it. Of pieces whose delete fails (a file that another
//! program holds open on Windows) those after it in the folder wait too, whenever they came, and all are tried again with the next
//! ones and every [AGAIN_AFTER].
//!
//! Nothing is lost with the thread: pieces named and not deleted are found by the next open to write.
//!
//! [Chain::take_deletable]: crate::chain::Chain::take_deletable

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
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
    /// Those that wait to be tried again; of one folder in order
    failed: VecDeque<Job>,
    /// The folder whose pieces are deleted now, and whether the thread lets go of them
    trying: Option<(PathBuf, bool)>,
    /// No more come: the thread ends once it tried each
    ends: bool,
    /// The thread ends at once
    stops: bool,
}

impl Queue {
    /// Try each that failed again, before those that came later.
    fn try_again(&mut self) {
        let new = std::mem::take(&mut self.new);
        self.new = std::mem::take(&mut self.failed);
        self.new.extend(new);
    }

    /// `job` failed, as `why` says: it waits, and those of its folder behind it.
    fn failed(&mut self, job: Job, why: &Arc<str>) {
        let (behind, new) = std::mem::take(&mut self.new).into_iter().partition(|j| j.dir == job.dir);
        self.new = new;
        let behind: VecDeque<Job> = behind;
        for j in [job].into_iter().chain(behind) {
            if let Some(told) = j.told.upgrade() {
                told.not_deleted(j.seqs.iter().copied(), why);
            }
            self.failed.push_back(j);
        }
    }
}

struct Shared {
    queue: Mutex<Queue>,
    /// Something changed for the thread, or for who waits for it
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
        {
            let mut queue = self.shared.queue.held(QUEUE_HELD);
            queue.new.push_back(job);
            queue.try_again();
        }
        self.shared.came.notify_all();
        let mut thread = self.thread.held("no panic holds the deleting thread's handle");
        if thread.is_none() {
            let shared = Arc::clone(&self.shared);
            let begun = std::thread::Builder::new().name("eventfull-delete".to_owned()).spawn(move || shared.run());
            *thread = Some(begun.map_err(crate::error::io("starting the thread that deletes pieces", std::path::Path::new("")))?);
        }
        Ok(())
    }

    /// Delete nothing more in folder `dir`: what was given of it is forgotten, and none of it goes from here on.
    pub(crate) fn take_back(&self, dir: &Path) {
        let mut queue = self.shared.queue.held(QUEUE_HELD);
        let Queue { new, failed, .. } = &mut *queue;
        new.retain(|j| j.dir != dir);
        failed.retain(|j| j.dir != dir);
        while let Some((_, lets_go)) = queue.trying.as_mut().filter(|(trying, _)| trying == dir) {
            *lets_go = true;
            queue = self.shared.came.wait(queue).expect(QUEUE_HELD);
        }
    }

    /// Wait until every piece given was deleted or tried.
    pub(crate) fn finish(&self) {
        self.end(|queue| {
            queue.try_again();
            queue.ends = true;
        });
    }

    fn end(&self, say: impl FnOnce(&mut Queue)) {
        say(&mut self.shared.queue.held(QUEUE_HELD));
        self.shared.came.notify_all();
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
        while let Some(job) = self.next() {
            let tried = self.try_all(job);
            let mut queue = self.queue.held(QUEUE_HELD);
            let lets_go = queue.trying.take().is_none_or(|(_, lets_go)| lets_go);
            if let Some((job, why)) = tried.filter(|_| !lets_go) {
                queue.failed(job, &why);
            }
            drop(queue);
            self.came.notify_all();
        }
    }

    /// Wait for pieces to delete. None to end.
    fn next(&self) -> Option<Job> {
        let mut queue = self.queue.held(QUEUE_HELD);
        loop {
            if queue.stops {
                return None;
            }
            if let Some(job) = queue.new.pop_front() {
                queue.trying = Some((job.dir.clone(), false));
                return Some(job);
            }
            if queue.ends {
                return None;
            }
            if queue.failed.is_empty() {
                queue = self.came.wait(queue).expect(QUEUE_HELD);
            } else {
                let (held, waited) = self.came.wait_timeout(queue, AGAIN_AFTER).expect(QUEUE_HELD);
                queue = held;
                if waited.timed_out() {
                    queue.try_again();
                }
            }
        }
    }

    /// Whether the pieces being deleted are to stay.
    fn is_to_stop(&self) -> bool {
        let queue = self.queue.held(QUEUE_HELD);
        queue.stops || queue.trying.as_ref().is_some_and(|(_, lets_go)| *lets_go)
    }

    /// Delete the pieces of `job`, up to the first that fails: what is left then and why, None once it is through or is to stop.
    fn try_all(&self, mut job: Job) -> Option<(Job, Arc<str>)> {
        let mut tapes = RunTapes::track_folder(&job.dir, 0, self.marks);
        while let Some(seq) = job.seqs.front().copied() {
            if self.is_to_stop() {
                return None;
            }
            if let Err(e) = tapes.remove(&seq) {
                return Some((job, crate::error::with_causes(&sink_err(e)).into()));
            }
            if let Some(told) = job.told.upgrade() {
                told.is_deleted(seq);
            }
            job.seqs.pop_front();
        }
        if let Some((told, pieces)) = job.told.upgrade().zip(job.of_chain) {
            told.deleted(pieces.delete_with(|_| Ok::<_, SinkError>(())));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder with pieces `0..count`; that of each of `stuck` can't be deleted, as it is a folder.
    fn folder(count: u64, stuck: &[u64]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("scratch");
        for seq in 0..count {
            let path = dir.path().join(ww_tape_fs::piece_name(seq));
            if stuck.contains(&seq) {
                std::fs::create_dir(path).expect("a folder");
            } else {
                std::fs::write(path, b"a piece").expect("a file");
            }
        }
        dir
    }

    fn there(dir: &tempfile::TempDir) -> usize {
        std::fs::read_dir(dir.path()).expect("the folder").count()
    }

    fn delete(deleter: &Deleter, dir: &tempfile::TempDir, seqs: impl IntoIterator<Item = u64>, told: &Arc<OwnTold>) {
        let job = Job::of_closed(dir.path().to_path_buf(), seqs.into_iter().collect(), Arc::downgrade(told));
        deleter.delete(job).expect("the thread began");
    }

    /// Pieces that came behind one that can't be deleted wait for it, and no later try of others makes them forgotten.
    #[test]
    fn what_no_try_deleted_stays_told() {
        let dir = folder(6, &[1]);
        let told = OwnTold::for_test();
        let deleter = Deleter::new(Marks::default());
        delete(&deleter, &dir, [0, 1, 2], &told);
        delete(&deleter, &dir, [3, 4], &told);
        deleter.finish();
        let left = told.undeleted().expect("told");
        assert_eq!(left.pieces, [1, 2, 3, 4], "{left:?}");
        assert!(!left.why.is_empty(), "with why");
        assert_eq!(there(&dir), 5, "the first went");
        std::fs::remove_dir(dir.path().join(ww_tape_fs::piece_name(1))).expect("removed");
        std::fs::write(dir.path().join(ww_tape_fs::piece_name(1)), b"a piece").expect("a file");
        delete(&deleter, &dir, [1, 2], &told);
        deleter.finish();
        assert_eq!(told.undeleted().map(|u| u.pieces), Some(vec![3, 4]), "those deleted are told no more");
    }

    /// A chain that is read again keeps its pieces until its reader names them anew; those of other folders go.
    #[test]
    fn nothing_taken_back_is_deleted() {
        let (stuck, other) = (folder(3, &[0]), folder(3, &[]));
        let told = OwnTold::for_test();
        let deleter = Deleter::new(Marks::default());
        delete(&deleter, &stuck, [0, 1, 2], &told);
        deleter.take_back(stuck.path());
        std::fs::remove_dir(stuck.path().join(ww_tape_fs::piece_name(0))).expect("removed");
        delete(&deleter, &other, [0, 1, 2], &told);
        deleter.finish();
        assert_eq!((there(&stuck), there(&other)), (2, 0));
    }

    /// A copy a person made of a piece, with a label, is not taken for it.
    #[test]
    fn a_labelled_copy_is_not_deleted_in_its_place() {
        let dir = folder(2, &[]);
        let copy = dir.path().join(ww_tape_fs::chain::piece_name_labelled(0, Some("copy")));
        std::fs::write(&copy, b"a copy").expect("a file");
        let told = OwnTold::for_test();
        let deleter = Deleter::new(Marks::default());
        delete(&deleter, &dir, [0, 1], &told);
        deleter.finish();
        assert!(copy.exists(), "the copy stays");
        assert_eq!(there(&dir), 1, "the piece went");
    }
}
