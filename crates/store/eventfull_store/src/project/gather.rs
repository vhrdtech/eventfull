//! What an opening needs, gathered in the newest piece (CORE-248).
//!
//! A project in one file is opened from its newest piece where that starts from whole slots with every run closed
//! ([ProjectIndex::is_tail](crate::read::project_index::ProjectIndex::is_tail)): the entries, live logs and definitions
//! of the pieces before are not read. A gather makes such a piece: it cuts, which carries the state's slots, and puts
//! every definition in force beside them, and which runs' live logs hold nothing more ([super::told_logs]). The entries
//! stay where they are: undo and history read them when asked ([super::history]). The tracks that only stream files define are defined in the project file first
//! ([super::stream_tracks]): an opening then opens no stream file.
//!
//! The close of an open that wrote gathers when that saves the next opening enough ([GatherOptions]), and [ProjectFile::gather_at]
//! does it for a project that nothing writes. A kill at any step leaves a newest piece without an entry or one whose
//! index doesn't stand: the next open then reads the file whole, as before the cut, and a later close gathers again.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use eventfull_core::{CallOwned, RunId};
use ww_tape::{BlockId, BlockKind, BlockWriter, ByteSource, ClockNum, DefinitionKind, Definitions, PieceId, SessionTag, Slot, TapeReader};
use ww_tape_mux::{RelayMode, TapeMux};

use super::one_describe;
use super::together;
use super::told_logs::ToldLogs;
use super::{Home, ModelRead, Outlasts, ProjectFile, ProjectInner, ProjectOptions, ReadFor, Written};
use crate::describe::{gathered_in, gathered_record};
use crate::error::{Refused, StoreError};
use crate::files::FileSystem;
use crate::read::project_index::ProjectIndex;
use crate::read::{read_err, source_err};
use crate::sink::RunTapes;
use crate::sources::OpenFiles;

/// Bytes of definitions one block takes: a longer one has a block of its own.
const BLOCK_BYTES: usize = 64 << 10;
/// Bytes of a block beside its definitions' items, and beside each item, at most.
const BLOCK_HEAD_BYTES: usize = 256;
const ITEM_HEAD_BYTES: usize = 16;
/// Bytes that tell how long the block they start is.
const BLOCK_LEN_MIN: u64 = 64;
/// Bytes a gather adds to the file per byte of state and definitions, at most: the piece's index lists each of them.
const WRITTEN_PER_BYTE: u64 = 2;

/// When a close gathers what an opening needs in a new piece ([ProjectOptions::gather]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GatherOptions {
    /// The least bytes an opening has to pass over before a gather: 32 MiB by default. The most a [u64] holds turns it off.
    pub bytes_min: exact_units::Bytes<u64>,
    /// And at least this many times what the gather writes: 4 by default, so a file grows by a quarter at most.
    pub times_min: u32,
    /// A closed run's events track is written together (CORE-252) when a whole read of it fetches at least
    /// this many times the blocks its bytes fill: 8 by default. Below 2 none is.
    pub scatter_min: u32,
    /// And holds at most this many bytes: 16 MiB by default.
    pub together_track_max: exact_units::Bytes<u64>,
    /// The tracks one gather writes together take at most one part in this many of the file's bytes: 8 by default.
    pub together_part: u32,
    /// Bytes the gather at a close reads and writes for scattered tracks, at most: 64 MiB by default. The runs it did
    /// not reach wait for the next close; a gather asked for looks at all.
    pub close_bytes_max: exact_units::Bytes<u64>,
}

impl Default for GatherOptions {
    fn default() -> Self {
        Self {
            bytes_min: exact_units::Bytes::new(32 << 20),
            times_min: 4,
            scatter_min: 8,
            together_track_max: exact_units::Bytes::new(16 << 20),
            together_part: 8,
            close_bytes_max: exact_units::Bytes::new(64 << 20),
        }
    }
}

