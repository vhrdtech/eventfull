//! The bytes of a file that are no good block, as a walk over its blocks meets them, and whether data was lost there.
//!
//! A block states its writer's count of blocks, so the good ones around a gap tell how many of data are missing between
//! them. Puts are not counted: definitions and items may be lost where none is missing. A gap is spare only when the
//! lengths of the indexes and closes in it fill it ([is_structure]), or when the piece's lists, all that cover it whole,
//! name no block there ([Structure::unlisted]): the check calls it repairable, and a compact, which makes all of these
//! itself, passes it over.

use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use ww_tape::piece::{APPEND_HEAD_LEN, TAIL_LEN, Tail};
use ww_tape::{Block, BlockCount, BlockKind, ByteSource, FileError, HEADER_LEN, MAGIC, MAX_BLOCK_LEN};

use crate::StoreError;
use crate::read::{Damage, source_err};
use crate::sources::OpenFiles;

/// A gap between two good blocks.
#[derive(Debug)]
pub(crate) struct Gap {
    /// What the first bytes of it are
    pub why: FileError,
    pub at: Range<u64>,
    /// The blocks of data missing there; None where that can't be told
    blocks: Option<u64>,
}

/// The gaps of one file, met block after block.
#[derive(Debug, Default)]
pub(crate) struct Gaps {
    before: Option<BlockCount>,
    open: Option<(FileError, Range<u64>)>,
}

impl Gaps {
    /// Bytes that are no good block were met.
    pub fn bad(&mut self, why: FileError) {
        let at = place_of(&why);
        match &mut self.open {
            Some((_, open)) => open.end = open.end.max(at.end),
            None => self.open = Some((why, at)),
        }
    }

    /// The good block `block` was met: the gap that ends there, if one does.
    pub fn good(&mut self, block: &Block<'_>) -> Option<Gap> {
        let count = BlockCount::of(block);
        let before = self.before.replace(count);
        let (why, at) = self.open.take()?;
        Some(Gap { why, at, blocks: before.and_then(|b| b.missing_to(&count)) })
    }

    /// The gap no good block came after: the file's end.
    pub fn end(self) -> Option<FileError> {
        self.open.map(|(why, _)| why)
    }
}

/// The indexes of a project's files and where their pieces lie.
#[derive(Default)]
pub(crate) struct Structure {
    /// The files, by their place, and what opens them
    pub files: Option<(Arc<OpenFiles>, Vec<PathBuf>)>,
    /// The indexes that don't read, no data lost with them
    pub indexes: Vec<Damage>,
    /// The stretches of closed pieces that no list names a block in, where every list that covers them reads: indexes and
    /// closes alone lie there. A writer that went on after a close lists all it wrote since, so a list tells this of an
    /// index and the close, tail and append head behind it, all lost at once
    pub unlisted: Vec<Damage>,
    /// Each piece's bytes
    pub pieces: Vec<Damage>,
}

impl Structure {
    /// Whether `gap` of the file of place `file` held nothing a copy of the file needs: it lies in one piece, behind its
    /// head, no block of data is missing, and indexes and closes fill it, by their lengths or by the piece's lists.
    pub fn is_spare(&self, file: usize, gap: &Gap) -> Result<bool, StoreError> {
        let at = Damage::new(file, gap.at.start, gap.at.end.saturating_sub(gap.at.start));
        let Some((open, paths)) = &self.files else { return Ok(false) };
        let Some(path) = paths.get(file) else { return Ok(false) };
        if gap.blocks != Some(0) || !self.pieces.iter().any(|p| p.offset < at.offset && p.holds(&at)) {
            return Ok(false);
        }
        if self.unlisted.iter().any(|u| u.holds(&at)) {
            return Ok(true);
        }
        is_structure(&*open.get(path)?, gap.at.clone())
    }

    /// Whether `gap` of the file of place `file` holds bytes of an index a reader does without.
    pub fn meets_index(&self, file: usize, gap: &Gap) -> bool {
        let at = Damage::new(file, gap.at.start, gap.at.end.saturating_sub(gap.at.start));
        self.indexes.iter().any(|i| i.meets(&at))
    }
}

