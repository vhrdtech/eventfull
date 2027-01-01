//! The chunks of a track in a chain of its own ([super::own_chains]) copied into the project's chain (CORE-277), so that one
//! file holds every track: when a memory project moves to a file ([super::spill]), and when its bytes are written out
//! ([super::bytes]).
//!
//! Each chunk is sent as a track's writer sends one: the same columns under the same item numbers, its summary leaves made
//! from its items again, as the summaries of a chain end with it. The chain copied stays whole and readable until all of it is
//! in the project's chain, so a copy that fails takes nothing away.

use std::collections::BTreeMap;
use std::sync::Arc;

use eventfull_core::TrackId;
use ww_tape::chunk::chunk_len;
use ww_tape::samples::Scalar as SampleScalar;
use ww_tape::{ColumnSpec, Sample, SampleShape, TrackNum};
use ww_tape_mux::{Leaves, TapeMux};
use ww_tape_summary::{EventRuns, Scalar};

use super::ProjectInner;
use super::own_chains::OwnKey;
use super::run::{Placed, Sends, To, TrackOut, Unsent};
use crate::describe::TrackOwner;
use crate::error::{CodecError, StoreError};
use crate::read::chunk::ParsedChunk;
use crate::read::{ChainReader, ChunkRef, ReadMode};
use crate::sink::{MemTapes, RunTapes};
use crate::sources::{ChainPlace, MemoryChain, OpenFiles, ProjectPieces};

/// Rounds of copying what a chain's writer wrote meanwhile before the writer waits for the last one.
const COPY_ROUNDS_MAX: usize = 8;

/// How a track is sent into the project's chain once it leaves its own.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SentAs {
    /// Its number there.
    pub number: TrackNum,
    pub sends: Sends,
    /// Of a series, its samples' shape
    pub shape: Option<SampleShape>,
}

impl SentAs {
    /// What its chunks are sent through, from item `first` on.
    fn to(&self, mux: &TapeMux<RunTapes>, first: u64) -> Result<To, StoreError> {
        To::of(mux, self.number, self.sends, first)
    }
}

/// Where a chunk is in its chain: its first item and its first tick. Chunks of a bank without a change share the first.
type ChunkAt = (u64, i64);

fn place_of(c: &ChunkRef) -> ChunkAt {
    (c.first_item, c.first_tick)
}

/// A chain of its own read for a copy.
struct Reading {
    chain: ChainReader<ProjectPieces>,
    track: TrackId,
}

impl Reading {
    fn open(tapes: &MemTapes, (run, track): OwnKey) -> Result<Self, StoreError> {
        // read once, by nobody else: verdicts of its own
        let place = ChainPlace {
            run,
            chain: track,
            files: crate::verdicts::VerdictTable::new().id(),
        };
        let files = OpenFiles::marking(crate::files::FileSystem::shared(), crate::sources::OPEN_FILES_MAX, tapes.marks());
        let pieces = ProjectPieces::Memory(MemoryChain::new(tapes.clone(), place, files)?);
        let chain = ChainReader::open_as(pieces, ReadMode::Prefix, TrackOwner::Of(run.to_tape()))?;
        Ok(Self { chain, track: TrackId(track) })
    }

    /// Its chunks behind the one at `last`, all of them for None, in order of their items.
    fn chunks_after(&self, last: Option<ChunkAt>) -> Result<Vec<ChunkRef>, StoreError> {
        let chunks = self.chain.chunks(self.track)?;
        Ok(chunks.iter().filter(|c| last.is_none_or(|last| place_of(c) > last)).copied().collect())
    }

    /// Chunk `c` through `to`: its head, its columns, its leaves.
    fn send(&self, c: &ChunkRef, to: &mut To, shape: Option<SampleShape>) -> Result<Unsent, StoreError> {
        let chunk = self.chain.chunk_apart(self.track, c)?;
        let damaged = || StoreError::Damaged(self.chain.chunk_damage(c));
        let mut head = chunk.head().ok_or_else(damaged)?;
        head.track_number = to.number();
        let leaves = match shape {
            Some(shape) => series_leaves(&chunk, to, shape)?,
            None => match to.runs() {
                Some(runs) => Some(event_leaves(&chunk, runs).ok_or_else(damaged)??),
                None => None,
            },
        };
        Ok((head, chunk.columns_owned().ok_or_else(damaged)?, leaves))
    }
}