impl GatherOptions {
    /// Whether a gather of `held` bytes of state and definitions is worth it for an opening that passes over `passed`.
    fn is_due(&self, passed: u64, held: u64) -> bool {
        let cost = held.saturating_mul(WRITTEN_PER_BYTE);
        passed >= self.bytes_min.get().max(cost.saturating_mul(u64::from(self.times_min)))
    }
}

/// Whether a piece takes `definitions` more for an opening's sake and keeps its room for what is written: an eighth of the
/// entries it lists. A cut carries each once and a gather puts it again, beside a state of half the entries at most.
pub(super) fn has_room(options: &ProjectOptions, definitions: usize) -> bool {
    definitions as u64 <= options.index.state_entries_max.get() / 8
}

/// What a gather did ([ProjectFile::gather_at]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gathered {
    /// Nothing is gained by one now; the file is as it was.
    NothingToDo,
    /// A run is not closed: an opening needs its log. The file is as it was.
    RunOpen,
    /// Another writer has the project open. The file is as it was.
    BeingWritten,
    /// The newest piece holds all an opening needs.
    Done,
}

/// What closing a project did beside writing what was left ([ProjectFile::close_told]).
#[derive(Debug)]
pub struct ProjectClosed {
    /// What the gather at the close did, or why it failed; None where none was asked: nothing was written, or something else
    /// failed before it.
    pub gathered: Option<Result<Gathered, StoreError>>,
}

/// How the newest piece of an open project stands to the next opening.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Tail {
    /// The next opening reads the whole file
    #[default]
    Whole,
    /// It reads from the piece of seq `piece` on, whose first entry is at `place`, while that is the newest; the definitions of
    /// the pieces before it too, unless it `says_all`: that it holds them
    From { piece: u64, place: u64, says_all: bool },
    /// It reads the whole file whatever is gathered: something in it is damaged or lost
    Never,
}

impl Tail {
    /// How it stands once a copy of the file took its place, whose piece `tail` an opening starts from as it did from the old
    /// file's newest one, `newest`; None where the copy joined that with others.
    pub(super) fn after_copy(self, newest: u64, tail: Option<u64>) -> Self {
        match (self, tail) {
            (Self::Never, _) => Self::Never,
            // the word names the piece it was written in
            (Self::From { piece, place, .. }, Some(tail)) if piece == newest => Self::From { piece: tail, place, says_all: false },
            _ => Self::Whole,
        }
    }
}

/// What a gather would gain the next opening, as an open reads the file.
#[derive(Debug, Clone, Copy)]
pub(super) struct Gain {
    pub(super) tail: Tail,
    /// Bytes the opening passes over
    passed: u64,
    /// Bytes of state and definitions the gather would carry
    held: u64,
}

impl Gain {
    /// Of the project file whose index is `index` and whose entries `read` is of.
    pub(super) fn of(index: &ProjectIndex, read: &ModelRead) -> Option<Self> {
        let newest = index.infos().last()?;
        let seq = newest.head_read().and_then(|h| h.head.as_ref()).map(|(h, _)| h.ident.seq);
        let slots = read.known.as_ref().map_or(0, |k| k.keys.values().copied().fold(0, u64::saturating_add));
        let tail = match (seq, index.first_place()) {
            _ if !read.lost.is_empty() || !index.damage().is_empty() => Tail::Never,
            (Some(piece), Some(place)) if index.is_tail() && index.names_most() => {
                Tail::From { piece, place, says_all: index.is_word_taken() }
            }
            _ => Tail::Whole,
        };
        let from = if matches!(tail, Tail::From { .. }) { newest.start } else { 0 };
        Some(Self {
            tail,
            passed: index.len().saturating_sub(from),
            held: slots.saturating_add(index.definition_bytes()),
        })
    }
}

/// The definitions in force at the end of a project file, and how long its newest piece and the file are.
struct InForce {
    /// In blocks, each after those it names a definition of
    blocks: Vec<Vec<Vec<u8>>>,
    /// By slot
    held: BTreeMap<Slot, Vec<u8>>,
    piece_bytes: u64,
    file_bytes: u64,
    /// Whether none was put after they were read
    is_newest: bool,
}

