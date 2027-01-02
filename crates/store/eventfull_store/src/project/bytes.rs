//! A memory project's pieces as the bytes of a project file, and a memory project made from such bytes (CORE-224).
//!
//! The pieces of a memory project are, byte for byte, those of a project file ([crate::project::spill]), so the bytes
//! of the file are the pieces one after the other. They are taken without a cut: where the bound drops pieces, a cut
//! would end the undo of every call before it. The last piece then ends as that of a file whose writer stopped, which every open resumes.
//!
//! The other way, each piece found in the bytes becomes a memory tape under its seq, the last one is resumed, and the
//! entries are read as an open of a file reads them. The bytes come from outside: what is found in them is checked
//! before it is used, and the pieces made of them are never read as trusted ([crate::sink::MemTapes::loaded]).

use std::collections::{BTreeMap, VecDeque};
use std::io::Write;
use std::sync::Arc;

use eventfull_core::{ProjectId, ProjectModel, RunId, TrackId};
use ww_tape::sink::{MemPieces, TapeSink as _};
use ww_tape::{PieceInfo, TapeReader};
use ww_tape_mux::TapeMux;

use super::memory::{Ring, Starts, mem_err, place_in};
use super::{Home, MEMORY_BYTES_MIN, MemoryBound, ModelRead, ProjectInner, ProjectOptions, ReadFor, Resolve};
use crate::error::{Refused, RunRefused, StoreError};
use crate::files::FileSystem;
use crate::kinds::{is_chunk, last_said};
use crate::marks::Marks;
use crate::read::{ChainReader, ReadMode, read_err};
use crate::sink::{Found, MemTapes, RunTapes};
use crate::sources::{ChainPlace, MemoryChain, OpenFiles, ProjectPieces};
use crate::spill_file::{SpillSink, copy_piece};
use crate::sync::Mutex;

/// Most seq of a piece in the bytes of a project file given to open: 2^24. The seq is a number the bytes state, and
/// readers count pieces up from it.
const PIECE_SEQ_MAX: u64 = 1 << 24;

/// The tracks that lie in stream files, by run, as the runs' manifests in some pieces name them.
type StreamTracks = BTreeMap<RunId, Vec<TrackId>>;

impl ProjectInner {
    /// Write the bytes of the project file that the pieces of a memory project make as of now to `to`; see the
    /// [module docs](self). How many were written.
    pub(crate) fn write_file_bytes(&self, to: &mut dyn Write) -> Result<u64, StoreError> {
        // what the bytes tell of the tracks in chains of their own is what is copied of them
        let _paused = Paused::new(self);
        let mut pieces = self.pieces_now()?;
        let own = self.ring().map_or_else(Vec::new, |r| r.own().to_copy());
        if !own.is_empty()
            && let Some(last) = pieces.pop()
        {
            pieces.extend(self.with_own(last, &own)?);
        }
        let mut written = 0;
        // each piece is let go once written: one the bound drops meanwhile is freed then
        for (seq, piece, len) in pieces {
            let sink = |chunk: &[u8]| to.write_all(chunk).map_err(StoreError::Output);
            copy_found(&piece, (seq, len), sink)?;
            written += len;
        }
        to.flush().map_err(StoreError::Output)?;
        Ok(written)
    }

