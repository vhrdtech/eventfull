//! The bytes of a piece file kept while an open reads it, so each place is read once (CORE-225).
//!
//! An open goes over a project file several times: its index, the definitions in force, whose each block of records
//! is, the entries. Without a hold each of these is a read of the file per block, scattered over it, and there are
//! several blocks per run. While a [Hold] of the file lives ([PieceFile::hold]), the blocks a pass is about to visit
//! are read first, in file order and neighbours together ([PieceFile::read_ahead]), and kept until the last hold is
//! dropped; any other short read is served from windows of the file, the last [WINDOWS_MAX] of them kept. A read longer than
//! a window, of the block of a bundle of types say, is kept like a block read ahead, up to [AHEAD_READ_MAX].
//!
//! The bytes are those of the file when they were read. A hold is kept only while what it read is the file as it is:
//! a caller whose file changed since drops its hold and takes a new one.
//!
//! [PieceFile::hold]: crate::sources::PieceFile::hold
//! [PieceFile::read_ahead]: crate::sources::PieceFile::read_ahead

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::Range;
use std::sync::Arc;

use crate::sources::PieceFile;

/// Bytes of a window: a read no longer is served from the windows it lies in. Blocks closer together than this are
/// read ahead in one read.
pub(crate) const WINDOW: u64 = 64 << 10;

/// Windows kept at most, the one read longest ago let go first: 4 MiB.
pub(crate) const WINDOWS_MAX: usize = 64;

/// Bytes read ahead in one read at most, unless one block is longer.
pub(crate) const AHEAD_READ_MAX: u64 = 1 << 20;

/// Bytes of blocks read ahead and kept at most: a block past it is read when it is asked for.
pub(crate) const AHEAD_KEPT_MAX: u64 = 128 << 20;

/// The bytes kept of one file, empty while no [Hold] lives.
#[derive(Debug, Default)]
pub(crate) struct HeldBytes {
    holds: usize,
    /// Blocks read ahead, by offset
    blocks: BTreeMap<u64, Arc<[u8]>>,
    blocks_len: u64,
    /// Windows by offset, a multiple of [WINDOW]; the one read last at the back
    windows: VecDeque<(u64, Arc<[u8]>)>,
}

impl HeldBytes {
    pub(crate) fn add_hold(&mut self) {
        self.holds += 1;
    }

    /// One hold less; the bytes to free once the last is gone.
    fn drop_hold(&mut self) -> Option<Self> {
        self.holds -= 1;
        (self.holds == 0).then(|| core::mem::take(self))
    }

    pub(crate) fn is_on(&self) -> bool {
        self.holds > 0
    }

    /// Fill `buf` with the bytes at `offset` when a block read ahead holds them.
    pub(crate) fn copy_block(&self, offset: u64, buf: &mut [u8]) -> bool {
        self.blocks.range(..=offset).next_back().is_some_and(|(at, bytes)| copy(bytes, offset - at, buf))
    }

    /// Fill `buf` with the bytes at `offset` when window `at` holds them.
    pub(crate) fn copy_window(&self, at: u64, offset: u64, buf: &mut [u8]) -> bool {
        self.windows
            .iter()
            .rev()
            .find(|(w, _)| *w == at)
            .is_some_and(|(w, bytes)| copy(bytes, offset - w, buf))
    }

    /// Fill `buf` with the bytes at `offset` when the windows it lies in are all kept.
    pub(crate) fn copy_windows(&self, offset: u64, buf: &mut [u8]) -> bool {
        let mut done = 0;
        while let Some(rest) = buf.get_mut(done..).filter(|r| !r.is_empty()) {
            let at = offset + done as u64;
            let window = at - at % WINDOW;
            let len = usize::try_from(window + WINDOW - at).map_or(rest.len(), |n| n.min(rest.len()));
            if !self.copy_window(window, at, rest.split_at_mut(len).0) {
                return false;
            }
            done += len;
        }
        true
    }

    /// Keep window `at`, in place of an older read of it.
    pub(crate) fn keep_window(&mut self, at: u64, bytes: Arc<[u8]>) {
        if !self.is_on() {
            return;
        }
        self.windows.retain(|(w, _)| *w != at);
        while self.windows.len() >= WINDOWS_MAX {
            self.windows.pop_front();
        }
        self.windows.push_back((at, bytes));
    }

    /// Of `blocks`, those to read ahead, in file order: not kept yet, inside a file of `size` bytes, and no more than
    /// may still be kept.
    pub(crate) fn missing(&self, mut blocks: Vec<Range<u64>>, size: u64) -> Vec<Range<u64>> {
        blocks.sort_unstable_by_key(|b| (b.start, b.end));
        blocks.dedup();
        let mut room = AHEAD_KEPT_MAX.saturating_sub(self.blocks_len);
        blocks.retain(|b| {
            let len = b.end.saturating_sub(b.start);
            let take = len > 0 && b.end <= size && len <= room && !self.blocks.contains_key(&b.start);
            if take {
                room -= len;
            }
            take
        });
        blocks
    }

    /// Let every block read ahead go but those of `blocks`.
    pub(crate) fn keep_only(&mut self, blocks: &[Range<u64>]) {
        let starts: BTreeSet<u64> = blocks.iter().map(|b| b.start).collect();
        self.blocks.retain(|at, _| starts.contains(at));
        self.blocks_len = self.blocks.values().map(|b| b.len() as u64).sum();
    }

    /// Keep the blocks `blocks` of the file's bytes `read` from `from` on.
    pub(crate) fn keep_blocks(&mut self, from: u64, read: &[u8], blocks: &[Range<u64>]) {
        if !self.is_on() {
            return;
        }
        for b in blocks {
            let Some(bytes) = slice(read, b.start - from, b.end - b.start) else {
                continue;
            };
            self.keep(b.start, bytes);
        }
    }