impl InForce {
    /// Of the project file at `path`: each piece holds those a cut carried and those written in it, so the newest of all
    /// pieces is in force. Each run of `closed` has one describe item ([one_describe]), and what a gather said of its piece is
    /// left out. None where some don't read, or don't stand by themselves.
    fn read(path: &Path, open: &OpenFiles, closed: &BTreeSet<RunId>) -> Result<Option<Self>, StoreError> {
        let file = open.get(path)?;
        let _hold = file.hold();
        let t = TapeReader::open(&*file).map_err(read_err)?;
        let Some(newest) = t.pieces().last() else { return Ok(None) };
        let mut in_force = BTreeMap::new();
        for piece in 0..t.pieces().len() {
            let at = t.definitions_at(piece, u64::MAX).map_err(read_err)?;
            if !at.is_whole() {
                return Ok(None);
            }
            in_force.extend(at.items.into_iter().map(|(slot, s)| (slot, s.item)));
        }
        in_force.retain(|_, item: &mut Vec<u8>| gathered_in(item).is_none());
        one_describe::join(&mut in_force, closed)?;
        let blocks = in_blocks(units(in_force.clone()));
        // taken as the writer takes them, before anything is written
        let mut held = Definitions::new();
        let stand = blocks.iter().all(|b| held.take_items(b.iter().map(Vec::as_slice)).is_ok());
        Ok(stand.then(|| Self {
            piece_bytes: t.len().saturating_sub(newest.start),
            file_bytes: t.len(),
            blocks,
            held: in_force,
            is_newest: true,
        }))
    }

    /// These, after more were put that could not be read.
    fn outdated(self) -> Self {
        Self { is_newest: false, ..self }
    }

    /// Whether a piece these are put in holds every definition of the whole file that `logs` were read by.
    fn holds_all(&self, logs: &ToldLogs) -> bool {
        self.is_newest && logs.index().is_all_in(self.held.values().map(Vec::as_slice))
    }

    fn bytes(&self) -> u64 {
        self.blocks.iter().flatten().map(|d| d.len() as u64).sum()
    }

    /// Put what the chunks of the tracks numbered `tracks` need in the piece `mux` writes: their definitions, after
    /// every clock and map, which they may name. The types they name stay where they are, as large as they may be.
    fn put_for(&self, mux: &TapeMux<RunTapes>, tracks: &BTreeSet<u32>) -> Result<(), StoreError> {
        let needed = |slot: &Slot| match slot {
            Slot::Track { number } => tracks.contains(&number.get()),
            Slot::Clock { .. } | Slot::Map { .. } => true,
            _ => false,
        };
        let held = self.held.iter().filter(|(slot, _)| needed(slot)).map(|(slot, d)| (*slot, d.clone())).collect();
        let relay = mux.relay(RelayMode::Relay);
        for block in in_blocks(units(held)) {
            relay.send(definitions_block(&block)?).map_err(StoreError::Mux)?;
        }
        relay.flush().map_err(StoreError::Mux)
    }

    /// Whether an events track of the runs `closed` lies scattered in the project file at `path`, which nothing writes.
    fn has_scattered(
        &self,
        (path, open): (&Path, &OpenFiles),
        closed: &BTreeSet<RunId>,
        bounds: &GatherOptions,
    ) -> Result<bool, StoreError> {
        let runs: Vec<RunId> = closed.iter().copied().collect();
        let tracks = events_tracks(self.blocks.iter().flatten(), &runs);
        let all_max = self.file_bytes / u64::from(bounds.together_part.max(1));
        let file = open.get(path)?;
        Ok(!together::find(&file, (&tracks, &runs), bounds, (u64::MAX, all_max), None)?.is_empty())
    }

    fn count(&self) -> usize {
        self.blocks.iter().map(Vec::len).sum()
    }

