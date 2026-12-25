//! A memory store that drops its oldest pieces, then saved by a spill (CORE-191), as data: pushes, seals, spills and
//! reads ([DroppingOp]), checked by [check_dropping].
//!
//! What it holds whatever the operations:
//! - each track reads a contiguous stretch of the items pushed, its newest, each item as pushed; the items before it
//!   read as an evicted hole;
//! - what was dropped only grows, and stops growing at the spill: a spilled store keeps every piece;
//! - the spill frees the memory the pieces held, and the file it made, reopened once the store closed, reads as
//!   the store read last: the items held, the items dropped before the spill an evicted hole.
//!
//! A sequence that never spills is spilled at its end, so every sequence ends saved.

#![expect(clippy::indexing_slicing, reason = "a track's place in lists this check made itself")]

use eventfull_core::TrackId;
use eventfull_store::{CloseAs, EventsWriter, MEMORY_BYTES_MIN, MemoryBound, Store, StoreError, StoreOptions, StoreWriter};
use eventfull_time::Tick;

use crate::drive::{host, options, record, track_def};
use crate::unsaved::{check_items, payload, start};

/// Events tracks of the run written.
pub const DROPPING_TRACKS: usize = 2;

/// Most operations [decode_dropping] makes from one input.
pub const DROPPING_OPS_MAX: usize = 64;

/// Most items one [DroppingOp::Push] pushes.
const PUSH_ITEMS_MAX: u8 = 64;

/// The store's bound: the least a memory store takes, so a few pushes drop.
const BYTES_MAX: u64 = MEMORY_BYTES_MIN;

/// One operation on a run of a memory store that drops its oldest pieces.
///
/// Tracks are named by their place, modulo [DROPPING_TRACKS].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DroppingOp {
    /// Push 1 to 64 items, each after the track's last, of 4 to 4,084 bytes.
    Push { track: u8, count: u8, size: u8 },
    /// Seal every open chunk.
    Seal,
    /// Spill the store to a file; a second spill moves it to another.
    Spill,
    /// Read every track and check it.
    Read,
}

/// Operations from `bytes`, at most [DROPPING_OPS_MAX]: a tag byte, then the operation's fields, missing bytes read
/// as 0.
pub fn decode_dropping(bytes: &[u8]) -> Vec<DroppingOp> {
    let mut r = crate::ops::Bytes(bytes);
    let mut ops = Vec::new();
    while !r.0.is_empty() && ops.len() < DROPPING_OPS_MAX {
        let op = match r.byte() % 4 {
            0 => DroppingOp::Push { track: r.byte(), count: r.byte(), size: r.byte() },
            1 => DroppingOp::Seal,
            2 => DroppingOp::Spill,
            _ => DroppingOp::Read,
        };
        ops.push(op);
    }
    ops
}

/// The bytes [decode_dropping] makes `ops` from.
pub fn encode_dropping(ops: &[DroppingOp]) -> Vec<u8> {
    let mut out = Vec::new();
    for op in ops {
        match *op {
            DroppingOp::Push { track, count, size } => out.extend([0, track, count, size]),
            DroppingOp::Seal => out.push(1),
            DroppingOp::Spill => out.push(2),
            DroppingOp::Read => out.push(3),
        }
    }
    out
}

/// Where the store differs from what the operations say, or a call refused that should not be.
#[derive(Debug)]
pub enum DroppingMismatch {
    /// No scratch folder.
    Scratch(std::io::Error),
    /// A call refused.
    Refused { at: String, error: Box<StoreError> },
    /// What a read or the store's memory gave.
    Differs { at: &'static str, track: usize, why: String },
}

/// What a check saw: that its operations reached what it checks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DroppingSeen {
    /// Items dropped at the spill, all tracks together
    pub dropped: u64,
    /// Items pushed after the spill
    pub pushed_after: u64,
    /// Spills made, the one at the end too
    pub spills: usize,
}

/// The checked store and what was pushed onto it.
struct Check {
    dir: tempfile::TempDir,
    store: Store,
    writer: StoreWriter,
    tracks: Vec<(TrackId, EventsWriter)>,
    /// Each track's items pushed: their sizes, the n-th item numbered n
    pushed: Vec<Vec<u16>>,
    /// Each track's items dropped at the last read
    dropped: Vec<u64>,
    /// Each track's items dropped when the store first spilled
    at_spill: Option<Vec<u64>>,
    /// The file the store spilled to last
    file: Option<std::path::PathBuf>,
    spills: usize,
    pushed_after: u64,
}

fn refused(at: impl Into<String>, error: StoreError) -> DroppingMismatch {
    DroppingMismatch::Refused { at: at.into(), error: Box::new(error) }
}

/// Apply `ops` to a run of a memory store bounded by [MEMORY_BYTES_MIN] that drops its oldest pieces.
///
/// Reads are checked at each [DroppingOp::Read], before and after each spill and at the end; a store not spilled is
/// spilled then, and the file reopened and read once the store closed.
pub fn check_dropping(ops: &[DroppingOp]) -> Result<DroppingSeen, DroppingMismatch> {
    let mut c = Check::new()?;
    for op in ops {
        c.apply(op)?;
    }
    if c.file.is_none() {
        c.spill()?;
    }
    c.read()?;
    c.finish()
}

