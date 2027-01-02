//! Track heads (CORE-133): what [Store::prune_track](crate::Store::prune_track) keeps of a track's stream file.
//!
//! A head is the file's bytes without its chunks' payloads ([TrackHead](eventfull_core::TrackHead)): the pieces' heads and closes, the
//! definitions, the indexes, every chunk's head and the summary blocks. `make` takes it from the file, the project
//! file keeps it as a value of its heads track ([HEADS_TRACK], a bytes track of the project's own), and `read` takes
//! it back. A [HeadImage] reads as the file read: zeros where the head leaves a run of zeros out, and an error inside a
//! pruned payload. A reader of the image never asks for a payload: every chunk's verdict is
//! [Pruned](crate::verdicts::Verdict::Pruned) before its first read.

use eventfull_core::{ByteSpan, HeadBytesOwned, HeadRef, RunId, TrackHeadOwned, TrackId};
use shrink_wrap::prelude::*;
use ww_tape::bytes_track::ValueId;
use ww_tape::chunk::{CHUNK_HEAD_PREFIX, ChunkHead};
use ww_tape::{ByteSource, CRC_LEN, ClockNum, ItemNum, Items, TapeReader, TrackKind, TrackRepeat, TrackSpec};
use ww_tape_fs::FsError;

use crate::describe::store_key;
use crate::error::{RunRefused, StoreError, fs_err};
use crate::files::{StoreFile, StoreFiles};
use crate::kinds::is_chunk;
use crate::read::read_err;
use crate::sources::{PieceSources, ProjectPieces};
use crate::stream_place::StreamPlace;

/// Name of the project's heads track: a bytes track of the project's own, a value per pruned track.
pub const HEADS_TRACK: &str = "heads";
/// Zeros in a row a head leaves out at least: the padding before an aligned payload, the space of a deferred block.
const ZERO_RUN_MIN: usize = 64;
/// Bytes a head keeps at most, read back whole: a file whose bytes but its payloads take more is not pruned.
pub const HEAD_BYTES_MAX: u64 = 256 << 20;

/// The heads track of a project file, on the entry clock `clock`.
pub(crate) fn heads_track(clock: ClockNum) -> TrackSpec<'static> {
    TrackSpec {
        key: store_key(HEADS_TRACK),
        clock,
        dimensions: RefVec::Slice { slice: &[] },
        items: Items::RawBytes,
        label: HEADS_TRACK,
        repeat: TrackRepeat::Stream,
        kind: TrackKind::Bytes,
        relations: RefVec::Slice { slice: &[] },
        owner: [0; 32],
        defined_twice: false,
    }
}

/// The identity of the heads track, as a bytes track's values are read by it.
pub(crate) fn heads_id() -> ww_tape::TrackId {
    ww_tape::track_id(store_key(HEADS_TRACK), [])
}

/// The pieces of a chain read one after another, as if one file held them: a stream file, or the files of a folder.
struct BackToBack {
    /// Where each file starts
    files: Vec<(u64, Box<dyn StoreFile>)>,
    len: u64,
}

impl BackToBack {
    fn open(files: &dyn StoreFiles, place: &StreamPlace) -> Result<Self, StoreError> {
        let mut all = Self { files: Vec::new(), len: 0 };
        for path in place.files(files)? {
            let file = files.open(&path).map_err(fs_err)?;
            let start = all.len;
            all.len += file.size().map_err(fs_err)?;
            all.files.push((start, file));
        }
        Ok(all)
    }
}

impl ByteSource for BackToBack {
    type Error = FsError;