    /// The project's last piece `last` with the tracks `own`, each in a chain of its own, after it: that piece and those after
    /// it, written by another writer on a copy, so the project knows nothing of it. Refused where the project's bound has no
    /// room for the copies.
    fn with_own(&self, (seq, piece, len): (u64, Found, u64), own: &[OwnCopy]) -> Result<Vec<(u64, Found, u64)>, StoreError> {
        let bound = self
            .memory_bound()
            .ok_or(StoreError::Refused(Refused::Layout { what: "the bytes of a memory store" }))?;
        let held = self.ring().map_or(Ok(0), |r| r.bytes_held())?;
        let copies = own.iter().map(|(.., bytes)| *bytes).fold(len, u64::saturating_add);
        let bytes = held.saturating_add(copies);
        if bytes > bound.bytes_max {
            return Err(StoreError::Refused(Refused::AboveMemoryBound { bytes, bytes_max: bound.bytes_max }));
        }
        let mut last = Vec::with_capacity(usize::try_from(len).unwrap_or(0));
        copy_found(&piece, (seq, len), |chunk| {
            last.extend_from_slice(chunk);
            Ok(())
        })?;
        let memory = MemPieces::new();
        keep(&memory, seq, &last, false)?;
        drop(last);
        let tapes = MemTapes::new(memory, self.options.marks);
        let chain = super::memory_chain_options(&self.options, bound);
        let (mux, resumed) =
            TapeMux::resume(RunTapes::Memory(tapes.clone()), self.id.to_tape(), 0, chain, self.options.mux).map_err(StoreError::Mux)?;
        let numbers: Vec<_> = own.iter().map(|(.., sent_as, _)| sent_as.number).collect();
        let copied = tapes.memory.get(&seq).map_err(StoreError::read)?;
        if !copied.map_or(Ok(false), |p| super::torn_piece::hold_tracks(&mux, (&resumed, bound), &p, &numbers))? {
            return Err(StoreError::Refused(Refused::Layout { what: "the definitions of the newest piece" }));
        }
        for (key, chain, sent_as, _) in own {
            super::own_copy::send_all(&mux, chain, *key, *sent_as)?;
        }
        mux.close().map_err(StoreError::Mux)?;
        list(&tapes)
    }

    /// The pieces held as of one moment, each with its seq and its bytes then: after every unit sent before, with an
    /// [Evicted](eventfull_core::Call::Evicted) entry of everything the bound dropped.
    fn pieces_now(&self) -> Result<Vec<(u64, Found, u64)>, StoreError> {
        let not_memory = || StoreError::Refused(Refused::Layout { what: "the bytes of a memory store" });
        let mux = self.mux()?;
        let mut w = self.lock();
        loop {
            self.write_evicted_locked(&mux, &mut w)?;
            // the ring held, no piece is dropped before the pieces are listed
            let ring = self.ring().ok_or_else(not_memory)?;
            if ring.has_evicted() {
                continue;
            }
            let tapes = ring.tapes.clone();
            // on the writing thread, between two units: no block is listed in part
            return mux.with_store(move |_| list(&tapes)).map_err(StoreError::Mux)?;
        }
    }

    /// The memory project of the project file whose bytes are `bytes`, bounded by `bound`, the projects it names
    /// found by `resolver`; see the [module docs](self). Its unclosed runs are still to recover.
    pub(super) fn from_file_bytes(
        bytes: &[u8],
        options: ProjectOptions,
        bound: MemoryBound,
        resolver: Arc<dyn Resolve>,
    ) -> Result<Self, StoreError> {
        if bound.bytes_max < MEMORY_BYTES_MIN {
            return Err(StoreError::Refused(Refused::MemoryBoundTooSmall { bytes_max: bound.bytes_max }));
        }
        let len = bytes.len() as u64;
        if len > bound.bytes_max {
            return Err(StoreError::Refused(Refused::AboveMemoryBound { bytes: len, bytes_max: bound.bytes_max }));
        }
        let head = usize::try_from(super::head_bytes(bytes)?).ok().and_then(|max| bytes.get(..max));
        let id = super::head_project(head.unwrap_or(bytes))?;
        let Loaded { tapes, streams, starts } = Loaded::of(bytes, id, (bound, options.marks))?;
        let chain = super::memory_chain_options(&options, bound);
        let (mux, resumed) =
            TapeMux::resume(RunTapes::Memory(tapes.clone()), id.to_tape(), 0, chain, options.mux).map_err(StoreError::Mux)?;
        if let Some(Found::Memory(newest)) = tapes.find(mux.watch().get().piece)? {
            // before anything is written
            super::torn_piece::hold_definitions(&mux, &resumed, Some(bound), &newest);
        }
        // torn before its first entry: the bytes hold no project
        let read = read_tapes(&tapes, &*resolver)?.ok_or(StoreError::Refused(Refused::NotAProject))?;
        check_streams(&read.model, &streams)?;
        let mut ring = Ring::resumed(tapes, bound, starts)?;
        ring.set_needed(super::memory::needed_by(&read.model))?;
        let home = Home::Memory {
            bound,
            full: ring.full_flag(),
            ring: Box::new(Mutex::new(options.marks.lock("project.ring"), ring)),
            moving: Mutex::new(options.marks.lock("project.moving"), ()),
        };
        Self::opened(home, id, options, mux, read, (None, Some(resolver)))
    }
}