impl Check {
    fn new() -> Result<Self, DroppingMismatch> {
        let dir = tempfile::tempdir().map_err(DroppingMismatch::Scratch)?;
        let bound = MemoryBound::dropping(BYTES_MAX);
        let store = Store::memory(StoreOptions::deterministic(), bound).map_err(|e| refused("memory", e))?;
        let mut writer = store.begin_run(&record(0), options()).map_err(|e| refused("begin", e))?;
        let clock = writer.add_clock(&host()).map_err(|e| refused("clock", e))?;
        let mut tracks = Vec::new();
        for track in 0..DROPPING_TRACKS {
            let number = writer.next_track_number().map_err(|e| refused("track number", e))?;
            let def = track_def(0, track, (number, clock), false);
            let h = writer.add_events_track(&def).map_err(|e| refused("track", e))?;
            let id = eventfull_store::describe::track_def_id(&def);
            store
                .put(writer.id(), &[id], None, eventfull_store::Aborted::Allow)
                .map_err(|e| refused("put", e))?;
            tracks.push((id, h));
        }
        Ok(Self {
            dir,
            store,
            writer,
            tracks,
            pushed: vec![Vec::new(); DROPPING_TRACKS],
            dropped: vec![0; DROPPING_TRACKS],
            at_spill: None,
            file: None,
            spills: 0,
            pushed_after: 0,
        })
    }

    fn apply(&mut self, op: &DroppingOp) -> Result<(), DroppingMismatch> {
        match *op {
            DroppingOp::Push { track, count, size } => {
                let track = usize::from(track) % DROPPING_TRACKS;
                let size = 4 + u16::from(size) * 16;
                self.push(track, count % PUSH_ITEMS_MAX + 1, size)
                    .map_err(|e| refused(format!("push of {op:?}"), e))
            }
            DroppingOp::Seal => self.writer.seal_all().map_err(|e| refused("seal", e)),
            DroppingOp::Spill => self.spill(),
            DroppingOp::Read => self.read(),
        }
    }

    fn push(&mut self, track: usize, count: u8, size: u16) -> Result<(), StoreError> {
        let (_, h) = &mut self.tracks[track];
        let pushed = &mut self.pushed[track];
        for _ in 0..count {
            let n = pushed.len();
            h.push(Tick(start(n)), Tick(start(n)), 0, &payload(0, track, n, size))?;
            pushed.push(size);
        }
        if self.at_spill.is_some() {
            self.pushed_after += u64::from(count);
        }
        Ok(())
    }

    /// Spill to a new file: what was dropped is checked before and after, and the memory the pieces held is free.
    fn spill(&mut self) -> Result<(), DroppingMismatch> {
        self.read()?;
        let file = self.dir.path().join(format!("spill-{}.wwt", self.spills));
        self.store.spill(&file).map_err(|e| refused("spill", e))?;
        if let Some(old) = self.file.replace(file) {
            match std::fs::remove_file(&old) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(DroppingMismatch::Scratch(e)),
                _ => {}
            }
        }
        self.spills += 1;
        if self.at_spill.is_none() {
            self.at_spill = Some(self.dropped.clone());
        }
        let held = self.store.memory_held().ok_or_else(|| differs("held", 0, "a memory store holds nothing".into()))?;
        let held = held.map_err(|e| refused("held", e))?;
        if held.pieces != 0 {
            return Err(differs("held", 0, format!("pieces left in memory after the spill: {held:?}")));
        }
        self.read()
    }

    /// Every track read and checked against what was pushed and dropped.
    fn read(&mut self) -> Result<(), DroppingMismatch> {
        let timeline = self.store.timeline().map_err(|e| refused("timeline", e))?;
        for (track, (id, _)) in self.tracks.iter().enumerate() {
            let got = timeline.track(*id).and_then(|t| t.items(None)).map_err(|e| refused("read", e))?;
            let pushed = &self.pushed[track];
            let dropped = u64::try_from(pushed.len().saturating_sub(got.items.len())).expect("few items");
            check_items(pushed, 0, track, &got, dropped).map_err(|why| differs("read", track, why))?;
            if dropped < self.dropped[track] {
                return Err(differs("read", track, format!("{dropped} dropped after {}", self.dropped[track])));
            }
            if let Some(at_spill) = &self.at_spill
                && dropped != at_spill[track]
            {
                return Err(differs("read", track, format!("{dropped} dropped, {} at the spill", at_spill[track])));
            }
            self.dropped[track] = dropped;
        }
        Ok(())
    }

    /// The run closed and the store with it: its last file opens and reads as the store read last.
    fn finish(self) -> Result<DroppingSeen, DroppingMismatch> {
        let Self {
            dir,
            store,
            mut writer,
            tracks,
            pushed,
            dropped,
            at_spill,
            file,
            spills,
            pushed_after,
        } = self;
        let ids: Vec<_> = tracks.into_iter().map(|(id, _)| id).collect();
        writer.close(CloseAs::Closed).map_err(|e| refused("close", e))?;
        store.close().map_err(|e| refused("close the store", e))?;
        let file = file.ok_or_else(|| differs("reopened", 0, "never spilled".into()))?;
        let store = Store::open(&file, StoreOptions::deterministic()).map_err(|e| refused("reopen", e))?;
        let timeline = store.timeline().map_err(|e| refused("timeline reopened", e))?;
        for (track, id) in ids.iter().enumerate() {
            let got = timeline.track(*id).and_then(|t| t.items(None)).map_err(|e| refused("read reopened", e))?;
            check_items(&pushed[track], 0, track, &got, dropped[track]).map_err(|why| differs("reopened", track, why))?;
        }
        store.close().map_err(|e| refused("close reopened", e))?;
        drop(dir);
        Ok(DroppingSeen { dropped: at_spill.iter().flatten().sum(), pushed_after, spills })
    }
}

fn differs(at: &'static str, track: usize, why: String) -> DroppingMismatch {
    DroppingMismatch::Differs { at, track, why }
}
