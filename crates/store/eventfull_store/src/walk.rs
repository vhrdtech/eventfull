//! A chain walked on by a follower of ww_tape_fs, every error of it told once ([ChainWalk]).
//!
//! A [ChainFollower](ww_tape_fs::follow::ChainFollower) gives some errors again at every call: a caller that takes each for one block
//! passed over never ends. It also opens a file by its path more than once: for the walk, and again for the blocks it held
//! back. [ChainWalk::next] therefore says what an error means for the walk, and [id_at] which file a path names, for a
//! caller that sees that all it takes is of one file.

use std::io::ErrorKind;
use std::path::Path;

use ww_tape::Cut;
use ww_tape_fs::follow::{ChainWake, FollowError, Followed};

use crate::error::StoreError;
use crate::files::{FileId, FollowChain, StoreFiles};

/// How often one call begins a file anew that is replaced while it reads it. A file replaced more often is replaced
/// faster than it is read: the next call goes on.
pub(crate) const ANEW_MAX: u32 = 4;

/// What [ChainWalk::next] found.
#[derive(Debug)]
pub(crate) enum Step {
    /// The next block
    Block(Followed),
    /// No further block is there now
    End,
    /// A block that doesn't hold together with those before: it is handed out next
    Passed,
    /// The walk reads no further, whatever is written: [ChainWalk::is_damaged] from here on. Whether the call before did not
    /// say so
    Stuck { is_new: bool },
    /// The file is not the one read before, or a read failed that may have lost a block: what was taken is to be read anew, by
    /// a new walk
    Replaced,
}

/// A [FollowChain] read block by block.
pub(crate) struct ChainWalk {
    chain: Box<dyn FollowChain>,
    /// An error that passes with the block after it was given, and no block since
    passed: bool,
    /// The walk can't go on, as was said
    stuck: bool,
    /// A block may be lost: this walk gives no further one
    lost: bool,
}

impl ChainWalk {
    /// The walk of `chain`, not begun yet.
    pub(crate) fn new(chain: Box<dyn FollowChain>) -> Self {
        Self { chain, passed: false, stuck: false, lost: false }
    }

    /// Give no further block: the last one handed out was not taken.
    pub(crate) fn lose(&mut self) {
        self.lost = true;
    }

    /// The next block there now, or why there is none. An error is a read that failed: the next call
    /// tries again where the bytes may still come, and says [Step::Replaced] after any other, as ww_tape_fs drops a block held
    /// back that it can't read again and says nothing of it.
    pub(crate) fn next(&mut self) -> Result<Step, StoreError> {
        if self.lost {
            return Ok(Step::Replaced);
        }
        let next = self.chain.try_next();
        if next.is_ok() {
            (self.passed, self.stuck) = (false, false);
        }
        match next {
            Ok(Some(f)) => Ok(Step::Block(f)),
            Ok(None) => Ok(Step::End),
            Err(FollowError::Io(e)) => {
                self.lost = !matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::NotConnected);
                Err(StoreError::read(e))
            }
            Err(FollowError::Replaced { .. }) => Ok(Step::Replaced),
            // the same again without a block between: the walk stands
            Err(FollowError::Definitions { .. } | FollowError::Track { .. }) if !self.passed => {
                self.passed = true;
                Ok(Step::Passed)
            }
            // a run of blocks that is too long, and any error a later ww_tape_fs adds
            Err(_) => {
                let is_new = !std::mem::replace(&mut self.stuck, true);
                Ok(Step::Stuck { is_new })
            }
        }
    }

    /// Whether the walk stopped at bytes that are no good block and that the writer is not writing.
    pub(crate) fn is_damaged(&self) -> bool {
        self.stuck || self.chain.stopped().is_some_and(|c| !matches!(c, Cut::Truncated { .. }))
    }

    /// Whether the chain is closed.
    pub(crate) fn is_closed(&self) -> bool {
        self.chain.is_closed()
    }

    /// A wait for the files to change, without the walk.
    pub(crate) fn wake(&self) -> Box<dyn ChainWake> {
        self.chain.wake()
    }
}