/// A track in a chain of its own: its key, its pieces, how its chunks are sent, its bytes.
type OwnCopy = (super::own_chains::OwnKey, MemTapes, super::own_copy::SentAs, u64);

/// The tracks in chains of their own let go of nothing while this lives.
struct Paused<'a>(&'a ProjectInner);

impl<'a> Paused<'a> {
    fn new(project: &'a ProjectInner) -> Self {
        if let Some(mut ring) = project.ring() {
            ring.own_mut().pause();
        }
        Self(project)
    }
}

impl Drop for Paused<'_> {
    fn drop(&mut self) {
        // a panic may have poisoned the lock, and a second one would abort the process
        if !std::thread::panicking()
            && let Some(mut ring) = self.0.ring()
        {
            ring.own_mut().resume();
        }
    }
}

/// Give `sink` the first `len` bytes of piece `seq`, found as `piece`.
fn copy_found(piece: &Found, (seq, len): (u64, u64), sink: impl FnMut(&[u8]) -> Result<(), StoreError>) -> Result<(), StoreError> {
    match piece {
        Found::Memory(piece) => copy_piece(piece, 0..len, sink),
        Found::Spilled(file) => {
            let piece = SpillSink::closed(file, seq).expect("a piece found in a spill file stays there");
            copy_piece(&piece, 0..len, sink)
        }
    }
}

/// Every piece of `tapes` with its seq and its bytes now.
fn list(tapes: &MemTapes) -> Result<Vec<(u64, Found, u64)>, StoreError> {
    let mut out = Vec::new();
    let Some(first) = tapes.first()? else { return Ok(out) };
    for seq in first.. {
        let Some(piece) = tapes.find(seq)? else { break };
        let len = match &piece {
            Found::Memory(piece) => ww_tape::ByteSource::size(piece).map_err(mem_err("sizing a piece"))?,
            Found::Spilled(file) => {
                let piece = SpillSink::closed(file, seq).expect("a piece found in a spill file stays there");
                ww_tape::ByteSource::size(&piece).map_err(StoreError::read)?
            }
        };
        out.push((seq, piece, len));
    }
    Ok(out)
}

/// The pieces of `tapes` read for what is no run's: entries, attachments.
pub(super) fn entry_chain(tapes: &MemTapes) -> Result<MemoryChain, StoreError> {
    // the chunks of a run are read through its own readers
    let place = ChainPlace {
        run: RunId { record: [0; 16], nonce: 0 },
        chain: 0,
        files: crate::verdicts::VerdictTable::new().id(),
    };
    MemoryChain::new(
        tapes.clone(),
        place,
        OpenFiles::marking(FileSystem::shared(), crate::sources::OPEN_FILES_MAX, tapes.marks()),
    )
}

/// The entries in `tapes` read as an open to write reads a file's; None when torn before the first.
fn read_tapes(tapes: &MemTapes, resolver: &dyn Resolve) -> Result<Option<ModelRead>, StoreError> {
    let r = ChainReader::open_as(ProjectPieces::Memory(entry_chain(tapes)?), ReadMode::Prefix, super::TrackOwner::Entries)?;
    super::whole(super::read_chain(&r, None, None, Some(resolver), ReadFor::Writing)?)
}

/// Refused when a run `model` holds has a track in `streams` whose samples neither a prune nor a compact took: they
/// lie in a file beside the project file, which its bytes don't hold.
fn check_streams(model: &ProjectModel, streams: &StreamTracks) -> Result<(), StoreError> {
    for (run, tracks) in streams {
        let Some(state) = model.state.runs.get(run).filter(|r| !r.removed) else {
            continue;
        };
        if let Some(track) = tracks.iter().find(|t| !state.pruned.contains_key(t)) {
            return Err(StoreError::Runs(RunRefused::StreamFile { run: *run, track: *track }));
        }
    }
    Ok(())
}

/// The pieces of a project file's bytes, as memory tapes, and what the project needs to know of them.
struct Loaded {
    tapes: MemTapes,
    streams: StreamTracks,
    /// What each piece holds of each run's track, for a bound that drops ([Ring::resumed])
    starts: VecDeque<(u64, Starts)>,
}