    /// Put them all in the piece `mux` writes.
    fn put(&self, mux: &TapeMux<RunTapes>) -> Result<(), StoreError> {
        let relay = mux.relay(RelayMode::Relay);
        for block in &self.blocks {
            relay.send(definitions_block(block)?).map_err(StoreError::Mux)?;
        }
        relay.flush().map_err(StoreError::Mux)
    }
}

/// The id of piece `seq`, which the project file at `path` ends with and of which `written` bytes are in it; None where another
/// one starts there. Its head alone is read.
fn newest_id((path, open): (&Path, &OpenFiles), seq: u64, written: u64) -> Result<Option<PieceId>, StoreError> {
    let file = open.get(path)?;
    let Some(start) = file.size().map_err(source_err)?.checked_sub(written) else {
        return Ok(None);
    };
    let mut head = vec![0; usize::try_from(written.min(BLOCK_LEN_MIN)).unwrap_or(0)];
    file.read_at(start, &mut head).map_err(source_err)?;
    let Some(len) = ww_tape::block_len(&head).ok().filter(|len| *len as u64 <= written) else {
        return Ok(None);
    };
    head.resize(len, 0);
    file.read_at(start, &mut head).map_err(source_err)?;
    let block = ww_tape::Block::read(&head).ok();
    let ident = block.and_then(|b| ww_tape::piece::PieceHeadBlock::read(&b).ok().map(|h| h.head().ident));
    Ok(ident.filter(|i| i.seq == seq).map(|i| i.id))
}

/// The definitions `held` in units that are written whole, each after those it names: bundles and schemas, clocks with
/// the maps from them and the clocks these lead to, tracks, typed items. What the writer puts itself is left out.
pub(super) fn units(mut held: BTreeMap<Slot, Vec<u8>>) -> Vec<Vec<Vec<u8>>> {
    held.remove(&Slot::Producer);
    held.remove(&Slot::Layout);
    let is_item = |slot: &Slot| matches!(slot, Slot::Own { kind: DefinitionKind::Item, .. });
    let mut clocks = Vec::new();
    let mut tracks = Vec::new();
    let mut items = Vec::new();
    let mut units = Vec::new();
    for slot in held.keys().copied().collect::<Vec<_>>() {
        match slot {
            Slot::Clock { number } => clocks.push(number),
            Slot::Track { .. } => tracks.extend(held.remove(&slot)),
            _ if is_item(&slot) => items.extend(held.remove(&slot)),
            Slot::Own { .. } => units.extend(held.remove(&slot).map(|d| vec![d])),
            _ => {}
        }
    }
    for clock in clocks {
        let mut unit = Vec::new();
        let mut todo = vec![clock];
        while let Some(from) = todo.pop() {
            let Some(clock) = held.remove(&Slot::Clock { number: from }) else {
                continue;
            };
            unit.push(clock);
            let maps = Slot::Map { from, to: ClockNum::MIN }..=Slot::Map { from, to: ClockNum::MAX };
            for map in held.range(maps).map(|(slot, _)| *slot).collect::<Vec<_>>() {
                unit.extend(held.remove(&map));
                if let Slot::Map { to, .. } = map {
                    todo.push(to);
                }
            }
        }
        if !unit.is_empty() {
            units.push(unit);
        }
    }
    units.extend(tracks.into_iter().chain(items).map(|d| vec![d]));
    units
}

/// `units` in blocks of [BLOCK_BYTES], a longer unit in one of its own.
pub(super) fn in_blocks(units: Vec<Vec<Vec<u8>>>) -> Vec<Vec<Vec<u8>>> {
    let mut blocks: Vec<Vec<Vec<u8>>> = Vec::new();
    let mut bytes = 0_usize;
    for unit in units {
        let more = unit.iter().map(|d| d.len().saturating_add(ITEM_HEAD_BYTES)).fold(0, usize::saturating_add);
        if let Some(block) = blocks.last_mut().filter(|_| bytes.saturating_add(more) <= BLOCK_BYTES) {
            bytes = bytes.saturating_add(more);
            block.extend(unit);
        } else {
            bytes = BLOCK_HEAD_BYTES.saturating_add(more);
            blocks.push(unit);
        }
    }
    blocks
}

