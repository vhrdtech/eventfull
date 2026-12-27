//! Which closed runs hold no item in their live logs alone, told by a gather in the piece it makes (CORE-248).
//!
//! The items of a run that closed as it should are in chunks, and an opening from the newest piece leaves the older
//! pieces' logs unread. A run closed in another way may hold items in its log alone: one closed by its entries, one whose
//! recovery was refused some, one with a track that did not seal. So a gather reads each closed run's log whole and, for
//! the run where nothing is left in it and nothing of it was lost, writes a [LiveLogMark] that switches off the log of each
//! of its events tracks. A run without them is opened by the index of the whole file
//! ([ProjectIndex::tells_log_of]): slower, and as every opening before gathers was. The items stay where they are, once.
//!
//! The marks say of the log what is so already: a reader of the whole file, of an older build too, takes them and shows
//! the same. A run opened again writes a mark of its own before it logs.
//!
//! Series need none: a series is never logged, so samples not sealed when a run closed are in no block of the file, and
//! no reader of it has ever shown them.

use eventfull_core::{LiveLogMark, ProjectModel, RunId};
use shrink_wrap::{DeserializeShrinkWrap, SerializeShrinkWrapOwned};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use ww_tape::{BlockId, BlockKind, BlockWriter, ClockNum, ClockTime, SessionTag, TrackNum};
use ww_tape_mux::TapeMux;

use crate::describe::{Logged, TrackOwner, track_def_id};
use crate::error::{StoreError, push_error};
use crate::livelog::{LIVE_LOG_TRACK, LogEnds};
use crate::read::project_index::{self, ProjectIndex};
use crate::read::{ChainReader, ReadMode};
use crate::sink::RunTapes;
use crate::sources::{OpenFiles, PieceFiles, PieceSources, ProjectPieces};

/// Marks in one block at most.
const MARKS_MAX: usize = 1024;
/// Bytes of a block beside its marks, and of each mark, at most.
const BLOCK_HEAD_BYTES: usize = 256;
const MARK_BYTES: usize = 64;

/// The marks of one run: each switches off the log of an events track that lies whole in chunks.
struct Marks {
    /// The run's track of marks and its clock, by their numbers in the project file
    track: TrackNum,
    clock: ClockNum,
    marks: Vec<LiveLogMark>,
}

/// The marks of every closed run whose log holds nothing the chunks lack.
pub(super) struct ToldLogs(Vec<Marks>);

impl ToldLogs {
    /// Of the closed runs of `model` in its project file at `path`, all written so far placed, opened through `open`.
    pub(super) fn read(path: &Path, open: &Arc<OpenFiles>, model: &ProjectModel) -> Result<Self, StoreError> {
        let files = PieceFiles::pinned(path.to_path_buf(), Arc::clone(open))?;
        let file = files.open(0)?;
        let _hold = file.hold();
        let index = match files.pinned_id(true) {
            Some(id) => project_index::kept(&id, || ProjectIndex::read_file(&file))?,
            None => Arc::new(ProjectIndex::read_file(&file)?),
        };
        let index = index.whole(&file)?;
        let Some(ends) = index.log_ends() else {
            return Ok(Self(Vec::new()));
        };
        let own = |(run, r): &(&RunId, &eventfull_core::RunState)| r.is_closed() && !r.removed && !model.is_foreign(**run);
        let runs = model.state.runs.iter().filter(own).map(|(run, _)| *run);
        let marks = runs.map(|run| marks_of((&files, &index), &ends, run)).filter_map(Result::transpose);
        marks.collect::<Result<_, _>>().map(Self)
    }

    /// Bytes they take in the file, at most.
    pub(super) fn bytes(&self) -> u64 {
        self.0.iter().map(|m| (BLOCK_HEAD_BYTES + m.marks.len() * MARK_BYTES) as u64).sum()
    }

