//! Which closed runs hold no item in their live logs alone, told by a gather in the piece it makes (CORE-248).
//!
//! The items of a run that closed as it should are in chunks, and an opening from the newest piece leaves the older
//! pieces' logs unread. A run closed in another way may hold items in its log alone: one closed by its entries, one whose
//! recovery was refused some, one with a track that did not seal. So a gather reads each closed run's log whole and, for
//! the run where nothing is left in it and nothing of it was lost, writes a [LiveLogMark] that switches off the log of each
//! of its events tracks. A run without them is opened by the index of the whole file
//! ([ProjectIndex::tells_log_of]): slower, and as every opening before gathers was. The items stay where they are, once.
//!
//! A run whose items an older build lost to a fault gets none either (CORE-249): a check finds them by its log. That takes a
//! read of its log and its chunks, so it is asked only of a run that a build has read back and written on: one recovered,
//! aborted or opened again. One that the last gather marked is not asked again until it is opened again.
//!
//! The marks say of the log what is so already: a reader of the whole file, of an older build too, takes them and shows
//! the same. A run opened again writes a mark of its own before it logs.
//!
//! Series need none: a series is never logged, so samples not sealed when a run closed are in no block of the file, and
//! no reader of it has ever shown them.

use eventfull_core::{LiveLogMark, ProjectModel, RunId, RunState};
use shrink_wrap::{DeserializeShrinkWrap, SerializeShrinkWrapOwned};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use ww_tape::{Block, BlockId, BlockKind, BlockWriter, ByteSource, ClockNum, ClockTime, SessionTag, TrackNum};
use ww_tape_mux::TapeMux;

use super::gather::Tail;
use crate::check::LoggedItems;
use crate::describe::{Logged, TrackOwner, track_def_id};
use crate::error::{StoreError, push_error};
use crate::livelog::{LIVE_LOG_TRACK, LogEnds};
use crate::read::project_index::{self, ProjectIndex};
use crate::read::{ChainReader, ReadMode, source_err};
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

/// The marks of every closed run whose log holds nothing the chunks lack, and the index of the whole file they were read by.
pub(super) struct ToldLogs(Vec<Marks>, Arc<ProjectIndex>);

impl ToldLogs {
    /// Of the closed runs of `model` in its project file at `path`, all written so far placed, opened through `open`; `tail`
    /// says where the last gather's piece is.
    pub(super) fn read(path: &Path, open: &Arc<OpenFiles>, model: &ProjectModel, tail: Tail) -> Result<Self, StoreError> {
        let files = PieceFiles::pinned(path.to_path_buf(), Arc::clone(open))?;
        let file = files.open(0)?;
        let _hold = file.hold();
        let index = match files.pinned_id(true) {
            Some(id) => project_index::kept(&id, || ProjectIndex::read_file(&file))?,
            None => Arc::new(ProjectIndex::read_file(&file)?),
        };
        let index = index.whole(&file)?;
        let Some(ends) = index.log_ends() else {
            return Ok(Self(Vec::new(), index));
        };
        let own = |(run, r): &(&RunId, &RunState)| r.is_closed() && !r.removed && !model.is_foreign(**run);
        let before = Before::of(&index, tail);
        let runs = model.state.runs.iter().filter(own);
        let marks = runs
            .map(|(run, r)| marks_of((&files, &index), &ends, (*run, r), &before))
            .filter_map(Result::transpose);
        let marks = marks.collect::<Result<_, _>>()?;
        Ok(Self(marks, index))
    }