impl Loaded {
    /// The pieces of `bytes`, the file of project `id`: every one but the last closed, all of `id`'s, their seqs one
    /// after the other.
    fn of(bytes: &[u8], id: ProjectId, (bound, marks): (MemoryBound, Marks)) -> Result<Self, StoreError> {
        let not_a_project = || StoreError::Refused(Refused::NotAProject);
        let r = TapeReader::open(bytes).map_err(read_err)?;
        if r.pieces().first().is_none_or(|p| p.start != 0) {
            return Err(not_a_project());
        }
        let memory = MemPieces::new();
        let mut streams = StreamTracks::new();
        let mut starts = VecDeque::new();
        // the run and the id of each track by its number, which the chain gives to one track alone
        let mut tracks: BTreeMap<u32, (RunId, TrackId)> = BTreeMap::new();
        let mut next: Option<u64> = None;
        for (i, piece) in r.pieces().iter().enumerate() {
            let after = r.pieces().get(i + 1);
            let head = r.head(i).map_err(read_err)?.head.as_ref();
            let seq = match (head, next) {
                (Some((head, _)), _) if head.ident.owner != id.to_tape() => return Err(not_a_project()),
                (Some((head, _)), next) => {
                    let seq = head.ident.seq;
                    if seq > PIECE_SEQ_MAX || next.is_some_and(|n| n != seq) {
                        return Err(StoreError::Refused(Refused::PieceSeq { seq }));
                    }
                    seq
                }
                // a head torn as it was written, after a closed piece: the resume starts the piece again
                (None, Some(next)) if after.is_none() => next,
                (None, _) => return Err(not_a_project()),
            };
            next = Some(seq + 1);
            if after.is_some() && !piece.is_closed() {
                return Err(StoreError::Refused(Refused::PieceUnclosed { seq }));
            }
            keep(&memory, seq, bytes_of(bytes, piece, after).ok_or_else(not_a_project)?, piece.is_closed())?;
            if head.is_none() {
                continue;
            }
            for record in r.definitions_at(i, u64::MAX).map_err(read_err)?.items() {
                if let Some((run, chains)) = crate::describe::stream_chains(&record) {
                    streams.entry(run).or_default().extend(chains);
                }
                if !bound.keeps() {
                    let of_run = |d: crate::describe::Defined| Some((d.number, (RunId::from_tape(&ww_tape::OwnerId(d.owner))?, d.id)));
                    let defined = crate::describe::tracks_defined(&record);
                    tracks.extend(defined.into_iter().filter(|d| d.owner != [0; 32]).filter_map(of_run));
                }
            }
            if !bound.keeps() {
                let mut placed = Starts::new();
                for e in r.entries(i).map_err(read_err)? {
                    let chunk = is_chunk(e.kind);
                    if let Some((run, track)) = e.track().filter(|_| chunk).and_then(|n| tracks.get(&n.get())) {
                        place_in(&mut placed, (*run, track.0), (e.first_tick, last_said(e.kind, e.last_tick, e.latest_end)), e.count);
                    }
                }
                starts.push_back((seq, placed));
            }
        }
        Ok(Self {
            tapes: MemTapes::loaded(memory, next.unwrap_or(0), marks),
            streams,
            starts,
        })
    }
}

/// The bytes of `piece` in `bytes`: up to the piece `after` it, or to the end. None when they are not there.
fn bytes_of<'b>(bytes: &'b [u8], piece: &PieceInfo, after: Option<&PieceInfo>) -> Option<&'b [u8]> {
    let start = usize::try_from(piece.start).ok()?;
    match after {
        Some(after) => bytes.get(start..usize::try_from(after.start).ok()?),
        None => bytes.get(start..),
    }
}

/// Hold `bytes` in `memory` as piece `seq`, closed when `closed`.
fn keep(memory: &MemPieces, seq: u64, bytes: &[u8], closed: bool) -> Result<(), StoreError> {
    let mut sink = memory.create(&seq).map_err(mem_err("making a piece"))?;
    sink.reserve(bytes.len() as u64);
    sink.write_all(bytes).map_err(mem_err("filling a piece"))?;
    if closed {
        sink.close().map_err(mem_err("closing a piece"))?;
    }
    Ok(())
}