/// The leaves of events chunk `chunk`, taken from the track's `runs`; None for one that doesn't read.
fn event_leaves(chunk: &ParsedChunk, runs: &mut EventRuns) -> Option<Result<Leaves, StoreError>> {
    let times = chunk.times()?.ok()?;
    let pushed = (0..times.len()).try_for_each(|i| runs.push(times.start(i), times.end(i), times.flags().map_or(0, |f| f.get(i))));
    Some(pushed.map(|()| Leaves::events(runs)).map_err(|e| StoreError::Codec(CodecError::Summary(e))))
}

/// The leaves of series chunk `chunk`, samples of `shape`; None for a track without summaries.
fn series_leaves(chunk: &ParsedChunk, to: &To, shape: SampleShape) -> Result<Option<Leaves>, StoreError> {
    match shape.element.scalar() {
        SampleScalar::I8 => leaves_of::<i8>(chunk, to, shape),
        SampleScalar::I16 => leaves_of::<i16>(chunk, to, shape),
        SampleScalar::I32 => leaves_of::<i32>(chunk, to, shape),
        SampleScalar::I64 => leaves_of::<i64>(chunk, to, shape),
        SampleScalar::U8 => leaves_of::<u8>(chunk, to, shape),
        SampleScalar::U16 => leaves_of::<u16>(chunk, to, shape),
        SampleScalar::U32 => leaves_of::<u32>(chunk, to, shape),
        SampleScalar::U64 => leaves_of::<u64>(chunk, to, shape),
        SampleScalar::F32 => leaves_of::<f32>(chunk, to, shape),
        SampleScalar::F64 => leaves_of::<f64>(chunk, to, shape),
        SampleScalar::Bool => leaves_of::<bool>(chunk, to, shape),
    }
}

fn leaves_of<T: Scalar + Sample>(chunk: &ParsedChunk, to: &To, shape: SampleShape) -> Result<Option<Leaves>, StoreError> {
    let summary_err = |e| StoreError::Codec(CodecError::Summary(e));
    let bad = || StoreError::Codec(CodecError::Samples(ww_tape::SampleError::BadShape));
    let head = chunk.head().ok_or_else(bad)?;
    let grid = head.grid.ok_or_else(bad)?;
    let Some(mut leaves) = to.sample_leaves::<T>(head.first_item.get(), grid)? else {
        return Ok(None);
    };
    let lanes = shape.lanes().and_then(|l| usize::try_from(l).ok()).ok_or_else(bad)?;
    let mut samples = Vec::new();
    crate::read::whole_samples::<T>(chunk, (shape, lanes), &mut samples)?.ok_or_else(bad)?;
    let runs = chunk.flag_runs().and_then(Result::ok).ok_or_else(bad)?;
    for (span, flags) in runs.spans(head.count) {
        let at = span.start as usize * lanes..span.end as usize * lanes;
        leaves.push(samples.get(at).ok_or_else(bad)?, flags).map_err(summary_err)?;
    }
    Leaves::series(leaves).map(Some).map_err(summary_err)
}

/// Send every chunk that `tapes`, the chain of the track `key` as of one moment, holds through `mux`, another writer than the
/// project's.
pub(super) fn send_all(mux: &TapeMux<RunTapes>, tapes: &MemTapes, key: OwnKey, sent_as: SentAs) -> Result<(), StoreError> {
    let reading = Reading::open(tapes, key)?;
    let chunks = reading.chunks_after(None)?;
    let Some(first) = chunks.first() else { return Ok(()) };
    let mut to = sent_as.to(mux, first.first_item)?;
    for c in &chunks {
        let unsent = reading.send(c, &mut to, sent_as.shape)?;
        to.send(unsent)?;
    }
    Ok(())
}

/// A chain moving into the project's chain: how far it is.
pub(crate) struct Moving {
    out: TrackOut,
    /// Where each chunk copied is now and the length of its block, by its first item
    placed: BTreeMap<u64, (Placed, u32)>,
    next: u64,
    /// The last one copied
    last: Option<ChunkAt>,
}