    /// The index of the whole file as it was read for them.
    pub(super) fn index(&self) -> &ProjectIndex {
        &self.1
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
        records.flush().map_err(StoreError::Mux)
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

/// What the last gather told, where an opening still starts at its piece.
#[derive(Default)]
struct Before {
    /// The place of the piece's first entry: a run opened later has written since
    place: u64,
    /// By the number of each track: whether its log was told off
    off: BTreeMap<u32, bool>,
}

impl Before {
    fn of(index: &ProjectIndex, tail: Tail) -> Self {
        match tail {
            Tail::From { piece, place, .. } => Self { place, off: index.told_first_in(piece) },
            Tail::Whole | Tail::Never => Self::default(),
        }
    }

    /// Whether it told the same of run `r`, whose marks are `marks`, and the run was not opened since.
    fn has_told(&self, r: &RunState, marks: &[LiveLogMark]) -> bool {
        r.opened < self.place && marks.iter().all(|m| self.off.get(&m.track) == Some(&true))
    }
}

/// Whether a build read run `r` back from the file and wrote on by what it read, which is where one with a fault lost items.
/// A run that one session wrote and closed is written from memory alone. Each recovery writes its entry, also one that failed
/// and ended the run by its entries; a run opened again closes twice.
fn was_taken_back(r: &RunState) -> bool {
    r.recovered || r.aborted || r.opened != r.began || r.closes > 1
}

/// The marks of run `run`, in state `state`, of the project file `files`, whose index is `index` and whose logs end at
/// `ends`, `before` told by the last gather; None for a run that has no log, one with items in its log alone, and one of
/// which anything doesn't read. An item is in a chunk where its track's chunks reach past the log's end: a chunk takes a
/// track's oldest items, and numbers them on.
fn marks_of(
    (files, index): (&PieceFiles, &Arc<ProjectIndex>),
    ends: &LogEnds,
    (run, state): (RunId, &RunState),
    before: &Before,
) -> Result<Option<Marks>, StoreError> {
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
    if was_taken_back(state) && !before.has_told(state, &off) && !is_whole((files, index), &r, ends, run)? {
        return Ok(None);
    }
    Ok(Some(Marks { track: marks.number, clock: marks.clock, marks: off }))
}

/// Whether each item that run `run` logged is in the chunk of its number (CORE-249), `r` its reader. Items were lost only
/// where a later piece went on with a run, so one whose log and chunks lie in one piece is whole, and nothing is read of it.
fn is_whole(
    (files, index): (&PieceFiles, &ProjectIndex),
    r: &ChainReader<ProjectPieces>,
    ends: &LogEnds,
    run: RunId,
) -> Result<bool, StoreError> {
    let logs = index.log_blocks(run.to_tape());
    let mut logged = LoggedItems::default();
    let mut blocks: Vec<(usize, u64, u32, bool)> = logs.into_iter().map(|(piece, at, len)| (piece, at, len, true)).collect();
    for t in r.described().tracks.values() {
        logged.define_track(t);
        if !ends.knows(t.number.get()) {
            continue;
        }
        for c in r.chunks(track_def_id(t))? {
            blocks.push((c.piece, c.offset, c.len, false));
        }
    }
    let first = blocks.first().map(|b| b.0);
    if blocks.iter().all(|b| Some(b.0) == first) {
        return Ok(true);
    }
    blocks.sort_unstable_by_key(|b| b.1);
    let file = files.open(0)?;
    let mut buf = Vec::new();
    for (n, (_, at, len, is_log)) in (0..).zip(blocks) {
        buf.resize(len as usize, 0);
        file.read_at(at, &mut buf).map_err(source_err)?;
        let Ok(block) = Block::read(&buf) else { return Ok(false) };
        if !is_log {
            logged.chunk(&block, n);
        } else if !logged.log_block(&block) {
            return Ok(false);
        }
        if !logged.is_whole_so_far() {
            return Ok(false);
        }
    }
    Ok(logged.is_whole())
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
    use crate::project::ReadFor;
    use crate::{FileSystem, StoreFiles};

    /// A run and its backfill run, recovered by a build that lost five late items of the second (CORE-249): only the first is
    /// told to be whole, so an opening goes on to read the log of the other.
    #[test]
    fn a_run_that_lost_logged_items_gets_no_mark() {
        let path = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/lost_items/late.wwt"));
        let files: Arc<dyn StoreFiles> = FileSystem::shared();
        let read = crate::project::read_model(&files, path, None, ReadFor::State).expect("read").expect("a project");
        assert_eq!(read.model.state.runs.len(), 2);
        let told = ToldLogs::read(path, &crate::sources::open_files_over(&files), &read.model, Tail::Whole).expect("read");
        assert_eq!(told.0.len(), 1);
    }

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