/// The events tracks of `runs` by number, as the definitions `records` in force name them: neither series nor entry
/// tracks.
fn events_tracks<'a>(records: impl Iterator<Item = &'a Vec<u8>>, runs: &[RunId]) -> together::Tracks {
    let runs: BTreeSet<RunId> = runs.iter().copied().collect();
    let defined = records.flat_map(|record| crate::describe::tracks_defined(record));
    let of_runs = defined.filter(|d| !d.series && !d.entry);
    of_runs
        .filter_map(|d| Some((d.number, (RunId::from_tape(&ww_tape::OwnerId(d.owner)).filter(|run| runs.contains(run))?, d.map))))
        .collect()
}

/// A block of puts holding the definitions `items`.
fn definitions_block(items: &[Vec<u8>]) -> Result<Vec<u8>, StoreError> {
    let bytes = items
        .iter()
        .map(|i| i.len().saturating_add(ITEM_HEAD_BYTES))
        .fold(BLOCK_HEAD_BYTES, usize::saturating_add);
    let mut buf = vec![0; bytes];
    let mut b = BlockWriter::new(&mut buf, BlockKind::Records, BlockId::new(SessionTag::from_u32(0), 0), &[])?;
    for item in items {
        b.push_describe(&[item]).map_err(|ww_tape::Full| StoreError::Refused(Refused::TooMany))?;
    }
    b.set_flags(ww_tape::FLAG_REPEAT);
    let len = b.finish();
    buf.truncate(len);
    Ok(buf)
}

impl ProjectInner {
    /// Put what an opening needs in the piece `mux` has just begun, the newest of the project file at `path`. Last, that the piece
    /// holds every definition of those before it, where it does: an opening then leaves these unread, and a piece cut short
    /// before that says nothing. Whether it was said.
    fn put_gathered(&self, mux: &TapeMux<RunTapes>, path: &Path, (in_force, logs): (&InForce, &ToldLogs)) -> Result<bool, StoreError> {
        mux.flush().map_err(StoreError::Mux)?;
        let begun = mux.watch().get();
        let id = newest_id((path, &self.open_files()), begun.piece, begun.piece_bytes)?;
        in_force.put(mux)?;
        logs.put(mux)?;
        let Some(id) = id.filter(|_| mux.watch().get().piece == begun.piece && in_force.holds_all(logs)) else {
            return Ok(false);
        };
        let said = definitions_block(&[gathered_record(id)?])?;
        let relay = mux.relay(RelayMode::Relay);
        relay.send(said).map_err(StoreError::Mux)?;
        relay.flush().map_err(StoreError::Mux)?;
        Ok(true)
    }