    fn size(&self) -> Result<u64, FsError> {
        Ok(self.len)
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), FsError> {
        let (mut at, mut left) = (offset, buf);
        let mut i = self.files.partition_point(|(start, _)| *start <= offset).saturating_sub(1);
        while !left.is_empty() {
            let end = self.files.get(i + 1).map_or(self.len, |(start, _)| *start);
            let Some((start, file)) = self.files.get(i).filter(|_| at < self.len) else {
                return Err(FsError::Io {
                    what: "reading past the end of",
                    path: std::path::PathBuf::new(),
                    error: std::io::ErrorKind::UnexpectedEof.into(),
                });
            };
            let here = usize::try_from(end - at).unwrap_or(usize::MAX).min(left.len());
            let (now, rest) = left.split_at_mut(here);
            file.read_at(at - start, now)?;
            (at, left, i) = (at + here as u64, rest, i + 1);
        }
        Ok(())
    }
}

/// The head of track `track` of run `run`, taken from its chain at `place` of `files`, a folder's pieces one after another: every byte but its chunks' payloads,
/// runs of zeros left out. Refused for a file with a piece not closed ([RunRefused::Unclosed]), for one with a damaged
/// index, whose chunks a scan of the payloads finds and a head has none ([RunRefused::NotWhole]), and for a head above
/// [HEAD_BYTES_MAX] ([RunRefused::HeadAboveMax]).
pub(crate) fn make(files: &dyn StoreFiles, run: RunId, track: TrackId, place: &StreamPlace) -> Result<TrackHeadOwned, StoreError> {
    let reader = TapeReader::open(BackToBack::open(files, place)?).map_err(read_err)?;
    let src = reader.source();
    let len = src.size().map_err(fs_err)?;
    let mut pruned = Vec::new();
    for (i, piece) in reader.pieces().iter().enumerate() {
        if !piece.is_closed() {
            return Err(StoreError::Runs(RunRefused::Unclosed { run }));
        }
        let entries = reader.entries(i).map_err(read_err)?;
        if !piece.gaps.is_empty() || reader.index_loss(i).map_err(read_err)?.is_some() {
            return Err(StoreError::Runs(RunRefused::NotWhole { run, path: place.path().to_path_buf() }));
        }
        for e in entries {
            if !is_chunk(e.kind) {
                continue;
            }
            let at = piece.start.saturating_add(e.offset);
            let mut prefix = [0u8; CHUNK_HEAD_PREFIX];
            src.read_at(at, &mut prefix).map_err(fs_err)?;
            let head_len = ChunkHead::head_len(&prefix).map_err(StoreError::Block)?;
            let payload_end = (e.len as usize)
                .checked_sub(CRC_LEN)
                .filter(|end| *end >= head_len)
                .ok_or(StoreError::Block(ww_tape::BlockError::Short { needed: head_len.saturating_add(CRC_LEN) }))?;
            if payload_end > head_len {
                pruned.push(ByteSpan {
                    offset: at + head_len as u64,
                    len: (payload_end - head_len) as u64,
                });
            }
        }
    }
    pruned.sort_unstable();
    let kept_len = len.saturating_sub(pruned.iter().map(|p| p.len).sum());
    if kept_len > HEAD_BYTES_MAX {
        return Err(StoreError::Runs(RunRefused::HeadAboveMax { run, track, bytes: kept_len, max: HEAD_BYTES_MAX }));
    }
    let mut kept = Vec::new();
    let mut from = 0u64;
    for (gap_end, next) in pruned.iter().map(|p| (p.offset, p.offset.saturating_add(p.len))).chain([(len, len)]) {
        if gap_end > from {
            let mut bytes = vec![0u8; usize::try_from(gap_end - from).expect("a head's bytes are below HEAD_BYTES_MAX")];
            src.read_at(from, &mut bytes).map_err(fs_err)?;
            keep_nonzero(from, &bytes, &mut kept);
        }
        from = next;
    }
    Ok(TrackHeadOwned { run, track, len, kept, pruned })
}