/// The identity of the file at `path` of `files` now; None where none is there, or files have none.
pub(crate) fn id_at(files: &dyn StoreFiles, path: &Path) -> Result<Option<FileId>, StoreError> {
    match files.stat(path) {
        Ok(stat) => Ok(stat.id),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(crate::error::io("looking at", path)(e)),
    }
}

/// Whether another file is at `path` of `files` than the one of `identity`; never where files have none, and not where none
/// is there now.
pub(crate) fn is_replaced(files: &dyn StoreFiles, path: &Path, identity: Option<FileId>) -> Result<bool, StoreError> {
    let Some(was) = identity else { return Ok(false) };
    Ok(id_at(files, path)?.is_some_and(|now| now != was))
}

/// Why a file that was replaced [ANEW_MAX] times in one call was not read.
pub(crate) fn replaced_too_often() -> StoreError {
    StoreError::read(FollowError::Replaced { piece: 0 })
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use ww_tape::DescribeError;

    use super::*;

    /// A chain that gives what it is told to, then its last error at every call.
    struct Told {
        first: VecDeque<Result<Option<Followed>, FollowError>>,
        then: fn() -> FollowError,
    }

    impl FollowChain for Told {
        fn try_next(&mut self) -> Result<Option<Followed>, FollowError> {
            self.first.pop_front().unwrap_or_else(|| Err((self.then)()))
        }

        fn stopped(&self) -> Option<Cut> {
            None
        }

        fn is_closed(&self) -> bool {
            false
        }

        fn wake(&self) -> Box<dyn ChainWake> {
            unreachable!("no test waits")
        }
    }

    fn walk(first: Vec<Result<Option<Followed>, FollowError>>, then: fn() -> FollowError) -> ChainWalk {
        ChainWalk::new(Box::new(Told { first: first.into(), then }))
    }

    fn definitions() -> FollowError {
        FollowError::Definitions { offset: 0, error: DescribeError::Unknown }
    }

    #[test]
    fn an_error_that_comes_again_is_told_once() {
        let mut w = walk(Vec::new(), || FollowError::RunTooLong { offset: 8 });
        assert!(matches!(w.next(), Ok(Step::Stuck { is_new: true })));
        assert!(w.is_damaged());
        assert!(matches!(w.next(), Ok(Step::Stuck { is_new: false })), "the same place");
        let mut w = walk(Vec::new(), definitions);
        assert!(matches!(w.next(), Ok(Step::Passed)), "its block comes next");
        assert!(matches!(w.next(), Ok(Step::Stuck { is_new: true })), "it did not");
        assert!(matches!(w.next(), Ok(Step::Stuck { is_new: false })), "never one more block passed over");
    }

    #[test]
    fn a_walk_that_can_go_on_is_damaged_no_more() {
        let mut w = walk(vec![Err(FollowError::RunTooLong { offset: 8 }), Ok(None)], definitions);
        assert!(matches!(w.next(), Ok(Step::Stuck { is_new: true })));
        assert!(matches!(w.next(), Ok(Step::End)));
        assert!(!w.is_damaged());
    }

    #[test]
    fn a_walk_goes_on_after_a_failed_read_only_where_the_bytes_may_come() {
        let failed = |kind: ErrorKind| Err(FollowError::Io(kind.into()));
        let mut w = walk(vec![failed(ErrorKind::TimedOut), Ok(None), failed(ErrorKind::Other), Ok(None)], definitions);
        assert!(w.next().is_err());
        assert!(matches!(w.next(), Ok(Step::End)));
        assert!(w.next().is_err());
        assert!(matches!(w.next(), Ok(Step::Replaced)), "a block may be lost");
    }

    #[test]
    fn a_replaced_file_is_never_passed_over() {
        let mut w = walk(Vec::new(), || FollowError::Replaced { piece: 0 });
        for _ in 0..3 {
            assert!(matches!(w.next(), Ok(Step::Replaced)));
        }
    }
}