    /// Gather what an opening needs in a new piece where that saves enough, under the model's lock. Nothing is written
    /// otherwise. `began` is set once all written before is safe and the gather starts to write. One that is `asked`
    /// for also runs where all it gains is the ends of runs that state none ([super::ends]), and states them all, and where the
    /// newest piece could say that it holds every definition and doesn't, as the piece of an older build's gather: once, since
    /// the piece it makes says so.
    fn gather(&self, began: &mut bool, asked: bool) -> Result<Gathered, StoreError> {
        let Home::File(path) = &self.home else {
            return Ok(Gathered::NothingToDo);
        };
        let mux = self.mux()?;
        // asked before the lock, which the last holder of a writer takes as it lets go
        let is_written = self.has_open_writer();
        let mut w = self.lock();
        let bounds = self.options.gather;
        let stat = FileSystem::shared().stat(path);
        let len = stat.map_err(crate::error::io("looking at the project file", path))?.len;
        if w.tail == Tail::Never || w.unwritten || len < bounds.bytes_min.get() {
            return Ok(Gathered::NothingToDo);
        }
        let open = |(run, r): (&eventfull_core::RunId, &eventfull_core::RunState)| !r.is_closed() && !w.model.is_foreign(*run);
        // a host may end a run by an entry of its own while the run's writer goes on
        if is_written || w.model.state.runs.iter().any(open) {
            return Ok(Gathered::RunOpen);
        }
        // spirit-level: allow(lock-held-across) a definition put between the flush and the cut would be missing from the piece gathered
        mux.flush().map_err(StoreError::Mux)?;
        let closed = w.model.state.runs.iter().filter(|(run, r)| r.is_closed() && !w.model.is_foreign(**run));
        let closed: BTreeSet<RunId> = closed.map(|(run, _)| *run).collect();
        let Some(mut in_force) = InForce::read(path, &self.open_files(), &closed)? else {
            return Ok(Gathered::NothingToDo);
        };
        if !has_room(&self.options, in_force.count()) {
            return Ok(Gathered::NothingToDo);
        }
        let slots = w.slots.as_ref().map_or(0, super::state::SlotsWritten::bytes);
        let newest = mux.watch().get().piece;
        let stands = matches!(w.tail, Tail::From { piece, .. } if piece == newest);
        // the cut's own entry is all that came since
        let nothing_since = matches!(w.tail, Tail::From { place, .. } if stands && w.model.next_place() <= place.saturating_add(1));
        let passed = if stands { in_force.piece_bytes } else { in_force.file_bytes };
        let held = in_force.bytes().saturating_add(slots);
        let mut due = !nothing_since && bounds.is_due(passed, held);
        if !due && !asked {
            return Ok(Gathered::NothingToDo);
        }
        let logs = ToldLogs::read(path, &self.open_files(), &w.model, w.tail)?;
        due = due && bounds.is_due(passed, held.saturating_add(logs.bytes()));
        let is_unsaid = stands && matches!(w.tail, Tail::From { says_all: false, .. });
        due = due || (asked && is_unsaid && in_force.holds_all(&logs));
        // the runs an older build closed, which state no end of their tracks: read once each
        // a gather that is due defines the tracks only their stream files define, so their ends count too
        let undefined = (!due).then_some(&w.only_in_streams);
        let mut lacking = super::ends::lacking(in_force.blocks.iter().flatten(), &closed, undefined);
        lacking.retain(|run, _| !w.ends_looked.contains(run));
        // the runs whose events tracks may lie scattered, the newest first: looked at once an open (CORE-252)
        let runs_max = if asked { usize::MAX } else { super::ends::CLOSE_ENDS_RUNS_MAX };
        let newest = |run: &&RunId| std::cmp::Reverse(w.model.state.runs.get(*run).map(|r| r.opened));
        let mut scattered_of: Vec<&RunId> = closed.iter().filter(|run| !w.together_looked.contains(run)).collect();
        scattered_of.sort_by_key(newest);
        let scattered_of: Vec<RunId> = scattered_of.into_iter().copied().take(runs_max).collect();
        let limits = (
            if asked { u64::MAX } else { bounds.close_bytes_max.get() },
            in_force.file_bytes / u64::from(bounds.together_part.max(1)),
        );
        // a gather asked for that gains nothing else cuts only where a track lies scattered
        let mut scattered = false;
        if !due && asked {
            let tracks = events_tracks(in_force.blocks.iter().flatten(), &scattered_of);
            let found = together::find(&self.open_files().get(path)?, (&tracks, &scattered_of), &bounds, limits, None)?;
            scattered = !found.is_empty();
            if !scattered {
                w.together_looked.extend(found.looked);
            }
        }
        if !due && (!asked || (lacking.is_empty() && !scattered)) {
            return Ok(Gathered::NothingToDo);
        }
        // a file is opened for each track: only once a gather is due
        let told = super::stream_tracks::told(path, &w.only_in_streams, &self.options);
        if !has_room(&self.options, in_force.count().saturating_add(told.len())) {
            return Ok(Gathered::NothingToDo);
        }
        if self.options.outlasts == Outlasts::PowerFailure {
            mux.sync().map_err(StoreError::Mux)?;
        }
        let looked = super::ends::looked_at(&lacking, asked);
        if !due && !scattered && !self.has_ends_to_state(path, &looked)? {
            w.ends_looked.extend(looked);
            return Ok(Gathered::NothingToDo);
        }
        *began = true;
        if has_room(&self.options, in_force.count().saturating_add(told.len()).saturating_add(looked.len())) {
            let stated = self.state_ends(&mux, path, looked.iter().copied())?;
            w.ends_looked.extend(looked);
            if stated > 0 {
                mux.flush().map_err(StoreError::Mux)?;
                in_force = InForce::read(path, &self.open_files(), &closed)?.unwrap_or_else(|| in_force.outdated());
            }
        }
        if !told.is_empty() {
            self.state_wire(&mux, &mut w, eventfull_core::WIRE_OF_OWNED_CLOCKS)?;
            for run in Self::define_stream_tracks(&mux, &told)? {
                w.only_in_streams.remove(&run);
            }
            mux.flush().map_err(StoreError::Mux)?;
            in_force = InForce::read(path, &self.open_files(), &closed)?.unwrap_or_else(|| in_force.outdated());
        }
        let tracks = events_tracks(in_force.blocks.iter().flatten(), &scattered_of);
        let mut place = w.model.next_place() + u64::from(!w.opened);
        let (mut written, mut reached, mut says_all) = (0, Vec::new(), false);
        self.cut_locked(&mux, &mut w, |mux| {
            // the pieces before this one are closed now: their scattered tracks go first, in a piece of their own
            mux.flush().map_err(StoreError::Mux)?;
            let file = self.open_files().get(path)?;
            let found = together::find(&file, (&tracks, &scattered_of), &bounds, limits, Some(mux.watch().get().piece))?;
            if !found.numbers().is_empty() {
                in_force.put_for(mux, &found.numbers())?;
            }
            written = found.put(&file, mux)?;
            reached = found.looked;
            if written > 0 {
                return Ok(());
            }
            says_all = self.put_gathered(mux, path, (&in_force, &logs))?;
            Ok(())
        })?;
        w.together_looked.extend(reached);
        if written > 0 {
            // every opening reads the newest piece's index: the chunks written again stay out of it
            place = w.model.next_place();
            self.cut_locked(&mux, &mut w, |mux| {
                says_all = self.put_gathered(mux, path, (&in_force, &logs))?;
                Ok(())
            })?;
        }
        w.tail = Tail::From { piece: mux.watch().get().piece, place, says_all };
        Ok(Gathered::Done)
    }