    /// Keep the bytes `read` at `place` of the file, unless more than may be kept are.
    pub(crate) fn keep_read(&mut self, place: Range<u64>, read: &[u8]) {
        if self.is_on() && self.blocks_len.saturating_add(read.len() as u64) <= AHEAD_KEPT_MAX {
            self.keep(place.start, read);
        }
    }

    /// Keep `bytes` from `at` of the file on, unless as many from there are kept.
    fn keep(&mut self, at: u64, bytes: &[u8]) {
        let kept = self.blocks.get(&at).map_or(0, |b| b.len());
        if kept < bytes.len() {
            self.blocks.insert(at, Arc::from(bytes));
            self.blocks_len += (bytes.len() - kept) as u64;
        }
    }
}

/// `blocks`, ascending, as the reads that take them: neighbours less than `within` bytes apart together, up to
/// [AHEAD_READ_MAX].
pub(crate) fn reads_of(blocks: &[Range<u64>], within: u64) -> impl Iterator<Item = &[Range<u64>]> {
    let mut start = blocks.first().map_or(0, |b| b.start);
    blocks.chunk_by(move |a, b| {
        let together = b.start.saturating_sub(a.end) < within && b.end.saturating_sub(start) <= AHEAD_READ_MAX;
        if !together {
            start = b.start;
        }
        together
    })
}

/// `len` bytes of `bytes` from `at` on.
fn slice(bytes: &[u8], at: u64, len: u64) -> Option<&[u8]> {
    let at = usize::try_from(at).ok()?;
    bytes.get(at..at.checked_add(usize::try_from(len).ok()?)?)
}

/// Fill `buf` from `at` of `bytes`; false when they don't reach that far.
fn copy(bytes: &[u8], at: u64, buf: &mut [u8]) -> bool {
    slice(bytes, at, buf.len() as u64).map(|b| buf.copy_from_slice(b)).is_some()
}

/// Keeps what is read of a piece file while it lives ([PieceFile::hold]).
#[derive(Debug)]
#[must_use = "the bytes read are kept while it lives"]
pub(crate) struct Hold(Arc<PieceFile>);

impl Hold {
    pub(crate) fn new(file: Arc<PieceFile>) -> Self {
        file.held_bytes().add_hold();
        Self(file)
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        // freed with no lock held
        let gone = self.0.held_bytes().drop_hold();
        drop(gone);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Neighbours go into one read, a gap of a window or a full read starts the next.
    #[test]
    fn blocks_near_each_other_are_one_read() {
        let far = 10 + WINDOW + AHEAD_READ_MAX;
        let blocks = [
            0..10,
            9 + WINDOW..10 + WINDOW,
            10 + 2 * WINDOW..11 + 2 * WINDOW,
            11 + 2 * WINDOW..far + 2 * WINDOW,
        ];
        let reads: Vec<usize> = reads_of(&blocks, WINDOW).map(<[_]>::len).collect();
        assert_eq!(reads, [2, 1, 1]);
        assert_eq!(reads_of(&[], WINDOW).count(), 0);
    }

    /// A read longer than a window comes from the windows that hold it, and is kept where none do.
    #[test]
    fn a_long_read_is_kept() {
        let mut held = HeldBytes::default();
        held.add_hold();
        let file: Vec<u8> = (0..4 * WINDOW).map(|n| (n / 7) as u8).collect();
        let at = |r: Range<u64>| slice(&file, r.start, r.end - r.start).expect("in the file");
        let long = WINDOW - 5..2 * WINDOW + 3;
        let mut buf = vec![0; at(long.clone()).len()];
        for w in 0..2 {
            held.keep_window(w * WINDOW, Arc::from(at(w * WINDOW..(w + 1) * WINDOW)));
        }
        assert!(!held.copy_windows(long.start, &mut buf), "its last window is not kept");
        held.keep_window(2 * WINDOW, Arc::from(at(2 * WINDOW..3 * WINDOW)));
        assert!(held.copy_windows(long.start, &mut buf) && buf == at(long.clone()));

        held.keep_blocks(long.start, at(long.clone()), std::slice::from_ref(&(long.start..long.start + 32)));
        assert!(!held.copy_block(long.start, &mut buf), "its head alone");
        held.keep_read(long.clone(), at(long.clone()));
        buf.fill(0);
        assert!(held.copy_block(long.start, &mut buf) && buf == at(long.clone()));
        assert_eq!(held.blocks_len, buf.len() as u64, "counted once");
    }

    /// Blocks past the file's end, kept already or past the room left are not read ahead.
    #[test]
    fn only_blocks_missing_are_read_ahead() {
        let mut held = HeldBytes::default();
        held.add_hold();
        held.keep_blocks(100, &[7; 50], &[100..110, 120..130]);
        let mut buf = [0; 4];
        assert!(held.copy_block(124, &mut buf) && buf == [7; 4]);
        assert!(!held.copy_block(128, &mut buf), "past the block's end");
        assert!(!held.copy_block(112, &mut buf), "between blocks");
        assert_eq!(held.missing(vec![200..210, 100..110, 0..10, 0..10, 295..305], 300), [0..10, 200..210]);
        assert_eq!(held.missing(vec![0..10, 20..20 + AHEAD_KEPT_MAX], u64::MAX), vec![0..10]);
        assert!(held.drop_hold().is_some());
        held.keep_blocks(100, &[7; 50], std::slice::from_ref(&(100..110)));
        assert!(!held.copy_block(100, &mut buf), "nothing is kept without a hold");
    }
}