impl Moving {
    /// Copy what `tapes` holds from the last chunk copied on: how many chunks. A piece that a bound over several projects drops
    /// meanwhile is left out.
    fn round(&mut self, tapes: &MemTapes, key: OwnKey, shape: Option<SampleShape>) -> Result<usize, StoreError> {
        let mut copied = 0;
        loop {
            let reading = Reading::open(tapes, key)?;
            let mut lost = false;
            for c in reading.chunks_after(self.last)? {
                let unsent = match reading.send(&c, self.out.to_mut(), shape) {
                    Err(StoreError::NoLongerHeld { .. }) => {
                        lost = true;
                        break;
                    }
                    unsent => unsent?,
                };
                let specs: Vec<ColumnSpec> = unsent.1.iter().map(|(spec, _)| *spec).collect();
                let len = u32::try_from(chunk_len(&unsent.0, &specs, 0)).expect("a chunk block is at most MAX_BLOCK_LEN");
                let placed = self.out.send(&unsent.0, unsent.1, unsent.2)?;
                self.next = c.end_item();
                self.last = Some(place_of(&c));
                copied += 1;
                self.placed.insert(c.first_item, (placed, len));
            }
            if !lost {
                return Ok(copied);
            }
        }
    }
}

/// Move every track of the memory project `project`, which lies in a file, out of the chain it has to itself into the
/// project's. A track's readers and its writer go on with its own chain until all of it is copied; an error leaves that chain as
/// it is. Nothing moves while the project is in memory.
///
/// A track still being added is left out: who adds it calls this once it is there ([ProjectInner::has_own_chains]).
pub(crate) fn move_all(project: &Arc<ProjectInner>) -> Result<(), StoreError> {
    let _moving = project.moving();
    let keys = || {
        let ring = project.ring().filter(|r| r.tapes.file().is_some());
        ring.map_or_else(Vec::new, |r| r.own().keys_added())
    };
    // a track may come while others move
    loop {
        let now = keys();
        if now.is_empty() {
            return Ok(());
        }
        for key in now {
            move_one(project, key)?;
        }
    }
}

fn move_one(project: &Arc<ProjectInner>, key: OwnKey) -> Result<(), StoreError> {
    let Some((tapes, told, sent_as)) = project.ring().and_then(|r| r.own().get(key)?.to_move()) else {
        return Ok(());
    };
    let from = project.ring().and_then(|r| r.own().get(key)?.moving.as_ref().map(|m| m.next));
    let first = match from {
        Some(next) => next,
        None => Reading::open(&tapes, key)?.chunks_after(None)?.first().map_or(0, |c| c.first_item),
    };
    // sent anew after a failure: the summary leaves made for a chunk that was not written are none of the track's
    let out = TrackOut::of_own(project, key.0, sent_as.to(&*project.mux()?, first)?)?;
    let taken = project.ring().and_then(|mut r| r.own_mut().get_mut(key).and_then(|c| c.moving.take()));
    let mut moving = match taken {
        Some(m) => Moving { out, ..m },
        None => Moving { out, placed: BTreeMap::new(), next: first, last: None },
    };
    let copied = (0..COPY_ROUNDS_MAX).try_for_each(|_| match moving.round(&tapes, key, sent_as.shape) {
        Ok(0 | 1) => Err(None),
        Ok(_) => Ok(()),
        Err(e) => Err(Some(e)),
    });
    // no chunk is written to it from here on
    let mut gate = told.gate();
    let last = match copied {
        Err(Some(e)) => Err(e),
        _ => moving.round(&tapes, key, sent_as.shape).map(|_| ()),
    };
    let Some(mut ring) = project.ring() else { return last };
    if let Err(e) = last {
        if let Some(c) = ring.own_mut().get_mut(key) {
            c.moving = Some(moving);
        }
        return Err(e);
    }
    let live = ring.own_mut().moved(key);
    drop(ring);
    if let Some(live) = live {
        live.own_moved(TrackId(key.1), &moving.placed);
    }
    gate.moved(moving.out);
    Ok(())
}