/// Push the parts of `bytes`, which lie at `offset`, that are not in a run of [ZERO_RUN_MIN] zeros or more.
fn keep_nonzero(offset: u64, bytes: &[u8], kept: &mut Vec<HeadBytesOwned>) {
    let mut push = |start: usize, part: Option<&[u8]>| {
        if let Some(part) = part.filter(|p| !p.is_empty()) {
            kept.push(HeadBytesOwned { offset: offset + start as u64, bytes: part.to_vec() });
        }
    };
    let (mut at, mut start) = (0, 0);
    for run in bytes.chunk_by(|a, b| (*a == 0) == (*b == 0)) {
        let next = at + run.len();
        if run.first() == Some(&0) && run.len() >= ZERO_RUN_MIN {
            push(start, bytes.get(start..at));
            start = next;
        }
        at = next;
    }
    push(start, bytes.get(start..));
}

/// A head encoded and the value it will be on the heads track, nothing written yet: what a prune asks the host's hook
/// with, before it writes ([crate::CallHook]).
pub(crate) struct Pending {
    bytes: Vec<u8>,
    values: ww_tape_mux::BytesHandle<crate::sink::RunTapes>,
    at: HeadRef,
}

/// `head` encoded as the next value of the heads track `track` of `mux`: its id, length and hash known, nothing
/// written. The track is held until the head is written or dropped, so no other value takes its id.
pub(crate) fn prepare(
    mux: &ww_tape_mux::TapeMux<crate::sink::RunTapes>,
    track: ww_tape::TrackNum,
    head: &TrackHeadOwned,
) -> Result<Pending, StoreError> {
    Pending::of(mux, track, head.to_ww_bytes_owned().map_err(StoreError::Encode)?)
}

impl Pending {
    /// `bytes` as the next value of the heads track `track` of `mux`, as [prepare] has a head.
    pub(crate) fn of(
        mux: &ww_tape_mux::TapeMux<crate::sink::RunTapes>,
        track: ww_tape::TrackNum,
        bytes: Vec<u8>,
    ) -> Result<Self, StoreError> {
        let values = crate::project::project_values(mux, track, ww_tape::bytes_track::BytesOptions::default()).map_err(StoreError::Mux)?;
        let at = HeadRef {
            value: values.next_part().get(),
            len: bytes.len() as u64,
            hash: *blake3::hash(&bytes).as_bytes(),
        };
        Ok(Self { bytes, values, at })
    }

    /// The head's reference once written: what a [PruneTrack](eventfull_core::Call::PruneTrack) entry names.
    pub(crate) fn head(&self) -> HeadRef {
        self.at
    }

    /// Write the head, its wall time `wall`, and sync it: what a prune does before its entry.
    ///
    /// # Panics
    ///
    /// When the value written is not the one [Self::head] named: the heads track's writer gave another id, length or
    /// hash than it promised, and the entry would name another value.
    pub(crate) fn write(self, mux: &ww_tape_mux::TapeMux<crate::sink::RunTapes>, wall: i64) -> Result<HeadRef, StoreError> {
        let written = self.put(wall)?;
        mux.sync().map_err(StoreError::Mux)?;
        Ok(written)
    }

    /// Write the value, its wall time `wall`, for a caller that syncs it with its entry.
    ///
    /// # Panics
    ///
    /// As [Self::write].
    pub(crate) fn put(mut self, wall: i64) -> Result<HeadRef, StoreError> {
        let id = self.values.begin(wall).map_err(StoreError::Mux)?;
        assert_eq!(id.0.get(), self.at.value, "the heads track gives the value the id it promised");
        self.values.write(&self.bytes).map_err(StoreError::Mux)?;
        let seal = self.values.finish().map_err(StoreError::Mux)?;
        drop(self.values);
        let written = HeadRef { value: seal.id.0.get(), len: seal.len, hash: seal.hash };
        assert_eq!(written, self.at, "the head is written as the hook was asked of it");
        Ok(written)
    }
}

/// Why a head's value read back is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeadError {
    /// Its value's length or hash is not the one its prune entry states.
    Changed,
    /// It names another run or track than its prune entry.
    OtherTrack { run: RunId, track: TrackId },
    /// Its kept bytes or pruned spans are out of order, overlap or lie past its length.
    Disordered,
    /// A read of `len` bytes at `offset` reaches into a pruned payload, or past the end.
    Pruned { offset: u64, len: u64 },
    /// Its value is longer than [HEAD_BYTES_MAX].
    AboveMax,
}