    /// [Self::gather] at the close of an open that wrote, then the end of the project's writer: what the gather did, and
    /// an error of what was written before it. A gather that fails takes nothing back: all written before it is in the
    /// file, which the next opening reads whole.
    pub(super) fn gather_and_end(&self) -> Result<Option<Result<Gathered, StoreError>>, StoreError> {
        let mut began = false;
        let asked = self.mux().is_ok() && self.lock().wrote;
        let gathered = asked.then(|| self.gather(&mut began, false));
        let ended = self.end_mux();
        match (gathered, ended) {
            (gathered, Ok(())) => Ok(gathered),
            // the piece that did not end holds nothing but what the gather put
            (Some(gathered), Err(e)) if began => Ok(Some(gathered.and(Err(e)))),
            (_, Err(e)) => Err(e),
        }
    }

    /// Close the project's writer, a second time nothing.
    pub(super) fn end_mux(&self) -> Result<(), StoreError> {
        let mut writer = self.mux.writing("no panic holds the project's writer");
        self.waits_for_room.store(false, std::sync::atomic::Ordering::Release);
        let mux = writer.take();
        drop(writer);
        mux.map_or(Ok(()), |mux| mux.close().map(drop).map_err(StoreError::Mux))
    }
}

impl Written {
    /// Keep that entry `call` was written: one that takes back an entry from before the newest piece is refused by a
    /// reader that starts there, so the next opening needs the whole file until the project is gathered again.
    pub(super) fn note_reach(&mut self, call: &CallOwned) {
        let Tail::From { place, .. } = self.tail else { return };
        if call.of().and_then(|of| self.model.place_of(of)).is_some_and(|p| p < place) {
            self.tail = Tail::Whole;
        }
    }
}

