//! What a power failure left of a track's folder of piece files, for a writer that is to go on in it (CORE-277).

use std::path::Path;

use ww_tape::{ByteSource as _, TapeReader};
use ww_tape_fs::FileSource;

use crate::error::{StoreError, fs_err, io, sink_err};
use crate::sink::{Doing, noted};

/// What a piece file holds, for a writer that is to go on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Piece {
    /// The chain goes on in the piece after it
    Cut,
    /// It ends before its close
    Open,
    /// Nothing, not even whose it is
    Headless,
}

impl Piece {
    fn of(path: &Path) -> Result<Self, StoreError> {
        let file = FileSource::open(path).map_err(fs_err)?;
        let size = file.size().map_err(fs_err)?;
        let mut start = vec![0; usize::try_from(size.min(HEAD_BYTES)).expect("a small size fits")];
        file.read_at(0, &mut start).map_err(fs_err)?;
        // what the disk never got reads as zeros
        if start.iter().all(|b| *b == 0) {
            return Ok(Self::Headless);
        }
        let tape = TapeReader::open(&file).map_err(StoreError::read)?;
        let Some(piece) = tape.pieces().first() else {
            return Ok(Self::Headless);
        };
        if piece.start == 0 && piece.is_closed() && piece.close.as_ref().is_some_and(|(close, _)| close.next.is_some()) {
            return Ok(Self::Cut);
        }
        let has_head = tape.head(0).map_err(StoreError::read)?.head.is_some();
        Ok(if has_head { Self::Open } else { Self::Headless })
    }
}

/// Bytes at the start of a piece file that are looked at for whether the disk has any.
const HEAD_BYTES: u64 = 4096;

/// What a power failure left unreadable at the end of a folder keeps its bytes under its name with this behind it.
const ASIDE: &str = "lost";

/// The number of the first piece that a writer of the chain in folder `dir` goes on from.
///
/// The files of a folder are synced after their writer went on ([crate::syncs]), so a power failure may leave a piece torn with
/// whole ones after it. A chain is written on in its first piece without an end: it is to begin behind the last such one, or the
/// pieces after that would be forgotten. What lies before reads as it is.
///
/// Files at the end that hold nothing a reader knows stand in the way of the next pieces and are put aside; an empty one goes. The
/// first after a piece that names it stays, which the chain makes again.
pub(super) fn first_to_write_on(dir: &Path) -> Result<u64, StoreError> {
    let files = ww_tape_fs::chain::piece_files(dir).map_err(fs_err)?;
    let found = files.iter().map(|f| Ok((f.seq, Piece::of(&f.path)?))).collect::<Result<Vec<_>, StoreError>>()?;
    let Some(last) = found.iter().rposition(|(_, p)| *p != Piece::Headless) else {
        return Ok(0);
    };
    let (good, behind) = found.split_at(last + 1);
    for (seq, _) in behind {
        if good.last() != Some(&(seq - 1, Piece::Cut)) {
            put_aside(&dir.join(ww_tape_fs::piece_name(*seq)))?;
        }
    }
    // the last piece may have no end: it is the one being written
    let mut after_torn = good.iter().zip(good.iter().skip(1)).rev();
    Ok(after_torn.find(|((_, p), _)| *p != Piece::Cut).map_or(0, |(_, (next, _))| *next))
}

fn put_aside(path: &Path) -> Result<(), StoreError> {
    let is_empty = std::fs::metadata(path).map_err(io("reading a piece's length", path))?.len() == 0;
    if is_empty {
        noted(path, Doing::Remove).map_err(sink_err)?;
        std::fs::remove_file(path).map_err(io("removing an empty piece", path))
    } else {
        let to = path.with_added_extension(ASIDE);
        noted(path, Doing::Rename(&to)).map_err(sink_err)?;
        std::fs::rename(path, &to).map_err(io("putting a lost piece aside", path))
    }
}