impl core::fmt::Display for HeadError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Changed => write!(f, "the head's value is not the one its prune names"),
            Self::OtherTrack { run, track } => write!(f, "the head is of track {:x} of run {}", track.0, crate::layout::run_name(run)),
            Self::Disordered => write!(f, "the head's bytes are out of order"),
            Self::Pruned { offset, len } => write!(f, "{len} bytes at {offset} are pruned"),
            Self::AboveMax => write!(f, "the head is longer than {HEAD_BYTES_MAX} bytes"),
        }
    }
}

impl core::error::Error for HeadError {}

/// Head `head` of track `track` of run `run`, read from the project's pieces `project`: its value whole, checked
/// against the prune's entry.
pub(crate) fn read(project: &ProjectPieces, run: RunId, track: TrackId, head: HeadRef) -> Result<HeadImage, StoreError> {
    let pieces = (project.first()..project.count()).map(|i| project.open(i)).collect::<Result<Vec<_>, _>>()?;
    let readers = pieces.iter().map(|p| TapeReader::open(&**p).map_err(read_err)).collect::<Result<Vec<_>, _>>()?;
    let refs: Vec<_> = readers.iter().collect();
    let mut bytes = Vec::new();
    let seal = ww_tape::bytes_track::read_value(&refs, heads_id(), ValueId(ItemNum::new(head.value)), |b: &[u8]| {
        if bytes.len().saturating_add(b.len()) as u64 > HEAD_BYTES_MAX {
            return Err(HeadError::AboveMax);
        }
        bytes.extend_from_slice(b);
        Ok(())
    })
    .map_err(StoreError::read)?;
    if seal.len != head.len || seal.hash != head.hash {
        return Err(StoreError::Read(Box::new(HeadError::Changed)));
    }
    let h = TrackHeadOwned::from_ww_bytes_owned(&bytes).map_err(StoreError::Encode)?;
    if h.run != run || h.track != track {
        return Err(StoreError::Read(Box::new(HeadError::OtherTrack { run: h.run, track: h.track })));
    }
    HeadImage::of(h).map_err(StoreError::read)
}

/// A stream file as its head keeps it: what a reader of a pruned track reads in its place.
#[derive(Debug)]
pub struct HeadImage {
    len: u64,
    /// The kept bytes by offset, in order
    kept: Vec<(u64, Vec<u8>)>,
    /// The pruned payloads as offset ranges, in order
    pruned: Vec<core::ops::Range<u64>>,
}

impl HeadImage {
    /// The image of `head`, checked: its kept bytes and pruned spans in order, apart and within its length.
    pub(crate) fn of(head: TrackHeadOwned) -> Result<Self, HeadError> {
        let len = head.len;
        let pruned: Vec<_> = head.pruned.iter().map(|p| p.offset..p.offset.saturating_add(p.len)).collect();
        let kept: Vec<_> = head.kept.into_iter().map(|k| (k.offset, k.bytes)).collect();
        let ranges = |v: &[core::ops::Range<u64>]| {
            v.iter().zip(v.iter().skip(1)).all(|(a, b)| a.end <= b.start) && v.last().is_none_or(|r| r.end <= len)
        };
        let kept_ranges: Vec<_> = kept.iter().map(|(o, b)| *o..o.saturating_add(b.len() as u64)).collect();
        let apart = kept_ranges.iter().all(|k| pruned.iter().all(|p| k.end <= p.start || p.end <= k.start));
        if !ranges(&pruned) || !ranges(&kept_ranges) || !apart {
            return Err(HeadError::Disordered);
        }
        Ok(Self { len, kept, pruned })
    }

