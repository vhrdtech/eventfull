//! A chain walked on by a follower of ww_tape_fs, each block seen to be of the file followed ([ChainWalk]).
//!
//! A [ChainFollower](ww_tape_fs::follow::ChainFollower) tells each error once, loses no block to one, and reads one file as
//! long as it is open. It doesn't look at the path again: on this machine a file renamed over the one followed goes unseen. A
//! caller therefore compares the path's file ([id_at]) with the one it began with, before it takes a block ([Looks]).

use std::io::ErrorKind;
use std::path::Path;

use ww_tape::Cut;
use ww_tape_fs::follow::{ChainWake, Ended, FollowError, Followed};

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
    /// A piece was removed before it was read to its end: the next block is of the first piece there
    Removed,
    /// The walk reads no further, whatever is written: said once, [ChainWalk::is_damaged] from here on
    Stuck,
    /// The file is not the one read before: what was taken is to be read anew, by a new walk
    Replaced,
}

/// Before which blocks a walk looks whether the path still names what it follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Looks {
    /// Each: of a file, which a compact renames another over
    EachBlock,
    /// The first of each piece file: of a folder, which no compact replaces. A piece file stays open while it is read, so only
    /// the next one can be of another folder; the caller looks at the start and end of its read too
    EachPiece,
}

impl Looks {
    /// Those of a walk of a folder, or of a file.
    pub(crate) fn of(is_folder: bool) -> Self {
        if is_folder { Self::EachPiece } else { Self::EachBlock }
    }
}

/// A [FollowChain] read block by block.
pub(crate) struct ChainWalk {
    chain: Box<dyn FollowChain>,
    looks: Looks,
    /// The piece of the block looked at last
    looked: Option<u64>,
    /// A block whose file could not be looked at: given again
    again: Option<Followed>,
}

impl ChainWalk {
    /// The walk of `chain`, not begun yet.
    pub(crate) fn new(chain: Box<dyn FollowChain>, looks: Looks) -> Self {
        Self { chain, looks, looked: None, again: None }
    }

    /// The next block there now, or why there is none. `is_replaced` says whether another file is at the path by now, asked as
    /// the walk [Looks]: it opened its files before, so a block let through is of the file followed. After an error of it, or of a read,
    /// the next call goes on with the same block.
    pub(crate) fn next(&mut self, is_replaced: impl FnOnce() -> Result<bool, StoreError>) -> Result<Step, StoreError> {
        let next = match self.again.take() {
            Some(f) => Ok(Some(f)),
            None => self.chain.try_next(),
        };
        match next {
            Ok(Some(f)) if self.looks == Looks::EachPiece && self.looked == Some(f.piece) => Ok(Step::Block(f)),
            Ok(Some(f)) => match is_replaced() {
                Ok(false) => {
                    self.looked = Some(f.piece);
                    Ok(Step::Block(f))
                }
                Ok(true) => Ok(Step::Replaced),
                Err(e) => {
                    self.again = Some(f);
                    Err(e)
                }
            },
            // a replaced file stays one until a new walk begins
            Ok(None) if matches!(self.chain.ended(), Some(Ended::Replaced { .. })) => Ok(Step::Replaced),
            Ok(None) => Ok(Step::End),
            Err(FollowError::Io(e)) => Err(StoreError::read(e)),
            Err(FollowError::Removed { .. }) => Ok(Step::Removed),
            Err(_) => Ok(match self.chain.ended() {
                Some(Ended::Replaced { .. }) => Step::Replaced,
                Some(_) => Step::Stuck,
                None => Step::Passed,
            }),
        }
    }