/// Whether indexes and closes fill the bytes `gap` of `src`, which start where a block ends: each by the length its header
/// states, or a close by the tail right after the gap.
pub(crate) fn is_structure<S: ByteSource + ?Sized>(src: &S, gap: Range<u64>) -> Result<bool, StoreError>
where
    S::Error: core::fmt::Debug + Send + Sync + 'static,
{
    let gap = before_read_end(src, gap)?;
    let mut at = gap.start;
    while gap.end.saturating_sub(at) >= HEADER_LEN as u64 {
        let mut header = [0; HEADER_LEN];
        src.read_at(at, &mut header).map_err(source_err)?;
        let kind = header.get(5).map(|k| BlockKind::from_u8(*k));
        let is_listing = matches!(kind, Some(BlockKind::Index | BlockKind::Close | BlockKind::CloseSummary));
        let Some(len) = ww_tape::block_len(&header).ok().filter(|_| header.starts_with(&MAGIC) && is_listing) else {
            return is_close(src, at..gap.end);
        };
        at = at.saturating_add(len as u64);
    }
    Ok(at == gap.end)
}

/// `gap` of `src` without the append head and the tail before it that end it and read: a list tells of a lost close with
/// them, once a writer went on behind it.
fn before_read_end<S: ByteSource + ?Sized>(src: &S, mut gap: Range<u64>) -> Result<Range<u64>, StoreError>
where
    S::Error: core::fmt::Debug + Send + Sync + 'static,
{
    for (kind, len) in [(BlockKind::AppendHead, APPEND_HEAD_LEN), (BlockKind::Tail, TAIL_LEN)] {
        let Some(at) = gap.end.checked_sub(len as u64).filter(|at| *at >= gap.start) else {
            break;
        };
        let mut block = vec![0; len];
        src.read_at(at, &mut block).map_err(source_err)?;
        if Block::read(&block).is_ok_and(|b| b.kind == kind) {
            gap.end = at;
        }
    }
    Ok(gap)
}

/// Whether a tail right after the bytes `at` of `src` names them as its close.
fn is_close<S: ByteSource + ?Sized>(src: &S, at: Range<u64>) -> Result<bool, StoreError>
where
    S::Error: core::fmt::Debug + Send + Sync + 'static,
{
    if src.size().map_err(source_err)?.saturating_sub(at.end) < TAIL_LEN as u64 {
        return Ok(false);
    }
    let mut tail = [0; TAIL_LEN];
    src.read_at(at.end, &mut tail).map_err(source_err)?;
    Ok(Tail::read(&tail).is_ok_and(|t| at.end - at.start == u64::from(t.close_len)))
}

/// The index and the close at the end of `src` that don't read, where their tail does: the bytes from `end`, up to which
/// blocks were read, to that tail. None unless indexes and closes fill them and no block of data is missing since `last`,
/// the block that ends there: a torn end tells neither.
pub(crate) fn lost_end<S: ByteSource + ?Sized>(src: &S, last: Range<u64>, end: u64) -> Result<Option<Range<u64>>, StoreError>
where
    S::Error: core::fmt::Debug + Send + Sync + 'static,
{
    let size = src.size().map_err(source_err)?;
    let Some(gap) = size.checked_sub(TAIL_LEN as u64).map(|tail| end..tail).filter(|g| !g.is_empty()) else {
        return Ok(None);
    };
    let mut tail = [0; TAIL_LEN];
    src.read_at(gap.end, &mut tail).map_err(source_err)?;
    let Some(count) = Block::read(&tail).ok().filter(|b| b.kind == BlockKind::Tail).map(|b| BlockCount::of(&b)) else {
        return Ok(None);
    };
    let Some(len) = usize::try_from(last.end.saturating_sub(last.start)).ok().filter(|len| *len <= MAX_BLOCK_LEN) else {
        return Ok(None);
    };
    let mut before = vec![0; len];
    src.read_at(last.start, &mut before).map_err(source_err)?;
    let missing = Block::read(&before).ok().and_then(|b| BlockCount::of(&b).missing_to(&count));
    Ok((missing == Some(0) && is_structure(src, gap.clone())?).then_some(gap))
}

/// The bytes of its file that `e` is about; empty where it names none.
fn place_of(e: &FileError) -> Range<u64> {
    let (at, len) = match e {
        FileError::Bad { offset, skipped, .. } => (*offset, *skipped),
        FileError::Truncated { offset, len } | FileError::Gap { offset, len, .. } => (*offset, *len),
        FileError::Cut { offset, .. } => (*offset, 0),
        _ => (0, 0),
    };
    at..at.saturating_add(len)
}