impl ProjectFile {
    /// Gather what an opening needs in the project file's newest piece, when its close would
    /// ([ProjectOptions::gather]): the next opening reads that piece and little else.
    ///
    /// # Errors
    ///
    /// One that fails while it writes ends what this open can write; all written before is in the file.
    pub fn gather(&self) -> Result<Gathered, StoreError> {
        let _hushed = self.inner.marks().hush();
        self.inner.gather(&mut false, true)
    }

    /// [Self::gather] of the project at `path`, which nothing in this process has open: for an app to call after its work,
    /// so that a project another PC opens reads few blocks. It never waits, neither for a reader nor for a writer.
    ///
    /// A project an older build gathered gains by one more: its newest piece then says that it holds every definition, and an
    /// opening reads those of the older pieces no longer. Asked again, there is nothing to do.
    ///
    /// Where nothing is gained it only reads what an opening reads, and leaves the file's bytes as they were. A project in
    /// a folder of pieces is opened from its newest piece file already.
    ///
    /// The projects it rests on or references are found as [Store::open](crate::Store::open) finds them, by the paths recorded
    /// and among the files beside it; nothing of them is written. One that only a host's
    /// [Finder](crate::references::Finder) finds is an error here: such a project is gathered by the close of its store.
    pub fn gather_at(path: &Path, options: ProjectOptions) -> Result<Gathered, StoreError> {
        let _hushed = options.marks.hush();
        let files = FileSystem::shared();
        let open = OpenFiles::marking(std::sync::Arc::clone(&files), crate::sources::OPEN_FILES_MAX, options.marks);
        let stat = files.stat(path).map_err(crate::error::io("looking at the project file", path))?;
        if files.is_dir(path) || stat.len < options.gather.bytes_min.get() {
            return Ok(Gathered::NothingToDo);
        }
        let of_store = crate::StoreOptions::new(options.clone());
        let registry = crate::references::Registry::new(&of_store, crate::Follow::OnRefresh);
        let resolver = crate::references::Resolver::root(registry, path)?;
        let Some(read) = super::read_model(&files, path, Some(&*resolver), ReadFor::Writing)? else {
            return Ok(Gathered::NothingToDo);
        };
        if read.model.state.runs.iter().any(|(run, r)| !r.is_closed() && !read.model.is_foreign(*run)) {
            return Ok(Gathered::RunOpen);
        }
        if read.gain.is_some_and(|gain| !options.gather.is_due(gain.passed, gain.held)) {
            // only for the runs that state no end of their tracks (CORE-251) or whose tracks lie scattered (CORE-252)
            let closed = read.model.state.runs.iter().filter(|(run, r)| r.is_closed() && !read.model.is_foreign(**run));
            let closed: BTreeSet<RunId> = closed.map(|(run, _)| *run).collect();
            let Some(in_force) = InForce::read(path, &open, &closed)? else {
                return Ok(Gathered::NothingToDo);
            };
            let lacking = !super::ends::lacking(in_force.blocks.iter().flatten(), &closed, None).is_empty();
            // or whose newest piece doesn't say that it holds every definition: what it reads more tells whether one could
            let is_unsaid = read.gain.is_some_and(|gain| matches!(gain.tail, Tail::From { says_all: false, .. }));
            if !lacking && !is_unsaid && !in_force.has_scattered((path, &open), &closed, &options.gather)? {
                return Ok(Gathered::NothingToDo);
            }
        }
        let project = match Self::open_resolved(path, options, None, resolver) {
            Ok(project) => project,
            Err(e) if e.is_locked() => return Ok(Gathered::BeingWritten),
            Err(e) => return Err(e),
        };
        let done = project.gather()?;
        project.close()?;
        Ok(done)
    }
}