    /// Whether the walk, which gave every block there now, stopped at bytes that are no good block and that the writer is not
    /// writing.
    pub(crate) fn is_damaged(&self) -> bool {
        match self.chain.ended() {
            Some(Ended::Replaced { .. }) => false,
            Some(_) => true,
            None => self.chain.stopped().is_some_and(|c| !matches!(c, Cut::Truncated { .. })),
        }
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

    use ww_tape::piece::write_close_summary;
    use ww_tape::{BlockBuf, BlockId, DescribeError, SessionTag};

    use super::*;

    /// A chain that gives what it is told to, then nothing more.
    struct Told {
        steps: VecDeque<Result<Option<Followed>, FollowError>>,
        ended: Option<Ended>,
    }

    impl FollowChain for Told {
        fn try_next(&mut self) -> Result<Option<Followed>, FollowError> {
            let step = self.steps.pop_front().unwrap_or(Ok(None));
            match &step {
                Err(FollowError::RunTooLong { offset }) => self.ended = Some(Ended::RunTooLong { offset: *offset }),
                Err(FollowError::Replaced { piece }) => self.ended = Some(Ended::Replaced { piece: *piece }),
                _ => {}
            }
            step
        }

        fn stopped(&self) -> Option<Cut> {
            None
        }

        fn ended(&self) -> Option<Ended> {
            self.ended
        }

        fn is_closed(&self) -> bool {
            false
        }

        fn wake(&self) -> Box<dyn ChainWake> {
            unreachable!("no test waits")
        }
    }

    fn walk(steps: impl IntoIterator<Item = Result<Option<Followed>, FollowError>>) -> ChainWalk {
        ChainWalk::new(Box::new(Told { steps: steps.into_iter().collect(), ended: None }), Looks::EachBlock)
    }

    fn step(w: &mut ChainWalk) -> Result<Step, StoreError> {
        w.next(|| Ok(false))
    }

    #[test]
    fn a_walk_that_ended_is_damaged() {
        let mut w = walk([Err(FollowError::RunTooLong { offset: 8 })]);
        assert!(!w.is_damaged());
        assert!(matches!(step(&mut w), Ok(Step::Stuck)));
        assert!(w.is_damaged());
        assert!(matches!(step(&mut w), Ok(Step::End)), "said once");
        assert!(w.is_damaged());
    }

    #[test]
    fn a_walk_goes_on_after_an_error_of_one_block() {
        let error = FollowError::Definitions { offset: 0, error: DescribeError::Unknown };
        let mut w = walk([
            Err(error),
            Err(FollowError::Removed { piece: 3 }),
            Err(FollowError::Io(ErrorKind::Other.into())),
        ]);
        assert!(matches!(step(&mut w), Ok(Step::Passed)));
        assert!(matches!(step(&mut w), Ok(Step::Removed)));
        assert!(step(&mut w).is_err());
        assert!(matches!(step(&mut w), Ok(Step::End)));
        assert!(!w.is_damaged());
    }

    #[test]
    fn a_replaced_file_is_never_passed_over() {
        let mut w = walk([Err(FollowError::Replaced { piece: 0 })]);
        for _ in 0..3 {
            assert!(matches!(step(&mut w), Ok(Step::Replaced)));
        }
        assert!(!w.is_damaged(), "the file there now is another one");
    }

    #[test]
    fn a_block_whose_file_is_not_known_is_given_again() {
        let block = BlockBuf::new(write_close_summary(b"any", BlockId { session: SessionTag::from_u32(1), seq: 0 }).expect("short"))
            .expect("a block");
        let mut w = walk([Ok(Some(Followed { piece: 0, offset: 8, block }))]);
        assert!(w.next(|| Err(StoreError::read(std::io::Error::from(ErrorKind::Other)))).is_err());
        assert!(matches!(step(&mut w), Ok(Step::Block(f)) if f.offset == 8));
        assert!(matches!(step(&mut w), Ok(Step::End)));
    }

    /// A folder is looked at once per piece, a file at each block; a look that failed or found another is made again.
    #[test]
    fn a_folder_is_looked_at_once_per_piece() {
        let steps = || {
            [0, 0, 0, 1, 1].map(|piece| {
                let id = BlockId { session: SessionTag::from_u32(1), seq: 0 };
                let block = BlockBuf::new(write_close_summary(b"any", id).expect("short")).expect("a block");
                Ok(Some(Followed { piece, offset: 8, block }))
            })
        };
        for (looks, expected) in [(Looks::EachPiece, 2), (Looks::EachBlock, 5)] {
            let mut w = walk(steps());
            w.looks = looks;
            let mut looked = 0;
            assert!(w.next(|| Err(StoreError::read(std::io::Error::from(ErrorKind::Other)))).is_err());
            for _ in 0..5 {
                let step = w.next(|| {
                    looked += 1;
                    Ok(false)
                });
                assert!(matches!(step, Ok(Step::Block(_))));
            }
            assert_eq!(looked, expected, "{looks:?}");
        }
        let mut w = walk(steps());
        w.looks = Looks::EachPiece;
        for _ in 0..3 {
            assert!(matches!(step(&mut w), Ok(Step::Block(_))));
        }
        assert!(matches!(w.next(|| Ok(true)), Ok(Step::Replaced)), "before a block of the next piece");
    }
}