    /// The file's length.
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Whether the file was empty.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Bytes at `offset` into `buf`: refused when they reach into a pruned payload or past the end.
    pub(crate) fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), HeadError> {
        let end = offset.checked_add(buf.len() as u64).filter(|e| *e <= self.len);
        let refused = HeadError::Pruned { offset, len: buf.len() as u64 };
        let Some(end) = end else { return Err(refused) };
        let first = self.pruned.partition_point(|p| p.end <= offset);
        if self.pruned.get(first).is_some_and(|p| p.start < end) {
            return Err(refused);
        }
        buf.fill(0);
        let mut k = self.kept.partition_point(|(o, b)| o.saturating_add(b.len() as u64) <= offset);
        while let Some((at, bytes)) = self.kept.get(k).filter(|(at, _)| *at < end) {
            let from = offset.max(*at);
            let to = end.min(at.saturating_add(bytes.len() as u64));
            let src = bytes.get((from - at) as usize..(to - at) as usize).expect("the range lies in the kept bytes");
            buf.get_mut((from - offset) as usize..(to - offset) as usize)
                .expect("the range lies in the read")
                .copy_from_slice(src);
            k += 1;
        }
        Ok(())
    }
}

#[cfg(test)]
#[expect(clippy::indexing_slicing, reason = "tests index what they built")]
mod tests {
    use super::*;

    fn head(len: u64, kept: &[(u64, &[u8])], pruned: &[(u64, u64)]) -> TrackHeadOwned {
        TrackHeadOwned {
            run: RunId { record: [1; 16], nonce: 2 },
            track: TrackId(3),
            len,
            kept: kept.iter().map(|(o, b)| HeadBytesOwned { offset: *o, bytes: b.to_vec() }).collect(),
            pruned: pruned.iter().map(|(offset, len)| ByteSpan { offset: *offset, len: *len }).collect(),
        }
    }

    #[test]
    fn zeros_between_kept_bytes_read_as_zeros() {
        let image = HeadImage::of(head(20, &[(2, b"ab"), (10, b"cd")], &[(14, 4)])).expect("ordered");
        let mut buf = [9u8; 14];
        image.read_at(0, &mut buf).expect("kept and zeros");
        assert_eq!(buf, *b"\0\0ab\0\0\0\0\0\0cd\0\0");
        let mut tail = [9u8; 2];
        image.read_at(18, &mut tail).expect("after the pruned span");
        assert_eq!(tail, [0, 0]);
    }

    #[test]
    fn a_read_into_a_pruned_payload_or_past_the_end_is_refused() {
        let image = HeadImage::of(head(20, &[(2, b"ab")], &[(14, 4)])).expect("ordered");
        let mut buf = [0u8; 2];
        assert_eq!(image.read_at(13, &mut buf), Err(HeadError::Pruned { offset: 13, len: 2 }));
        assert_eq!(image.read_at(19, &mut buf), Err(HeadError::Pruned { offset: 19, len: 2 }));
    }

    #[test]
    fn overlapping_spans_are_refused() {
        assert_eq!(HeadImage::of(head(20, &[(2, b"abcd")], &[(4, 4)])).err(), Some(HeadError::Disordered));
        assert_eq!(HeadImage::of(head(20, &[], &[(4, 4), (6, 4)])).err(), Some(HeadError::Disordered));
        assert_eq!(HeadImage::of(head(20, &[(18, b"abc")], &[])).err(), Some(HeadError::Disordered));
    }

    #[test]
    fn runs_of_zeros_are_left_out() {
        let mut bytes = vec![1u8; 10];
        bytes.extend([0; ZERO_RUN_MIN]);
        bytes.extend([2u8; 3]);
        bytes.extend([0; 5]);
        let mut kept = Vec::new();
        keep_nonzero(100, &bytes, &mut kept);
        assert_eq!(kept.len(), 2);
        assert_eq!((kept[0].offset, kept[0].bytes.len()), (100, 10));
        assert_eq!((kept[1].offset, kept[1].bytes.len()), (100 + 10 + ZERO_RUN_MIN as u64, 8), "a short run stays");
    }
}