    /// Put them in the piece `mux` writes.
    pub(super) fn put(&self, mux: &TapeMux<RunTapes>) -> Result<(), StoreError> {
        let records = mux.records();
        for run in &self.0 {
            for marks in run.marks.chunks(MARKS_MAX) {
                records.send(run.block(marks)?).map_err(StoreError::Mux)?;
            }
        }
        mux.flush().map_err(StoreError::Mux)
    }
}

impl Marks {
    /// A block of records holding `marks`.
    fn block(&self, marks: &[LiveLogMark]) -> Result<Vec<u8>, StoreError> {
        let mut buf = vec![0; BLOCK_HEAD_BYTES + marks.len() * MARK_BYTES];
        let id = BlockId::new(SessionTag::NONE, 0);
        let mut b = BlockWriter::new(&mut buf, BlockKind::Records, id, &[self.clock])?;
        for mark in marks {
            let item = mark.to_ww_bytes_owned().map_err(StoreError::Encode)?;
            b.push(self.track, ClockTime::new(self.clock, 0), &[&item]).map_err(push_error)?;
        }
        let len = b.finish();
        buf.truncate(len);
        Ok(buf)
    }
}

/// The marks of run `run` of the project file `files`, whose index is `index` and whose logs end at `ends`; None for a run
/// that has no log, one with items in its log alone, and one of which anything doesn't read. An item is in a chunk where
/// its track's chunks reach past the log's end: a chunk takes a track's oldest items, and numbers them on.
fn marks_of((files, index): (&PieceFiles, &Arc<ProjectIndex>), ends: &LogEnds, run: RunId) -> Result<Option<Marks>, StoreError> {
    let pieces = ProjectPieces::File(files.clone());
    let r = ChainReader::open_indexed(pieces, ReadMode::Prefix, TrackOwner::Of(run.to_tape()), &[Some(Arc::clone(index))])?;
    if !r.unread().is_empty() || !r.damage().is_empty() || r.log().damaged().contains(&LIVE_LOG_TRACK) {
        return Ok(None);
    }
    let d = r.described();
    let log = |logged| d.tracks.values().filter(move |t| d.logged(t.number.get()) == Some(logged));
    let Some(marks) = log(Logged::Marks).next() else { return Ok(None) };
    let mut off = Vec::new();
    for t in log(Logged::Items) {
        let number = t.number.get();
        let sealed = r.last_chunk(track_def_id(t))?.map_or(0, |c| c.end_item());
        if ends.of(number) > sealed {
            return Ok(None);
        }
        off.push(LiveLogMark { track: number, on: false, first_ordinal: sealed });
    }
    Ok(Some(Marks { track: marks.number, clock: marks.clock, marks: off }))
}

/// Whether the first mark of each track among `marks`, those of a piece in order, switches its log off. Where every run was
/// closed when the piece began, that mark is a gather's: a session of a run switches a track's log on before it switches
/// it off. None of any track where a mark doesn't decode.
pub(crate) fn first_told<'a>(marks: impl Iterator<Item = &'a [u8]>) -> BTreeMap<u32, bool> {
    let mut first = BTreeMap::new();
    for item in marks {
        let Ok(mark) = LiveLogMark::from_ww_bytes(item) else {
            return BTreeMap::new();
        };
        first.entry(mark.track).or_insert(!mark.on);
    }
    first
}

const _: () = assert!(BLOCK_HEAD_BYTES + MARKS_MAX * MARK_BYTES <= 128 << 10, "a block of marks is a small one");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_holds_the_most_marks_of_the_largest_numbers() {
        let mark = LiveLogMark { track: u32::MAX, on: false, first_ordinal: u64::MAX };
        let marks = Marks {
            track: TrackNum::new(u32::MAX),
            clock: ClockNum::new(u32::MAX),
            marks: vec![mark; MARKS_MAX],
        };
        marks.block(&marks.marks).expect("they fit");
    }
}
